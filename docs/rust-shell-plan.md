# DSH X：Rust + WKWebView 的 macOS 桌面壳（方案，v1 历史稿）

> **历史文档**：成文时产品名/包名是 `dsh-x`，文中出现的 `dsh-x`（含命令与实测记录）
> 都是当时的原样，保留不改；当前 crate 名 `dshx`、产品名 `DSH X`，现状以 README 为准。

> 状态：**P0 spike 已完成并实测（见 §3），方案按实测修正；P1 起待继续**
> 参考实现：`last/`（dsh-skin，Electron 37）
> 本机环境：macOS 26.7.3 (arm64)、Xcode CLT、Rust 1.98.0、`dsh` 0.3.0-rc.3

---

## 0. 先给结论

1. **功能照搬 `last`，只换壳的技术栈**：Electron → Rust（`wry` + `tao` + `tray-icon`，不引入 Tauri 运行时）。
2. **"打包后 App 内存低"能拿到，但收益分两段（P0 已实测）**：
   - 活跃态：壳 **24–30MB footprint**（Electron 同层 ~150MB），但 `dsh` Node 115–350MB + WebContent 300–450MB 照旧 → 整机 600–815MB，只省 20–30%。
   - 空闲态才是真收益：隐藏 4–5 分钟后整机回落到 **290–330MB**；再停 dsh 到 **~120–140MB**（Electron 做不到，它隐藏窗口内存不还）。
3. 真正把内存"压低"的第二根杠杆是**隐藏即结束页面进程**：`about:blank` 只能把脏页压缩/换出（RSS 掉到 55–70MB，但 footprint 仍 400MB+），必须对我们自己那条 WebContent 发 SIGKILL，物理内存才真的归零（实测，§3.3）。
4. 有一个"极限省内存"的备选（方案 C：菜单栏小程序 + 系统浏览器/PWA），总量≈只有 `dsh` 的 210MB，但不满足"独立 App 窗口"的体验，作为备选列出。

---

## 1. 参考实现做了什么（要平移的功能清单）

`last/` 是 Electron 主进程 + 一个 BrowserWindow，功能面很小、边界很清楚：

| # | 能力 | 现实现（JS） | 备注 |
|---|------|--------------|------|
| 1 | 解析 `dsh` 可执行文件 | `DSH_BIN` → `which dsh` → `~/.nvm/.../bin/dsh` | `resolve-dsh.js` |
| 2 | 端口占用回收 | `lsof -nP -iTCP:P -sTCP:LISTEN -t` + `ps -o command=` 校验像 dsh 才 kill（SIGTERM→SIGKILL） | `port-reclaim.js`，防误杀 |
| 3 | 拉起 | `dsh web --no-open --port P`，`detached:true` 独立进程组 | 关窗要杀整组 |
| 4 | 抓启动令牌 | 读 stdout，匹配 `dsh web: <url>`，要求含 `?token=` | `dsh-web-url.js` |
| 5 | HTTP 就绪探测 | Node `http.get` 轮询 250ms / 总 60s | 不用 fetch（有 flake） |
| 6 | 探测失败分类 | `ready` / `non_http`（能连上但不是 HTTP）/ `refused` | 决定错误文案 |
| 7 | 窗口加载 | 先 loading 页，URL 就绪后 `loadURL` | 含 token 的 URL |
| 8 | 认证兜底 | 加载后读 `body.innerText` 匹配 `authentication required` | 视为启动失败 |
| 9 | 健康巡检 | 2.5s 一次，连续 3 次失败 → 错误页 | `session-health.js` |
| 10 | 启动代际 | `bootGen` 防过期回调覆盖新状态 | Rust 里用状态机替代 |
| 11 | 加载失败自愈 | 首次失败静默 reload 一次，再失败才报错 | did-fail-load / render-process-gone |
| 12 | 托盘 | 模板图标，菜单「显示 / 退出」 | |
| 13 | 关窗即退出 | close → `app.quit()`，`before-quit` 里先停 dsh | 注意：spec 早期文档写的是"隐藏到托盘"，**代码实现是退出**，两版不一致，见 §9 决策 2 |
| 14 | 错误页 | 8 个错误码 + 中文文案 + 一键重试（IPC） | `errors.js` / `error-messages.js` |
| 15 | 配置 | `DSH_SKIN_PORT`（默认 18789）、`DSH_BIN` | |
| 16 | 测试 | `node:test` 单测 8 个文件，全部是纯逻辑 | 对应到 Rust 单测 |

**壳不做的**：不内置 dsh、不装 dsh、不改 `~/.dsh`、不做二次聊天 UI、不做设置页。

---

## 2. 技术选型对比

| 方案 | 组成 | 壳进程内存 | .app 体积 | 风险 | 结论 |
|------|------|-----------|-----------|------|------|
| **A. wry + tao + tray-icon（裸壳）** | Rust 直接握 WKWebView | 25–40MB | 8–10MB | 需要少量 Objective-C 桥（3 处，见 §5） | ✅ **推荐** |
| B. Tauri 2 | 同一套 wry，外加配置/IPC/打包/插件 | +10–20MB | 12–18MB | 依赖树 250+ crate，构建慢、黑盒多；对"壳"来说功能过剩 | 备选（想要自动更新/多平台再切） |
| C. 菜单栏小程序 + 系统浏览器/PWA | 只管理 dsh 生命周期，UI 交给 Safari「添加到程序坞」 | 10–15MB | 3MB | 不是独立 App 窗口；窗口归属 Safari | 备选（极限省内存） |
| D. objc2 手写 AppKit + WKWebView | 无 wry | 20–30MB | 7MB | ~1500 行 unsafe 桥接，生态支持为零 | ❌ 不推荐首版 |
| E. 继续保持 Electron | — | 150MB+ | 250MB | 与目标冲突 | ❌ |

选 A 的理由：`wry` 就是把 `WKWebView` 做了一层薄封装，**没有自带浏览器内核**，用的是系统 WebKit（系统已有、可被系统回收、不占 App 体积）。Tauri 的增量价值（自动更新、DMG 打包、插件市场）对一个 800 行的壳来说是负资产。

**不引入 async 运行时**：不用 tokio。进程监督、stdout 抓取、健康探测全部用 `std::thread` + `mpsc`/`Condvar` + `TcpStream`。理由：tokio 多线程 runtime 常驻 ~10MB+ 且增加二进制体积，而这里的并发量是 3 条线程。

**依赖清单（预计 ~45 个 crate）**：

```toml
wry = "0.58"        # WKWebView 封装
tao = "0.34"        # NSWindow / NSMenu / 事件循环
tray-icon = "0.21"  # NSStatusItem
objc2 / objc2-app-kit / objc2-web-kit / objc2-foundation  # 补 3 个 wry 没暴露的委托
core-foundation     # Info.plist / bundle 路径
libc                # kill(-pgid) / setsid
```

---

## 3. 内存实测（P0 spike 已完成，全部本机真数据）

> **口径**：`footprint`＝活动监视器"内存"列；`RSS` 含与 Safari 共享的 framework 页（壳 RSS 85MB 里只有 24–30MB 是它自己的）。
> 对用户有意义的是 footprint；判断休眠是否真的回收要看 RSS / `vmmap` dirty。

### 3.1 活跃态（页面加载完成、窗口可见）

| 组成 | footprint | RSS | 备注 |
|---|---|---|---|
| 壳 `dsh-x` | **24–30 MB** | 85–105 MB | 自身代码 + tao/wry |
| 空 WKWebView 基线 | WebContent **26 MB** | — | 本地占位页、无网络 |
| WebContent（dsh 页面） | **300–450 MB**（峰值 773MB） | 150–434 MB | WebKit Malloc dirty 258MB |
| WebKit GPU | 12–76 MB | 26–76 MB | |
| WebKit Networking | 6–17 MB | 16–20 MB | |
| `dsh`（Node） | — | **115–350 MB** | GC 驱动，波动极大 |
| **合计** | | **600–815 MB** | |

### 3.2 空闲/隐藏态（收益全在这里）

