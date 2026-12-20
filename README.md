# DSH X（dsh-x）

把 DeepSeek Harness 的 Web GUI 包成一个 Mac 桌面 App —— 用 Rust + 系统自带的 WKWebView，
不是 Electron。

**核心目标只有一个：打包后的 App 常驻内存低。**

## 项目结构

按职责分四层，依赖单向向下：`main → app → platform / runtime → support`。

```
src/
  main.rs        装配 + 事件循环 + 菜单事件分派（唯一消费者）
  app/           壳的窗口语义：shell / chrome / menu / tray / pages
  platform/      macOS 原生能力：mac（菜单栏、看门狗）/ guest（官网子 WebView）/ filedialog
  runtime/       dsh 进程：config / supervisor / dsh / embed
  support/       errors / metrics
```

完整说明（含「加东西时放哪」）见 [docs/project-structure.md](docs/project-structure.md)。

## 现状（P1–P5 已完成，可打包成 .app）

| 阶段 | 壳 | dsh(node) | 页面进程 | 合计 |
|------|----|-----------|----------|------|
| 活跃 | 26–28MB | 340–400MB | 450–530MB | ~850MB |
| 隐藏 30s | 27MB | 230–260MB | 520MB | ~780MB |
| 休眠（卸页面 + 结束页面进程） | 26MB | 150–260MB | 0 | ~180–290MB |
| 深度休眠（再停 dsh） | **26MB** | **0** | **0** | **26MB** |

壳的 26MB 是恒定值，跟页面多大多复杂无关。

## 运行

打成 App（推荐）：

```bash
./scripts/make-app.sh          # → target/dist/DSH X.app（~1.2MB，不含插件）
open "target/dist/DSH X.app"
```

或者直接跑二进制：

```bash
cargo build --release
./target/release/dsh-x
```

首次运行会自动拉起 `dsh web --no-open --port 3080`，抓到带 token 的 URL 后加载。
**壳就是这台机器上 3080 的主人**：只要 App 不退出（关窗只是隐藏），服务器就一直在，
远程访问也就一直可用。

### 日志

从 Finder 双击启动没有终端，所有输出（含 dsh 子进程）落到：

```
~/Library/Logs/DSH X/dsh-x.log        # 超过 2MB 轮转成 dsh-x.log.1（只留一份）
```

排查「双击没反应」先看这个文件。`DSH_X_LOG=0` 可以关掉落盘。

## 行为

- **点 ✕ / ⌘W** → 隐藏到托盘，dsh 继续跑（不是退出）
- **隐藏 1 分钟后** → **非活跃**：页面卸成 `about:blank`、清 bfcache、**结束页面进程**（省 450–530MB），dsh 不动，**远程照常可用**
- **只有两态**：App 活着 → dsh 就活着（远程一直可用）；App 退出 → dsh 跟着走。没有"定时停服务器"这种猜你意图的设计 —— 你不需要远程时直接退出 App 就行
- **点 Dock / 托盘「打开 DSH X」** → 唤醒：需要的话重新拉起 dsh 并重新导航

`about:blank` 单独并不省内存（脏页只是被压缩/换出，footprint 不降），
所以休眠时会对我们那条 WebContent 直接发 SIGKILL；WebKit 会在下次加载时自动重建 —— 这是实测唯一真正回收内存的办法。

## 预览浮窗（CUA 被操作应用的小窗）

agent 操作桌面时，壳里浮出一个小窗显示「正在操作的那个应用」。它是壳自己的一块
`NSView`（`src/app/preview.rs`），不是第二个 WebView：

| 项 | 值 |
|---|---|
| 画面 | 直接 `CGContextDrawImage` 画到 `NSBitmapImageRep`，Retina 2x |
| 圆角 | 18pt，画面 `addClip()` 裁进圆角内（不然方角会盖掉圆角） |
| 描边 | 1px 白 12%，比投影轻、又不压暗画面 |
| 名字 | 左下角胶囊，15pt 白字；**只在 hover 时出现**（和 × 一起） |
| 关闭 | 右上角 20pt ×，同样只在 hover 时出现 |
| 位置 | 拖动后记住；尺寸变化按中心锚定，不会弹回左上角 |
| 按需抓帧 | 每帧对位图做 FNV-1a 采样摘要，内容没变就不重绘、不吃 CPU |
| 内存 | 每帧开一个 `autoreleasepool`：不手动收的话 CGImage/NSGraphicsContext 会一路攒到 170MB+ |

排障：`DSH_X_DEBUG=1` 打印浮窗窗口号与位置；`screencapture -l <窗口号>` 只截这一块。

## 配置（环境变量）