隐藏后 WebKit 会逐步把页面内存**压缩/换出**，所以 RSS 会掉到 55–70MB，**但 `footprint` 基本不动**（实测 427MB 保持，其中 365MB dirty + 300MB swapped）——
这就是"看着没省"的根本原因：活动监视器看的是 footprint，不是 RSS。
要真正回收只有一条路：**让我们自己那条 WebContent 进程消失**。WKWebView 没有暴露 `_killWebProcess*`（已用 `respondsToSelector` 逐个探过，只有 `_webProcessIdentifier` 可用），
所以直接从 UI 进程对页面 pid 发 `SIGKILL`；WebKit 会在下次 `load_url` 时自动起一个新的 WebContent（实测唤醒后页面正常加载）。

| 阶段 | 壳 | WebContent | GPU+Net | node | 合计 RSS |
|---|---|---|---|---|---|
| 可见、刚加载 | 24–30 | 300–450 | 30–90 | 115–350 | **600–815** |
| 隐藏 1 分钟 | 24–30 | 150–220 | ~55 | 130–300 | **330–460** |
| 隐藏 4–5 分钟（页面已卸） | 24–30 | **55–70** | ~42 | 115–240 | **290–330** |
| 再停 dsh（硬休眠） | 24–30 | 55–70 | ~42 | **0** | **~120–140** |
| **再结束页面进程（现行实现）** | **26** | 0 | **0** | **0** | **26** |

### 3.3 P0 否证清单（踩完的坑，别再试）

| 尝试 | 结果 |
|---|---|
| `set_visible(false)` 隐藏 | 不会立即卸载（287s 仍 344MB）；但 4–5 分钟后 WebKit 自己会卸 |
| `drop(webview)` | WebContent 进程**不退出**（>130s 仍 371MB） |
| 休眠后重建 webview | **每次泄漏一整个 WebContent 进程**：唤醒后 2 个并存、旧的 256MB 永不回收 → **绝不可重建** |
| `[WKWebView close]` | macOS 26.7.3 上**不存在**（`respondsToSelector(close)=false`，`examples/probe_close.rs` 枚举佐证） |
| 私有 `_tryClose` | 存在但返回 `false`，不结束进程 |
| 私有 `_setPageCacheEnabled:` | 不存在（只有 getter） |
| `[backForwardList _clear]` | 可用，但单独调用不省内存 |
| **结论** | 只有三步可靠：①`load_url("about:blank")` ②**`kill(page_pid, SIGKILL)`**（这一步才真正回收）③`kill(-pgid, SIGTERM)` 停 dsh。活跃 → 隐藏后：850MB → **26MB** |

### 3.4 由此定下的休眠设计

- **隐藏 30s**：`about:blank` + 2s 后清 bfcache + **结束页面进程**。壳不动、webview 不毁（重建会泄漏，见 §3.3）。
- **隐藏 5min**：停 dsh 进程组（省 115–350MB），`need_respawn = true`。
- **唤醒**：`supervisor::start` 重新拉起 + 导航（dsh 冷启 1–2s；会话状态在服务端，刷新即恢复）。
- **永不重建 webview**（重建必泄漏一个 WebContent 进程）。
- **App Nap 坑**：隐藏态定时器会被系统延迟（同一份代码实测有时 22s 内触发、有时不触发）→ 关键定时器用 `NSProcessInfo.beginActivity(.userInitiated)` 保活，或换成 dispatch timer。P0 spike 里已经复现过。

## 4. 架构

```
┌────────────────────── DSH X.app (Rust, ~1.2MB) ────────────────────────┐
│  main thread (tao EventLoop)                                           │
│   ├── NSWindow(1200×800) ── WKWebView(wry)  ← 唯一 webview              │
│   ├── NSMenu: App / Edit / View / Window  (剪贴板快捷键必需, §5.2)      │
│   ├── NSStatusItem(tray-icon): 显示 / 退出                             │
│   └── 单实例 flock                                                     │
│                                                                        │
│  supervisor thread (状态机, 唯一真相)                                   │
│   Idle → Probing → Spawning → Waiting(HTTP) → Auth → Ready             │
│                 ↓ 失败          ↓ 失败          ↓ 超时/退出             │
│              Unhealthy(code) ←──┴───────────────┘                      │
│                                                                        │
│  dsh thread (stdout 抓 token, 64KB 环形尾缓冲)                         │
│  health thread (2.5s 探测 ×3 判死, 可取消)                              │
└───────────────┬──────────────────────────────┬─────────────────────────┘
                │ spawn(process_group=0)       │ loadURL(http://127.0.0.1:P/?token=…)
                ▼                              ▼
      dsh web --no-open --port P        WebKit: WebContent / Networking (系统进程)
      (Node, 209MB, 进程组)                        （不属于本 App 内存）
```

线程与 UI 的通信：全部走 `mpsc::Sender<Event>`，UI 侧用 `EventLoopProxy` 唤醒（`tao` 标准做法）。**状态机只在 supervisor 线程里改**，UI 只发命令、只渲染状态 → 天然替掉 `last` 里的 `bootGeneration`。

### 4.1 代码结构

> 落地后按职责分了四层（`main → app → platform / runtime → support`），
> 依赖单向向下。每个模块的定位见 [project-structure.md](project-structure.md)。

```
dsh-x/                       # Cargo package (bin)
├── Cargo.toml
├── src/
│   ├── main.rs              # 装配：单实例、supervisor 启动、EventLoop、菜单事件分派
│   ├── app/                 # 壳自己的窗口语义
│   │   ├── shell.rs         # App：三态 UI、导航策略、隐藏/休眠、重试
│   │   ├── chrome.rs        # 隐藏标题栏、红绿灯重摆、全屏同步、右键菜单裁剪
│   │   ├── menu.rs          # 应用菜单 + 「复制远程访问链接」
│   │   ├── tray.rs          # 菜单栏图标与菜单项
│   │   └── pages.rs         # 加载中 / 错误 / 休眠 三态页面（load_html 内嵌）
│   ├── platform/            # macOS 原生能力（wry 没暴露的部分）
│   │   ├── guest.rs         # 官网子 WKWebView 宿主（Electron <webview> 的替代）
│   │   ├── mac.rs           # NSStatusItem + 渲染进程看门狗
│   │   └── filedialog.rs    # <input type="file"> → NSOpenPanel
│   ├── runtime/             # dsh 进程与配置
│   │   ├── supervisor.rs    # 启动状态机（Probing → Spawn → Wait → Ready）
│   │   ├── dsh.rs           # 找 dsh、spawn（含 GUI 启动的 PATH 兜底）、抓 token、回收端口
│   │   ├── embed.rs         # 内置插件：profile 没装才从包里装
│   │   └── config.rs        # 端口 / 环境变量
│   └── support/             # 横切工具
│       ├── errors.rs        # 8 个错误码 + 中文文案
│       └── metrics.rs       # 内存度量（§8 验收）
├── assets/                  # 注入用 JS/CSS + 图标源文件
│   ├── guest-page.js        # 官网页面探针
│   ├── guest-bridge.js      # 主页面 <webview> 兼容层
│   ├── desktop-next-window-controls.css
│   ├── AppIcon.png     # DSH NEXT 鲸尾（App 图标源）
│   └── TrayIconTemplate.png # 菜单栏模板图（+@2x）
├── scripts/
│   ├── make-app.sh          # 唯一的出包入口 → target/dist/DSH X.app
│   └── *.sh                 # 内存/休眠验收脚本
└── plugins/dsh-deepseek-chat/   # 随包分发的插件（--embed 时内置）
```

预计代码量：**~1100–1500 行 Rust**（含 3 处 objc 桥）。`last` 里 8 个 JS 单测可 1:1 平移成 `#[test]`。

---

## 5. wry / WKWebView 的坑与对策（这是本方案真正的风险面）

wry 0.58.2 的 `WebViewBuilder` 已提供：`with_navigation_handler`、`with_new_window_req_handler`、`with_download_started/completed_handler`、`with_permission_handler`、`with_ipc_handler`、`with_initialization_script`、`with_background_throttling`、`with_hotkeys_zoom`、`with_devtools`。
**没有**提供、必须自己补的 3 件事：

| # | 缺口 | 影响 | 对策 |
|---|------|------|------|
| 5.1 | `<input type="file">` 的打开面板（WKUIDelegate `runOpenPanelWith…` 未暴露） | **DSH 里"上传附件/选目录"会点了没反应** | 用 `objc2` 通过 `with_webview` 拿到 `WKWebView`，装一个自定义 `WKUIDelegate` 实现 `runOpenPanel…` → 弹 `NSOpenPanel`。拖拽入窗可用 `with_drag_drop_handler` 兜底，但**不能**替代 input |
| 5.2 | 剪贴板快捷键 | wry 文档明说：macOS 剪贴板默认可用，**但 App 必须自己加菜单项加速度键**，否则 ⌘C/⌘V/⌘A 全无效 | `tao` 里建最小 Edit 菜单（Undo/Redo/Cut/Copy/Paste/SelectAll）+ App(⌘Q/⌘H) + View(⌘R/缩放) + Window(⌘M) |
| 5.3 | `webContentProcessDidTerminate`（渲染进程崩溃） | 页面白屏无自愈 | 同上，用 objc2 设 `WKUIDelegate`/KVO 或 `NSNotificationCenter` 监听，命中后重建 webview 并 reload（对应 `last` 的"静默重载一次"） |

其余需要处理的点（都有现成 API）：

| 项 | 处理 |
|----|------|
| 端口不能被 `dsh web` 换 | token 换取的是**持久签名 Cookie**（`dsh-host-authentication-token`：`?token=` 换 cookie，cookie 由 `~/.dsh` 里的持久密钥签名，跨重启有效）。所以**端口/URL 变了要重新走 token**；隐藏后再显示可直接导航 base URL |
| Cookie 存在哪 | WebKit 默认数据目录，按 bundle id 归类 → **bundle id 一旦定下就别改**（改了等于换会话/丢 cookie） |
| ATS | `Info.plist` 加 `NSAppTransportSecurity → NSAllowsLocalNetworking = true`，避免明文 http 被拦 |
| 外链 | `with_navigation_handler`：非 `127.0.0.1`/`localhost` → `NSWorkspace.open` 交给默认浏览器，webview 内 refuse |
| `window.open` | `with_new_window_req_handler` → Deny，同时外开（否则新窗口在 wry 下层行为不确定） |
| 下载 | `with_download_started_handler` 指定 `~/Downloads`；注意 wry 文档：**macOS 上 completed 回调拿不到最终路径** |
| 摄像头/麦克风/剪贴板读 | `with_permission_handler` 放行 + `Info.plist` 的 `NSCameraUsageDescription`/`NSMicrophoneUsageDescription` |
| Web Notification | WKWebView 对 Web Push 支持很弱；若 DSH 前端用 `new Notification()` 会静默失效 → 需要原生桥（Phase 4 再评估） |
| 深色模式 / 缩放 / ⌘R | WebKit 自动跟随系统；`with_hotkeys_zoom` + View 菜单 |
| 真机调试 | `with_devtools(true)` 仅在 `DSH_X_DEV=1` 时开 |

> 5.1 与 5.3 需要 `objc2` 桥接，是**唯一需要写 unsafe 的地方**（约 200 行，集中在一个 `src/mac/mod.rs`），也是 Phase 0 Spike 必须先验证通过的两点。

---

## 6. 关键流程

### 6.1 启动序列

```
App 启动
 ├─ flock(~/Library/Application Support/<bid>/instance.lock) 失败 → 激活已有实例并退出
 ├─ 建 NSWindow（1200×800，恢复上次位置）+ 唯一 WKWebView
 ├─ webview.load_url("dshskin://ui/loading.html")   ← 立即出画面，无需等 dsh
 ├─ 建菜单 + 托盘
 └─ supervisor.start():
      1. port = DSH_X_PORT or 18789
      2. probe(base):
            refused      → 跳到 4（自己拉）
            listen 非 HTTP → PORT_BUSY_NON_HTTP（提示改端口）
            ready        → 【复用路径，决策 3】
                             a. webview.load_url(base)   ← 不带 token，赌持久 cookie
                             b. innerText 命中 "authentication required" ?
                                  否 → 复用成功，直接进 9（不 spawn、不杀进程）
                                  是 → 回到 4（reclaim：仅 command 含 dsh 才杀）
      3. （--steal-port 强制开关：无条件走 4 的 reclaim）
      4. bin = DSH_BIN | PATH | nvm  → 无 → NOT_FOUND
      5. spawn(bin, ["web","--no-open","--port",P], group=0, stdout/stderr piped)
      6. 并行: 轮询 HTTP 250ms×60s  |  stdout 抓 "dsh web: <url>"（5s 宽限）
      7. 有 token URL → 用带 token 的 URL；否则退回 base
      8. webview.load_url(url) → 50ms 后 innerText 仍命中 "authentication required" → AUTH_REQUIRED
      9. health.start(2.5s, ×3) → Unhealthy(UNREACHABLE)
     10. 记录 owned = (本次是否由我们 spawn)  ← 决定退出时杀不杀
```

复用的代价与对策：cookie 由 `~/.dsh` 里持久密钥签名，**跨 dsh 重启仍有效**，所以复用通常成功；只有 cookie 过期/被登出/端口变了才回落到 spawn。

### 6.2 异常与自愈（与 `last` 对齐）

| 场景 | 行为 |
|------|------|
| 找不到 dsh | 错误页 `NOT_FOUND` + 重试（不自动安装） |
| spawn 失败 / ENOENT | `SPAWN_FAILED` + 重试 |
| 60s 未就绪 | 杀子进程组 → `TIMEOUT` + 重试 |
| 子进程自行退出 | `DSH_EXITED` + 重试（退出时是 quitting 则忽略） |
| 页面加载失败/渲染崩溃 | **静默重载 1 次**；再失败 → `RENDERER_FAILED` |
| 健康巡检连续 3 次失败 | `UNREACHABLE` + 重试 |
| 端口被非 dsh 占 | `PORT_BUSY_NON_HTTP`（明确文案，提示改端口） |

#### 6.2.1 关窗 = 隐藏（决策 2）

| 事件 | 行为 |
|------|------|
| 点 ✕ / ⌘W | `window.hide()`，**不**杀 dsh，App 留在托盘；同时启动休眠计时器（决策 4） |
| 托盘「显示」/ Dock 点击 | `window.show()` + `set_focus()`；若已深度休眠 → 重建 webview 并导航（此处提示"页面已刷新"） |
| 隐藏后 5 分钟 | WebKit 按 `Suspend` 策略挂起页面进程（系统行为，页面不丢） |
| 隐藏后 30 分钟 | 我方深度休眠：`drop(webview)` → 页面进程退出，内存归零（决策 4，可配 `DSH_X_HIBERNATE_MIN`） |
| ⌘Q / 托盘退出 | 先 `kill(-pgid, SIGTERM)`，1.5s 未死 → `SIGKILL`，再退出（**仅当 owned=true**） |
| SIGINT/SIGTERM | 同 ⌘Q |

**只杀自己拉起的进程组**：决策 3 生效后，"启动前就存在的 dsh"会被复用而 `owned=false`，退出时绝不杀它。这正是与 `last`（无条件 reclaim）最大的行为差异。

### 6.3 三态 UI 与 IPC

- `dshskin://ui/loading.html`、`dshskin://ui/error.html?code=&msg=`：`with_custom_protocol` 从 `include_str!` 直接返回，零文件系统依赖。
- 重试按钮：`window.ipc.postMessage("retry")` → `with_ipc_handler` → supervisor 重跑；`last` 的 preload/IPC 机制在这里被替掉。
- 切换时不换 webview：`load_url` 导航即可（同一页面进程，省内存）。

---

## 7. 打包与分发