| 变量 | 默认 | 说明 |
|------|------|------|
| `DSH_X_PORT` | 3080 | 端口 |
| `DSH_X_HOST` | 回环 | 绑定地址。要给局域网/远程用就填本机网卡 IP（如 `10.0.89.102`），**`0.0.0.0` 会被 dsh 拒绝**；绑了非回环地址会自动补 `--trusted-host` |
| `DSH_X_BIN` | PATH 查找 | dsh 可执行文件 |
| `DSH_X_PREVIEW_DEMO` | 关 | 强制显示预览浮窗（不接 CUA 也能看） |
| `DSH_X_PREVIEW_PID` | 空 | 要抓取画面的应用 pid |
| `DSH_X_DEBUG` | 关 | 打印浮窗窗口号/位置等排障日志 |
| `DSH_X_HIBERNATE_SECS` | 60 | 隐藏多久后进入非活跃（0 = 关窗即进入） |
| `DSH_X_HEALTH_SECS` | 15 | 健康巡检间隔 |
| `DSH_X_METRICS=1` | — | 每 10s 打印内存 |
| `DSH_X_STATIC=1` | — | 只显示占位页（调试 UI） |
| `DSH_X_LOG=0` | — | 关掉 `~/Library/Logs/DSH X/dsh-x.log` 落盘 |
| `DSH_X_DEBUG=1` | — | 打开高频调试日志（IPC 探测、拖动事件），默认静默 |

辅助：`./scripts/memory.sh [次数] [间隔秒]` 采样内存曲线。

## 窗口

标题栏去掉了，只留左上角三个按钮（红/黄/绿），位置摆成左上角 `(16, 18)`（`src/app/chrome.rs` 的 `LIGHT_X` / `LIGHT_Y`）；页面顶部让出 48pt 留白带给它们，官方 UI 会把侧栏、会话头都让开——这段留白带**按住可以拖窗口，双击会缩放**，和原生标题栏一样。

拖窗口边缘缩放时 AppKit 每帧都会把按钮摆回默认位 `(9, 9)`，所以壳监听 `NSWindowDidResizeNotification`（`chrome::watch_resize`）在**重绘之前**同步补摆回去；不能等 tao 的 `Resized` 事件，那已经晚一帧，会看见三个点先跳到左上角再弹回来。

⌘W、点红色按钮都是**隐藏**而不是退出，Dock 图标和菜单栏图标还在，点一下就回来：

- **60 秒内**再打开：页面根本没卸载过，原样亮出来，**不重新加载**
- **超过 60 秒**（`DSH_X_HIBERNATE_SECS`）再打开：页面进程已被回收，这一下必须重新加载——省下的内存就是从这来的
- 黄色按钮最小化后，从 Dock/菜单栏点回来会自动还原窗口
- 退出只有 ⌘Q / 菜单「退出」，退出会把自己的 dsh 一起带走

![无标题栏](docs/img/no-titlebar-corner.png)
![窗口顶部留白带](docs/img/shell-chrome.png)

### 「桌面壳」这件事是注入出来的

官方 UI 靠 `document.documentElement.dataset.platform === 'darwin'` 判断自己跑在桌面壳里，然后自己画留白、拖拽区、红绿灯让位。WebView 里没有 Electron，所以壳在页面加载前注入：

- `data-platform="darwin"`（延后到布局挂载后再打，原因见 `docs/rust-shell-plan.md` 的「坑：属性打早了起不来」）
- DSH NEXT 的窗口样式表（`assets/desktop-next-window-controls.css`，逐字取自 NEXT 2.0.28-next 的 `installWindowStyles()`），让 safe-mode 提示、插件栏、设置弹层这些位置和 NEXT 一致
- 留白带上的 `mousedown` → `dshx:drag` / 双击 → `dshx:zoom`，由 Rust 侧调 `drag_window()` / 缩放

## 远程访问

```bash
DSH_X_HOST=$(ipconfig getifaddr en0) ./target/release/dsh-x
```

启动后菜单 **工具 → 复制远程访问链接** 即可拿到带 token 的完整 URL，粘到另一台机器就能打开
（token 每次启动都重新生成，落在 `~/Library/Application Support/dsh-x/url.txt`）。

两个坑：

- dsh 只接受**具体网卡地址**，`0.0.0.0` 会被直接拒绝；DHCP 换 IP 后要重新设 `DSH_X_HOST`
- 绑了网卡就**不再监听回环**，本机也只能用那个 IP 访问（壳会自动用同一个地址）

如果 3080 上已经有别的 dsh 在跑（比如你手动启动的），壳拿不到它的 token，会显示一条明确提示让你先结束它；
如果那个 dsh 是**上次壳自己拉起、但壳被强杀后遗留下来**的，壳会用 `dsh.pid` 把它认回来杀掉重拉，不会卡死。

## 已知缺口

- `<input type="file">` 已接管（`NSOpenPanel`），但还没用真实上传场景验证
- 富文本粘贴未专门验证
- DMG 打包与正式签名/公证未做（现在只有 `.app` + ad-hoc 签名）
- 默认不内置插件（`--embed` 才会带）；`dsh-deepseek-chat` 内嵌网页方案已先下线，见方案文档 §14.6

详细方案与实测数据见 [`docs/rust-shell-plan.md`](docs/rust-shell-plan.md)。

## 为什么不用 Electron / Tauri

`last/` 里是原来的 Electron 实现：主进程 + 渲染进程常驻 200MB+，隐藏时渲染进程还在。
Rust + WKWebView 把「App 自己那行」压到 26MB，并且能真正做到隐藏后连页面进程都交还系统。