```
DSH X.app/
├── Contents/
│   ├── Info.plist         # CFBundleIdentifier(定死)、LSMinimumSystemVersion 12.0、
│   │                      # NSAllowsLocalNetworking、NSHighResolutionCapable
│   ├── MacOS/DSH X        # 1.2MB (strip + LTO + opt-level="s")；带空格=进程名
│   └── Resources/
│       ├── AppIcon.icns              # iconutil 从 assets/AppIcon.png 生成（DSH NEXT 鲸尾）
│       ├── TrayIconTemplate.png      # 菜单栏模板图（@2x 同名后缀）
│       └── embed/                    # 仅 --embed 时存在
```

- 体积：`.app` **8–10MB**，DMG 压缩后 **~3MB**（Electron 版 ~250MB / DMG ~90MB）。
- `Cargo.toml` release 档：`lto="fat"`、`codegen-units=1`、`panic="abort"`、`strip="symbols"`、`opt-level="s"`。
- **不开 App Sandbox**（需要 spawn 外部 `dsh`、读 `~/.dsh`、写 stdout 管道），因此**不上 App Store**，走 DMG 分发。
- 签名：无 Developer ID → `codesign --force --deep -s -`（ad-hoc），用户可能被 Gatekeeper 拦，需 `xattr -dr com.apple.quarantine`；有 Developer ID → `codesign + notarytool`。
- 最低系统：`LSMinimumSystemVersion 14.0`（`Suspend` 节流策略需要 14+；若允许 11+ 则退化用 `Throttle`）。

---

## 8. 验收与度量（"内存低"必须可量、可对比）

**Step 0 先建基线**（否则任何"省了 X%"都是猜）：
```bash
# 同一个页面、同一个 dsh、都是刚打开 60 秒后的稳态
footprint -p $(pgrep -f "dsh-x$")            # 壳（phys_footprint，Activity Monitor 同源）
footprint -p $(pgrep -f "dsh web")           # dsh
footprint -f $(pgrep -f "com.apple.WebKit.WebContent")   # 页面进程
du -sh "DSH X.app" ; du -sh dsh-skin.app
```
先量 `last`（Electron）跑 DSH 的稳态，再量 Rust 版，**同一台机、同一个 dsh、同一个会话**对比。

| 指标 | 门槛（P0 验收） |
|------|----------------|
| 壳进程稳态 RSS（窗口可见） | ≤ 45 MB |
| 壳进程（隐藏 >6 分钟） | ≤ 25 MB，且 WebContent 已挂起/退出 |
| `.app` 体积 | ≤ 12 MB |
| 冷启动到 loading 可见 | ≤ 500 ms |
| 退出后残留 | 0 个 dsh 进程、端口已释放 |
| 功能回归 | §1 表格 16 项全绿 |

---

## 9. 决策记录

| # | 决策 | 依据 |
|---|---|---|
| 1 | 不引入 Tauri，直接用 `wry + tao + tray-icon` | Tauri 的 IPC/IPC 白名单/插件体系用不上，纯壳更小、更可控 |
| 2 | 一个 webview，**永不重建** | 实测：重建必泄漏一个 WebContent 进程（旧进程 256MB 不回收） |
| 3 | 休眠＝`about:blank` + 清 bfcache + **SIGKILL 页面进程**；硬休眠再停 dsh | 前两步都不降 footprint，只有杀进程真的回收（§3.3） |
| 4 | 不调 `[WKWebView close]` / `_tryClose` | macOS 26 上 close 不存在，`_tryClose` 返回 false；强调会 SIGABRT |
| 5 | 端口探测 + 复用已有 dsh | 避免 && 时拉起第二个 dsh（600MB × 2） |
| 6 | 单实例 + 端口沿用 | 同上 |
| 7 | 会话状态归 dsh，壳不缓存 token | URL 明文 token + localStorage 双份，只需要 navigator.storage.persist() |
| 8 | 外观对齐 NEXT 走**注入**（`data-platform` + NEXT 样式表），不自己画标题栏 | 官方 UI 自带 darwin 分支，48pt 留白、拖拽区、红绿灯让位都在里面；自己画势必要和它的 padding 打架 |
| 9 | `data-platform` **延后**到布局挂载后再打 | 一上来就打会把 shortcuts 服务推进 desktop 分支，它要求 `window.dshDesktop.keyboard`，拿不到直接抛错 → 整个 UI 起不来（见 §12.5） |


| # | 决策 | 结论 | 说明 |
|---|------|------|---------|
| 1 | 壳方案 | ✅ **A. wry 裸壳** | 不引 Tauri；3 处 objc 缺口自己补 |
| 2 | 点 ✕ 的行为 | ✅ **隐藏到托盘，dsh 继续跑** | 与 `last` 代码现状（退出）不同，回到 spec 原始设计；由此 §3.3 的挂起/休眠才有意义 |
| 3 | 端口上已有 dsh | ✅ **优先复用，失败再重启** | 用持久 cookie 免 token 接入；认证失败才 reclaim + spawn。保留 `--steal-port` 强制开关 |
| 4 | 深度休眠 | ✅ **开，默认 30 分钟** | 隐藏超时后卸载 webview；回来时提示一次"页面已刷新" |
| 5 | 签名分发 | ⬜ 待定 | 自用先 ad-hoc；**bundle id 一旦定下不要改**（cookie 按 bundle id 归类） |

> 决策 2 + 3 合起来的产品含义：App 是"常驻托盘 + 后台 dsh"的形态，可以边跑任务边关窗口；且不会打断你手动起的 dsh 会话。

---

## 10. 分阶段实施计划（确认后按阶段交付，每阶段可停）

| 阶段 | 内容 | 产出 | 预估 |
|------|------|------|------|
| ~~**P0 Spike**~~ **已完成** | ① 裸 wry 窗口加载真实 dsh 页面并量内存 ✅ ② 隐藏/卸载/重建/close 全部证伪或证实 ✅ ③ 硬休眠（停 dsh）路径打通 ✅ ④ 端口复用 + 单实例 ✅（cookie 免认证仍待验）⑤ 崩溃/错误页、file input、剪贴板、Cmd+V 仍**未验** | `dsh-x` 0.1.0 可运行 + §3 实测报告 | — |
| **P1 骨架** | 窗口 + 菜单 + 托盘 + 三态 UI + 单实例 + 配置 | 能手动起停 | 1 天 |
| **P2 生命周期** | resolve / spawn(进程组) / 抓 token / 探测 / 端口回收 / 原子状态机 | 冷启动、关窗清理可用 | 1.5 天 |
| **P3 稳健性** | 8 个错误码 + 错误页 + 重试 + 静默重载 + 健康巡检 + 退出竞态 | 对齐 `last` 的稳健性 spec | 1.5 天 |
| **P4 内存策略** | Suspend 节流 + 深度休眠 + 度量脚本 + 调优 | 达到 §8 门槛 | 1 天 |
| **P5 打包** | bundle.sh / icns / Info.plist / 签名 / DMG / README | 可双击的 `.app` | 0.5 天 |

> **P0 结论**：内存路线成立（壳 24–30MB、隐藏 4–5 分钟后整机 290–330MB、停 dsh 后 ~120–140MB）。
> **剩余门槛**是 wry 的三个人机交互缺口（file input 触发 `<input type=file>`、Cmd+V 富文本、崩溃后静默重载），
> 这些不影响"内存低"这个核心 KPI，但影响可用性——建议 P1 先用 30 分钟各写一个探针再决定是否回退 Tauri。

---

## 11. 风险登记

| 风险 | 概率 | 影响 | 缓解 |
|------|------|------|------|
| wry 的 file input 缺口补不干净 | 中 | 上传附件不可用 | P0 先验；兜底：注入初始化脚本，把 `<input type=file>` 的 click 拦下来走 IPC + `NSOpenPanel`，再把路径塞回去（可用 `DataTransfer` 伪造成 File） |
| WebContent 内存并不比 Chromium 渲染进程低 | 中 | 总内存收益缩水到 25% | 收益主要落在"App 自己那行"和体积上；把此预期提前讲清（§3.2） |
| 隐藏即挂起导致"回来时要等重载" | 中 | 体验倒退 | 只有深度休眠（30min）才卸载；5 分钟级挂起恢复很快 |
| 端点/端口变化导致 cookie 失效 | 低 | 需要重新 spawn | 端口固定；cookie 失效则回落到 token 流程（本来每次都要 spawn） |
| macOS 版本差异（14 前无 Suspend） | 低 | 少一项优化 | 降级 `Throttle`，并最低系统定 14.0 |
| 无 Developer ID 分发受阻 | 高 | 用户装不上 | 文档写清 `xattr -d`；或买证书 |

---

## 12. 实施状态（P1–P4 已落地）

### 12.1 代码结构

```
src/
  main.rs        事件循环、单实例锁、退出清理钩子、休眠/挂起计时器、度量线程
  config.rs      环境变量配置（端口/二进制/各超时/测试钩子）
  app.rs         窗口与 webview 中枢：三态 UI、导航策略、隐藏/休眠/唤醒/重试
  supervisor.rs  dsh 状态机线程：探测 → 拉起 → 抓 token → 就绪；健康巡检
  dsh.rs         dsh 二进制定位、端口占用判定与回收、token URL 抽取
  errors.rs      8 个错误码 + 与 `last` 一致的中文文案
  pages.rs       加载中 / 已休眠 / 错误页（内嵌 HTML）
  chrome.rs      「桌面壳」注入：data-platform、NEXT 窗口样式、红绿灯摆位、全屏同步
  tray.rs        muda 菜单 + NSStatusItem 托盘
  mac.rs         NSStatusBar / NSRunningApplication / App Nap 抑制等 objc 垫片
  filedialog.rs  用 isa-swizzling 给 wry 的 WKUIDelegate 补上 runOpenPanel
  menu.rs        主菜单（含剪贴板快捷键）
  metrics.rs     footprint/RSS 采样、页面进程归属与主动结束
```

### 12.2 实测内存（本机 macOS 26.7.3 / arm64，`DSH_X_METRICS=1`）

口径：壳 = `footprint`（与活动监视器「内存」列同源），页面 = 我们自己那条 WebContent 的 footprint。

| 阶段 | 壳 | dsh(node) | 页面进程 | 合计 |
|------|----|-----------|----------|------|
| 活跃（dsh 页面已加载） | 26–28MB | 340–400MB | 450–530MB | **~850MB** |
| 隐藏 30s 后（仅隐藏） | 27MB | 230–260MB | 520MB | ~780MB |
| 休眠（`about:blank` + 杀页面进程） | 26MB | 150–260MB | **0** | ~180–290MB |
| 深度休眠（再停 dsh 进程组） | **26MB** | **0** | **0** | **26MB** |
| 唤醒后 | 28MB | 340MB | 450MB | ~820MB |

**关键结论**：
1. 壳本身恒定 **26–28MB**，跟页面负载无关——这是 Rust + WKWebView 的固定成本。
2. 隐藏只隐藏的话几乎不省内存（页面的 footprint 不降）。
3. `about:blank` 只把脏页压缩/换出（RSS 59MB、footprint 427MB），**必须结束页面进程**才真回收。
4. 结束页面进程后 WebKit 会在下次 `load_url` 自动重建 WebContent，唤醒流程实测正常。

### 12.3 与 `last`（Electron）的对比

| 指标 | last (Electron) | dsh-x (Rust) |
|------|-----------------|--------------|
| App 自身常驻 | ~200MB+（Electron 主进程 + 渲染进程） | **26–28MB** |
| 打包体积 | ~150MB+ | ~6–8MB（待 P5 实测） |
| 隐藏后常驻 | 渲染进程仍在 | **26MB**（页面进程已结束） |
| 唤醒 | 快（进程还在） | 重新拉起 dsh + 重载页面，约 1–3s |

### 12.4 已知缺口

1. **`<input type="file">`**：已用 isa-swizzling 接管 `runOpenPanel`（日志 `file dialog ok`），但**尚未用真实页面上传验证**。
2. **富文本粘贴**：Cmd+V 走 WebKit 默认行为，未专门验证。
3. **打包（P5）**：`.app`/`.icns`/签名/DMG 尚未做，当前只有 `cargo build --release` 产物。
4. 页面进程归属依赖私有 selector `_webProcessIdentifier`（`respondsToSelector` 守卫，取不到时退回启动前 PID 差集）。

### 12.5 壳即 3080 的主人（m00990 定调的部署形态）

用户要的形态不是"临时开个窗口看 GUI"，而是**壳负责把 3080 的服务器拉起来并长期占住**：只要不退出 App，服务器就在，远程访问就一直可用。据此定的四条：

1. **默认端口 3080**（`DSH_X_PORT`），不再是私有端口 18789。
2. **默认永不停 dsh**（`DSH_X_SUSPEND_SECS=0`，代码里 `suspend_secs > 0` 才排定时器，两条隐藏路径都有这个判断）。省内存退回"结束页面进程"这一档：隐藏后约 180–290MB。
3. **远程 = 绑具体网卡 + trusted-host**：`--host` 拒收通配地址，所以 `DSH_X_HOST` 必须是 `192.168.x.x` 这类字面量；绑了非回环地址会自动补 `--trusted-host <ip>:<port>`，否则 `/api` 的 browser-trust 会拦掉请求。`is_internal()` 也认这个 host，否则连首屏都会被当外链丢给系统浏览器（实测踩到过）。
4. **远程要 token**：token 只在 dsh 启动时打到 stdout、不落盘。壳抓到后写 `~/Library/Application Support/dsh-x/url.txt`，菜单「工具 → 复制远程访问链接」用 `pbcopy` 一键复制。

**孤儿回收**：dsh 是 `setsid` 起的，壳被强杀（`kill -9`）后它会留下来继续占端口，而新壳拿不到旧 token —— 死局。所以 spawn 时写 `dsh.pid`（pid + port），下次启动若发现端口有 HTTP 且 `needs_auth()`（curl 拿到 401）而 pidfile 指向的进程还活着、命令行确实是 `dsh ... --port <port>`（`still_ours()` 双重校验防误杀），就 `kill(-pgid, SIGTERM)` 认回来重拉。正常退出 `stop()` 会删 pidfile。实测：`回收上次遗留的 dsh pid=16856` → `spawned pid=17775` → `token url` → `url.txt 已写入`。

**3080 被别人的 dsh 占用时**：不悄悄复用（会停在 401 "Connect to this Host" 页），而是报 `auth_required` 并提示先结束它。复用路径只在「不要求认证」时走（持久 cookie 场景）。

### 12.6 两态模型（m01144 最终定调）

用户的判断：**不需要远程时直接杀掉 App，dsh web 跟着没了，不存在"关了壳还想让服务器活着"的场景**。所以定时停 dsh 是多余的，整套 suspend 逻辑已删除（`suspend_secs`、`suspend_dsh()`、`established_clients()`、`owned()`、`suspend_at` 定时器全部移除，代码净减）。

| 状态 | 触发 | 页面进程 | dsh | 合计 |
|---|---|---|---|---|
| 活跃 | 窗口可见 | 450–530MB | 340–420MB | ~850MB |
| 非活跃 | 关窗/⌘W 后 60s（`DSH_X_HIBERNATE_SECS`，0=立即） | 26MB（空白页） | 常驻，远程 303 正常 | **~390MB** |
| 全灭 | 退出 App | 0 | 0 | 0 |

**退出必须可靠**：除了 ⌘Q 走 `LoopDestroyed → supervisor::stop()`，还注册了 `SIGTERM`/`SIGINT`/`SIGHUP` 处理器（`on_exit_signal`），里面只做 async-signal-safe 的事——`kill(-pgid, SIGTERM)`、删 pidfile、`_exit(0)`。实测 `kill -TERM <app>` 之后 `lsof -iTCP:18790` 归零、pidfile 被删。

**踩到的坑（已修）**：`hide()` 之后 tao 仍会送来 `CloseRequested`，原实现每次都重新 `hide()` + 重置 `hibernate_at`，导致非活跃状态永远进不去（日志表现为 `navigate` 与 `关窗 -> 隐藏` 反复交替、`hibernate` 从不触发、页面内存涨到 800MB+）。修法：`CloseRequested` 里先判 `if !shell.window.is_visible() { return; }`。三轮压测（`/tmp/loop1..3.log`）都是 `navigate ×2`（首屏 + 唤醒重放）、`hibernate` 正常、`已结束页面进程` 正常。

### 12.8 测试钩子

| 环境变量 | 作用 |
|----------|------|
| `DSH_X_PORT` | 端口，默认 18789 |
| `DSH_X_BIN` | 指定 dsh 可执行文件 |
| `DSH_X_HIBERNATE_SECS` | 隐藏后多久休眠（默认 1800） |
| `DSH_X_SUSPEND_SECS` | 休眠后多久停 dsh（默认 1800） |
| `DSH_X_HEALTH_SECS` | 健康巡检间隔（默认 15） |
| `DSH_X_AUTOHIDE_SECS` / `DSH_X_AUTOSHOW_SECS` | 仅测试：自动隐藏 / 自动唤醒 |
| `DSH_X_METRICS=1` | 每 10s 打印一次内存 |
| `DSH_X_PROBE=1` | 打印 WKWebView 私有 selector 可用性 |
| `DSH_X_STATIC=1` | 不拉起 dsh，只显示占位页（调试 UI） |

辅助脚本：`./scripts/memory.sh [次数] [间隔秒]` 采样内存曲线。

### 12.9 无标题栏 + 关窗不重载（m01249）

**去掉标题栏保留红绿灯**：tao 0.38 没有 `with_title_bar_style`（`with_` 系列里只有 decorations / transparent 等），所以走原生 objc2：

```rust
let ns = window.ns_window() as *mut objc2::runtime::AnyObject;   // 需要 use tao::platform::macos::WindowExtMacOS
let mask: usize = objc2::msg_send![ns, styleMask];
let _: () = objc2::msg_send![ns, setStyleMask: mask | (1usize << 15)];   // NSWindowStyleMaskFullSizeContentView
let _: () = objc2::msg_send![ns, setTitlebarAppearsTransparent: objc2::runtime::Bool::YES];
let _: () = objc2::msg_send![ns, setTitleVisibility: 1isize];            // NSWindowTitleHidden
```

`msg_send!` 的 BOOL 参数要用 `objc2::runtime::Bool::YES`；直接写 `true`/`1u8` 会因为类型不匹配报错。截图见 `docs/img/no-titlebar.png`。

**关窗不重载**：原来 `wake()` 无条件 `navigate(last_url)`，等于每次亮窗口都重载一遍。现在加 `App::hibernated: bool`——

- `hibernate_page()` 里置 `true`，`navigate()` 里置 `false`
- `wake()`：`if !self.hibernated { eprintln!("wake: 页面还在，直接显示，不重载"); return; }`
- 看门狗同步放行：`matches!(shell.ui, Ui::Ready) && !shell.hibernated && !renderer_alive(&shell)`，否则休眠杀掉的页面进程会被当成"渲染进程崩溃"而自动重载，白省
- `wake()` 开头补 `if self.window.is_minimized() { self.window.set_minimized(false); }`，否则黄色按钮最小化后点 Dock 图标窗口不还原

实测（`DSH_X_AUTOHIDE_SECS=5 DSH_X_AUTOSHOW_SECS=9 DSH_X_HIBERNATE_SECS=3600`，20 秒内两轮隐藏/显示）：`navigate ->` 只出现 **1 次**，两轮都是 `wake: 页面还在，直接显示，不重载`。

### 12.10 坑：把 `data-platform` 打早了，整个 UI 起不来

试过在 `documentStart` 就写 `document.documentElement.dataset.platform = 'darwin'`（NEXT 的 preload 就是这么做的），结果窗口只剩一句：

```
Failed to load plugins / web boot: 3 required entries did not activate
```

链条是这样的：

1. `@deepseek-ai/dsh-client-shortcuts/lib/client.js` 里 `detectEnvironment()` 读 `document.documentElement.dataset.platform`，有值就把 `runtime` 判成 `'desktop'`；
2. 构造函数随即 `const keyboard = window.dshDesktop?.keyboard`，`if (runtime === 'desktop' && keyboard === undefined) throw new Error('Desktop keyboard bridge unavailable')`；
3. shortcuts 服务起不来 → `dsh-client-ui-layout (required): pending (waiting for service: shortcuts)` → 侧栏、会话区全挂。

`window.dshDesktop` 在官方代码里只用 5 处（`keyboard` / `shortcuts` / `textures` / `fileActions` / `deviceInfo`），只有 `keyboard` 会抛。它的契约是 `subscribe(input => …)`（`input.revision` 必须等于当前 settings revision）+ `closeWindow(revision)` + `recording(active)`。**伪造这份桥的代价远大于收益**：要自己把 DOM 键盘事件映射成它的输入模型，还要跟 settings revision 对齐，否则 ⌘K 这类快捷键全部失效。

所以现在的做法是**先注入 CSS、后打属性**：选择器都挂在 `html[data-platform='darwin']` 上，属性没打之前完全空转；等 `document.readyState === 'complete'` 且 body 里已经有元素（即布局挂载、插件按 web 模式初始化完毕）再打，约 200ms，键盘仍走 DOM 事件路径。

---

## 13. Electron `<webview>` 的替代：guest 视图宿主（m02728–m02783）

dsh-deepseek-chat 插件在 CHAT 标签里用 `<webview>` 内嵌 chat.deepseek.com（`plugins/dsh-deepseek-chat/src/web-surface.tsx:760`），`<webview>` 是 Electron 专有标签，WKWebView 没有。方案是**两层**：

### 13.1 L1 注入层 `assets/guest-bridge.js`

- 补 `window.dshDesktop.protocolVersion`（若不存在）与 `window.dshDesktop.openExternal`（`window.ipc.postMessage('dshx:open-external …')`）。
- `patchCreateElement()` 改写 `document.createElement`，`tagName === 'webview'` 时返回 `<dshx-webview>` 自定义元素，保留 `localName` 与 `instanceof` 语义。
- 元素代理 Electron `<webview>` 的 API：`src`/`name`/`partition`/`allowpopups`/`useragent` 属性映射；`loadURL`/`getURL`/`goBack`/`goForward`/`reload`/`canGoBack`/`canGoForward`/`stop`/`focus`/`executeJavaScript`/`addEventListener`/`removeEventListener`/`send` 方法。
- 生命周期：`appendChild` 后 rAF 轮询 `getBoundingClientRect`，变化时 `post('attach'|'rect', …)`；脱离文档树发 `detach`。
- 事件回灌：原生侧走 `window.__dshxGuestEvent({name,url,title,loading,canGoBack,canGoForward,lease})` → 元素派发同名 DOM 事件（`dom-ready`/`did-navigate`/`did-navigate-in-page`/`did-start-loading`/`did-stop-loading`/`page-title-updated`/`will-navigate`）。
- `executeJavaScript` 走 `eval` 请求：`post({op:'eval', args:[lease, code], id})` → 原生包装成 IIFE 求值 → `window.__dshxGuestEval({id, ok, v, e})` 回灌 Promise。

### 13.2 L2 原生宿主 `src/platform/guest.rs`

- 每个 guest 一个子 `WKWebView`，`addSubview` 到主 `WKWebView`，用 `to_view_rect` 把页面坐标（CGRect，左上原点，可能已翻转）换算成 AppKit 坐标。
- `WKWebViewConfiguration` 用 `WKWebsiteDataStore::defaultDataStore(mtm)`（**持久 store**，登录态跨重启保留）。
- 单一共享 `DshxHandler`（`WKScriptMessageHandler`），注册两个通道 `dshxGuest`/`dshxEval`；靠 `message.webView()` 的指针与 `Guest.view` 比对来认领租约，不用 per-guest ivars。
- 注入 `assets/guest-page.js`（`AtDocumentStart`, mainFrameOnly）：监听 `DOMContentLoaded`/`load`/`pageshow`/`popstate`/`hashchange`，把 `document.title`、`location.href`、`document.readyState` 打包 `post` 回去。
- 租约：`alloc_lease()` 生成 `dshx-lease-N`，partition 默认 `persist:dshx-chat`（指向共享 store）。

### 13.3 objc2 0.6.5 的两个坑

1. **没有 `declare_class!`**，只有 `define_class!`（`#[unsafe(super(NSObject))]` + `#[thread_kind = MainThreadOnly]` + `#[name = "…"]`）。
2. **协议方法必须写在协议 `impl` 块里**：写在 `impl DshxHandler` 会让 objc2 的 debug 断言直接 panic（`define_class.rs:478: must implement required protocol method` → `fatal runtime error: failed to initiate panic` → abort trap 6）。正确写法：

```rust
unsafe impl WKScriptMessageHandler for DshxHandler {
    #[unsafe(method(userContentController:didReceiveScriptMessage:))]
    fn did_receive(&self, _c: &WKUserContentController, msg: &WKScriptMessage) { … }
}
```

3. 构造用 `let this = mtm.alloc::<Self>(); unsafe { objc2::msg_send_id![this, init] }`；`msg_send![super(this), init]` 编译不过（`Allocated<T>` 没有 `MsgSendSuper`）。

### 13.4 自检（无需点击、无需截图）

`DSH_X_GUEST_SMOKE=1` 时 `app.rs` 额外注入一段自检脚本：造 `<webview name="smoke-lease">` → 等挂载 → `loadURL('https://chat.deepseek.com/')` → 等真实 `dom-ready` → `executeJavaScript` 往返 → 结果 `window.ipc.postMessage('dshx:smoke …')` → `handle_smoke_ipc` 打印并以退出码表示成败。

实测通过（`DSH_X_PORT=3199 DSH_X_GUEST_SMOKE=1 ./target/debug/dsh-x`）：

```
[smoke] ok {"events":["hook:did-start-loading:smoke-lease","hook:dom-ready:smoke-lease","dom-ready",
"hook:did-navigate:smoke-lease","did-navigate","hook:page-title-updated:smoke-lease"],
"value":{"bodyChars":110,"ready":"interactive","title":"DeepSeek - 探索未至之境",
"url":"https://chat.deepseek.com/sign_in"},"getURL":"https://chat.deepseek.com/sign_in"}
```

即：造元素 → 原生建 WKWebView → 真实导航 → `dom-ready`/`did-navigate`/`page-title-updated` 回灌 → `executeJavaScript` 往返，全链路通。

**自检脚本的坑**：`loadURL` 会乐观地先把内部 `url` 字段设成目标地址，若用 `el.getURL().indexOf(...)` 轮询会立刻"通过"（假成功）；必须等 `dom-ready` 事件（对应真实文档）才算到。

---

## 14. 打包与内置插件（本轮完成）

### 14.1 `scripts/make-app.sh`

一条命令出 `.app`：

```
./scripts/make-app.sh              # 编译 + 打包
./scripts/make-app.sh --skip-build # 只重新打包
./scripts/make-app.sh --no-embed   # 不带内置插件
```

产物结构：

```
target/dist/DSH X.app/Contents/
├── Info.plist                      dev.dshx.shell / DSH X / LSMinimumSystemVersion 12.0
├── MacOS/DSH X                     1.2MB release 二进制（活动监视器里显示 DSH X）
└── Resources/
    ├── AppIcon.icns                从 assets/AppIcon.png（DSH NEXT 鲸尾）用 iconutil 打包
    ├── TrayIconTemplate.png(@2x)   菜单栏模板图，深浅色自动适配
    └── embed/dsh-deepseek-chat/    内置插件（宿主半 lib/ + 客户端半 + locale + assets）
        └── node_modules/zod/       裁剪过：删 src/(3.7M)、v3、mini、v4-mini、locales、*.d.ts、*.map
```

整包 **5.5MB**（Electron 版是 250MB 量级）。ad-hoc 签名（`codesign --force --deep --sign -`），本机自用足够；分发给别人要真证书 + 公证。

### 14.2 内置插件为什么不用 `--patch`

试过：patch 里写 `name: ./dsh-deepseek-chat`，`--dump-config` 会把它解析成
`file:///…/Contents/Resources/embed/dsh-deepseek-chat`，看着能挂上。**但加载会失败**：

```
ERR_UNSUPPORTED_DIR_IMPORT  Directory import '…/dsh-deepseek-chat' is not supported
resolving ES modules
```

而且就算绕过去，也拿不到 bundle 语义——`dsh.bundle.patch`（宿主半）和 `dsh.client`
（客户端半）两处都要生效，只有走 bundle 机制才行。

所以改成**装进 profile**（`src/runtime/embed.rs`）：

1. `embed_dir()`：`current_exe()` → `Contents/Resources/embed/dsh-deepseek-chat`；
2. **profile 里已经装了同名 bundle 就一个字节都不动**（Cordis 允许同 id 出现两次，
   重复加载会得到两个插件实例）；
3. 没装才 `copy_tree` 到 `profiles/<p>/node_modules/dsh-deepseek-chat`，连插件自带的
   `node_modules/zod` 一起搬（Node 从插件目录往上找就能命中）；
4. 改 profile 的 `package.json`：写进 `dependencies` 和 `dsh.profile.bundles`。
   用 `serde_json` + `preserve_order`，避免把用户原有的键按字母重排；
   先写 `.dshx-tmp` 再 `rename`，中途被打断不会留半个文件；校验失败就回滚目录。

**不调 pnpm**：直接落盘。pnpm 要联网、要锁文件，离线自包含的方案里是负担。

### 14.3 端到端验证

用一个空 profile（`DSH_HOME=/tmp/embedhome`，只软链了用户已有的依赖）验证：

```
[embed-test] embed dir = Some("…/target/dist/DSH X.app/Contents/Resources/embed/dsh-deepseek-chat")
[embed-test] 已安装?   = false
[embed-test] 结果: 本次已安装
[embed-test] 现在已安装? = true
```

然后 `DSH_HOME=/tmp/embedhome dsh web --port 3399` 启动，**没有** `cannot resolve
profile bundle "dsh-deepseek-chat"`（另外 3 个真没装的 bundle 照旧 skip），并且抓回的
页面 boot payload 里出现了：

```
deepseek-chat/client.js
deepseek-chat-import/client.js
```

即客户端半确实被注入 → 内置插件链路完整。

**再次运行同一命令会静默跳过**（`Ok(false)`），幂等。

### 14.4 打包后才暴露的 bug：Finder 里找不到 dsh

`resolve_dsh` 原来只认 `PATH` 和 `~/.nvm/versions/node/*/bin/dsh`。从 Finder 双击启动时
`PATH` 只有 `/usr/bin:/bin:/usr/sbin:/sbin`，而本机 node 是 **fnm** 装的
（`~/.local/share/fnm/aliases/default/bin/dsh`）→ 直接起不来。

补成四级兜底：

1. 显式 `DSH_X_BIN`；
2. `PATH`；
3. 已知安装位置逐个探：fnm alias（`~/.local/share/fnm/aliases/default/bin/dsh`、
   `~/.fnm/…`）、volta、`~/.local/bin`、bun、`/opt/homebrew/bin`、`/usr/local/bin`；
4. `~/.nvm/versions/node` 与 `~/.local/share/fnm/node-versions` 里取版本号最大的；
5. 最后问登录 shell：`$SHELL -lic 'command -v dsh'`（读 `.zprofile`，nvm/fnm 在这里
   初始化；慢 200–500ms，只在前面全落空时走）。

自检（模拟 Finder 的窄 PATH）：

```
$ env -i HOME="$HOME" PATH="/usr/bin:/bin:/usr/sbin:/sbin" DSH_X_RESOLVE_TEST=1 ./dsh-x
[resolve-test] 找到 /Users/xfeng/.local/share/fnm/aliases/default/bin/dsh
```

### 14.5 打包后实测（`DSH_X_PORT=3199 DSH_X_METRICS=1`，macOS 26.7.3 / arm64）

| 时机 | 壳 footprint | 壳 RSS | dsh | 页面 | 合计 |
|---|---|---|---|---|---|
| 活跃（加载完成） | **26MB** | 81–87MB | 308–500MB | 367–430MB | **722–938MB** |
| AutoHide 后卸页面 | **26MB** | 77–86MB | 128–143MB | **26MB** | **192–195MB** |
| 唤醒后 | 27MB | 80–87MB | 250–254MB | 393–430MB | 566–680MB |

生命周期日志（同一轮里 hide → wake 都走通）：

```
+ 36934ms AutoHide 事件
hibernate: 卸载页面 -> about:blank
+ 91933ms Show 事件
wake: 页面还在，直接显示，不重载
```

结论：**壳本身 26MB，是整机成本里唯一由我们控制的部分**；页面和 dsh 的省法靠休眠，
隐藏后整机 760MB → 192MB。

### 14.6 插件下线（2026-12-18）

`dsh-deepseek-chat` 的内嵌网页（chat.deepseek.com）在 dsh-x 里始终走不到可用状态，
表现为 CHAT 面板留白 + 「CHAT 界面适配超时」。排查到两条根因线索：

1. `assets/guest-bridge.js` 里 `st.url` **只在 `loadURL()` 时被赋值**，真实导航、重定向、
   SPA 路由变化都不会更新它 → 插件用 `current.getURL()` 判断「是否已在
   `https://chat.deepseek.com`」（`approvedOrigin()`）会读到旧值，`documentReady`
   永不置真，`adapt()` 直接 return，30s 后 `WEBSITE_BOOTSTRAP_TIMEOUT` 触发超时文案；
2. 即便 URL 修好，`adapt()` 还要求 `snapshot.authorizationStatus === 'authorized'`，
   而插件要求粘贴 chat.deepseek.com 的 `userToken` 才算授权——这一步与实际使用预期不符。

按用户要求先下线，不再内嵌：

- 从 profile 摘除：`dependencies` / `dsh.profile.bundles` 去掉 `dsh-deepseek-chat`，
  `cordis.patch.yml` 删掉 `- id: deepseek-chat` 整块，`node_modules/dsh-deepseek-chat` 删除；
  备份在 `/tmp/dshx-plugin-backup`（9.5M）。
- `scripts/make-app.sh` 的 `--embed` 改为**opt-in**（默认不内置），整包从 5.5MB 降到 1.6MB；
  `src/runtime/embed.rs` 保留（`Resources/embed/` 不存在时 `embed_dir()` 返回 `None`，自动 no-op）。
- 源码 `plugins/dsh-deepseek-chat/` 保留在仓库里（未被 git 跟踪，2.2MB），随时可 `--embed` 回来。
- **注意**：正在运行的 `dsh web`（pid 39993，3080）在启动时已加载插件，只有重启它 CHAT 标签
  才会消失；而当前 GUI 会话正是它提供的，所以没有自动重启。

## 15. CUA 授权向导（2026-12-19，已落地并截图验证）

### 15.1 要解决的问题

dsh 的 CUA 插件（`@deepseek-ai/dsh-cua` + `dsh-cua-macos`）自带一个 helper.app：

```
<dsh>/node_modules/@deepseek-ai/dsh-cua-macos/native/bin/darwin-arm64/<bundle-sha>/DSH Computer Use.app
```

macOS 的 TCC（辅助功能 / 屏幕录制）授权是**按路径 + bundle id + 签名**绑定的。这个
`<bundle-sha>` 目录随插件升级而变，一旦变化：

- 用户之前授予的「屏幕录制 / 辅助功能」全部失效；
- 授权面板里显示的路径是 hash 目录，用户没法找到、也没法判断点的是哪一份；
- DSH X 与 DSH NEXT 各自带一份 `dsh-cua-macos`，两边路径不同、**bundle id 相同**
  （`com.deepseek.harness.computer-use`），用户在系统设置里根本分不清允许的是谁。

### 15.2 做法：把 helper 固定到一条稳定路径

`src/runtime/cua.rs:123 pin_helper()` 在每次拉起 dsh 之前，把 vendor 的 `.app`
用 `ditto` 复制到：

```
~/Library/Application Support/dsh-x/Computer Use/current/DSH Computer Use.app
```

`current/.bundle` 存 bundle sha，只有 vendor 换了才重拷（`ditto` 保留签名与
quarantine 属性，实测 `codesign -v` 通过）。再把**这一份**通过 dsh 的 `--patch`
注入配置，让插件用固定路径而不是 hash 路径：

`src/runtime/cua.rs:164 overlay_patch()` 生成 `…/Computer Use/cua-helper.yml`：

```yaml
- id: ui-cua
  name: "@deepseek-ai/dsh-cua"
  config:
    helperPath: <pinned.app>/Contents/MacOS/dsh-cua-native
```

`src/runtime/dsh.rs:263` 在 `dsh web` 命令行后追加 `--patch <该文件>`：

- 不改用户的 `~/.dsh/profiles/web/cordis.patch.yml`（不偷偷改用户配置，升级/卸载不留垃圾）；
- `--patch` 在 profile 层之后叠加，可重复，正好是「本次启动临时生效」的语义；
- 插件侧 `helperPath` 必须是**可执行文件的绝对路径**（它 `realpath` 后 `readFile` 算
  sha256 作 runtimeKey，再以 `argv[0]` spawn `--ensure-shared`），所以填
  `…/DSH Computer Use.app/Contents/MacOS/dsh-cua-native`，不是 `.app` 目录。

好处：升级 dsh/插件后 hash 目录变了，壳会重新 `ditto` 到同一路径，**TCC 授权不掉**
（csreq 认的是签名与路径，不是文件指纹）。

### 15.3 引导面板：注入在 dsh 自己的「系统权限」页里

不做原生向导窗口，而是在 dsh Web UI 的插件详情页（`cua` 插件文案 `title: 系统权限`）
里补一张卡片，用户看到的权限说明、`允许 ⚙` 按钮、系统设置跳转都来自 dsh 本身，
我们只补它没有的两件事：**这一份是哪个文件**和**怎么重置**。

`assets/js/cua-panel.js`（`src/app/chrome.rs:33 include_str!`）刻意不依赖 React 生成的
类名（dsh 升级会变）：

1. 找文字为「屏幕录制」的叶子节点；
2. 向上找同时含「辅助功能」和「允许」的最小容器 —— 那就是权限卡片；
3. `card.appendChild(box)` 追加「DSH X 正在使用的这一份」+ 固定路径 + 三按钮
   （在 Finder 中显示 / 打开屏幕录制设置 / 打开辅助功能设置）+「重置授权」；
4. `MutationObserver` 300ms 去抖补挂（React 重渲染会把节点冲掉）；
5. 重置授权要**两次点击 + 4 秒内确认**，因为 `tccutil reset` 会清掉同 bundle id 的
   所有安装（含 DSH NEXT），这一步必须防误触。

按钮走既有 IPC：`window.ipc.postMessage('dshx:cua:…')` → `src/app/shell.rs` 分流到
`UserEvent::Cua`（`src/main.rs:452`）→ `src/runtime/cua.rs:45 handle()`。

### 15.4 两条值得记住的结论

1. **TCC 认的是 csreq（签名 + bundle id + 路径），不是文件指纹。** 所以「固定路径 + 同一
   签名」能让升级不掉授权；反过来说，只要路径变一次，用户就得重新点一遍系统设置。
2. **hash 路径对用户是不可发现路径。** 只给路径字符串等于没给；`open -R`（Finder 里显示）
   和直接开对应隐私面板（`x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture`
   之类）才是用户能自己走完的路。

### 15.5 验证

真机截图确认（面板在 dsh 真实页面上渲染正常）：两项权限均显示「已允许」，
「DSH X 正在使用的这一份」展示固定后的路径，三按钮与「重置授权」齐备。

早期想在壳里写「页面自测脚本」来绕开无截屏权限的问题，最后没有保留——面板一旦在真实
页面上出现，脚手架就是负担，删掉了。
