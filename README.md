# DSH X

内部 crate 名 `dshx`，产品名 `DSH X`。

把 DeepSeek Harness（DSH）的 Web GUI 包成一台 Mac 上的原生桌面 App：**Rust + 系统自带的
WKWebView**（经 wry / tao / objc2），不是 Electron，也不带 Chromium。

**唯一硬指标：App 常驻内存低。** 壳自身恒定 26–28MB，与页面大小无关；页面与 dsh 的内存
靠「隐藏即休眠」交还系统。二进制约 1.4MB，带内置插件的整包约 7–8MB。

![DSH X 窗口](docs/img/dshx-0119.webp)

---

## 1. 项目定位与不做什么

**做**：把「浏览器里开 DSH」变成 Dock 里一个 App；关窗不退出、dsh 常驻（远程访问一直可用）；
隐藏久了把页面内存还给系统；桌面操作（CUA）时在窗口角上浮一个被操作应用的小窗。

**不做**（以及为什么）：

| 不做 | 原因 |
|---|---|
| 自带浏览器内核（Electron / CEF） | 主进程 + 渲染进程常驻 200MB+，隐藏时渲染进程还在。`last/` 是旧的 Electron 实现，留着对照。 |
| 重建 WebView 来省内存 | 每次重建泄漏一整个 WebContent 进程（唤醒后 2 个并存、旧的 256MB 不回收）。 |
| 用 Swift / SwiftUI | 目标不是「原生体验」，是「最少常驻内存 + 最少依赖」。objc2 直接调 AppKit/WebKit，不需要 Swift 运行时和 Xcode 工程。 |
| 定时停 dsh 服务器 | 只有两态：App 活着 → dsh 活着；App 退出 → dsh 跟着走。不需要远程时直接退出 App。 |
| 运行时依赖第三方 | 运行时只用 macOS 系统框架；Cargo 依赖只有 wry/tao/muda/objc2/serde_json 这些必需件，无 tokio、无 async 运行时、无 HTTP 库。 |

---

## 2. 架构总览

四层，依赖单向向下：`main → app → {host, cua, preview, platform} → support`。
`app` 可以依赖下面四个模块；`host` / `cua` / `preview` / `platform` 是**平级**的，
互相不依赖——`platform` 不得引用 `host` / `cua` / `preview`，`host` / `cua` / `preview`
不得引用 `app`，四者都只往下看 `support`（规则原文见 `docs/project-structure.md`）。

```
                        ┌──────────────────────────────┐
   tao EventLoop ──────▶ │ main.rs                      │
   （主线程 runloop）    │ 装配 / 事件分派 / 单实例 /    │
                        │ 信号与退出清理 / 计时器        │
                        └───────┬──────────────┬───────┘
                                │              │
                    ┌───────────▼────┐   ┌─────▼──────────────┐
                    │ app/           │   │ host/              │
                    │ shell 三态 UI  │   │ config 端口/环境    │
                    │ chrome 红绿灯  │   │ supervisor 拉起/巡检│
                    │ menu / tray    │   │ bin 路径 / auth token│
                    │ pages 占位页   │   │ spawn / embed 内置件│
                    │                │   │ port 探测/回收      │
                    └──┬──────────┬──┘   └────────┬───────────┘
                       │          │               │
        ┌──────────────▼─┐   ┌────▼─────────┐  ┌──▼─────────────┐
        │ cua/           │   │ preview/     │  │ platform/      │
        │ helper 路径     │   │ 浮窗         │  │ 状态栏/检查器  │
        │ feed 会话日志流 │   │ live 抓帧    │  │ 文件面板/guest │
        └──────────────┬─┘   └────┬─────────┘  └──┬─────────────┘
                       │          │               │
                       └──────────▼───────────────▼────┐
                                  │ support/           │
                                  │ errors/metrics     │
                                  │ paths/env/fsx/js   │
                                  └────────────────────┘
```

| 目录 | 职责 | 不该做的事 |
|---|---|---|
| `src/main.rs` | 装配、事件循环、菜单事件**唯一**消费点、单实例、退出清理、所有计时器 | 不放业务逻辑、不直接读会话日志 |
| `src/app/` | 窗口语义：三态（加载/就绪/错误）、导航策略、休眠/唤醒、重试、chrome、菜单、托盘 | 不管 dsh 生命周期（拉起/回收/探测）、不判断 dsh 路径 |
| `src/host/` | dsh 进程的一切：配置、端口、路径、认证、拉起、巡检、内置插件 | 不碰 AppKit 视图 |
| `src/cua/` | CUA 周边：helper 路径解析、会话事件 → 浮窗一帧（`feed`） | 不碰 AppKit 视图 |
| `src/preview/` | 预览浮窗（`NSView`）与实时抓帧 | 不管 dsh 生命周期 |
| `src/platform/` | macOS 原语：NSStatusItem、Inspector、原生文件面板、官网子 WebView、窗口拖动 | 不知道「App 处于什么状态」 |
| `src/support/` | 错误码与文案、内存度量、路径、环境变量、原子写、JS 转义 | 不依赖上面任何一层 |

「加东西时放哪」的判定与新增模块的检查清单见 [`docs/project-structure.md`](docs/project-structure.md)。
依赖方向可以直接用 `grep` 保证（`grep -rn "crate::app" src/host src/cua src/preview` 等），
当前 0 处反向依赖。

---

## 3. 线程与事件模型

**只有主线程碰 AppKit/WebKit。** 其余线程要么做阻塞 I/O，要么把结果用
`EventLoopProxy<UserEvent>` 送回主循环。

| 线程 | 起于 | 干什么 | 生命周期 |
|---|---|---|---|
| 主线程（tao runloop） | `main` | 建窗口/WebView、所有 AppKit 调用、菜单事件、浮窗 tick、睡眠/唤醒 | 进程 |
| supervisor | `host/supervisor.rs:75`（每次尝试一个） | 探测端口 → spawn dsh → 等 token → 导航；`IN_FLIGHT` 防并发双拉 | 到导航或失败 |
| health | `host/supervisor.rs:284` | 每 `DSH_X_HEALTH_SECS`（默认 15s）探一次 base，连续 3 次失败报 `unreachable` | 到首次报错 |
| cua 事件桥（页面侧） | `plugins/cua-preview/client.js` | 订阅「正在跑」的会话事件流，把 cua 动作（含截图附件引用）经 IPC 送进壳；壳不再读会话日志 | 页面存活期间 |
| dsh stdout/stderr | `host/supervisor.rs` | 解析 `dsh web: <url>` 抓 token；其余转发日志 | 到 dsh 退出 |
| 休眠收尾 | `app/shell.rs:114-132`（`hibernate_page`） | 卸页 → 2s 后杀页面进程 | 一次性 |
| 浮窗 demo | `main.rs`（`DSH_X_PREVIEW_DEMO`） | 2s 后合成一条演示动作（默认自拍，给路径就显示那张图） | 一次性 |

**事件来源**只有四类，都在 `main.rs` 的 `Event::UserEvent` 里收敛：

1. tao 窗口事件（Resized / CloseRequested / Reopen）
2. supervisor 的状态机事件（`Spawning/Reusing/Waiting/Navigate/Failed/AuthProbe/PageLoaded/Retry`）
3. CUA 预览事件（`CuaPreview`，来自 cua/feed 线程）
4. 网页 IPC（`dshx:drag`、`dshx:zoom`、`dshx:cua:*`、guest bridge 的 `dshx_guest`、`retry:`、`log:`）

**菜单事件有且只有一个消费者**：`muda::MenuEvent` 是全局通道，谁先 `recv` 谁拿走事件。
所以应用菜单和托盘菜单全部在主循环 `Event::MainEventsCleared` 里统一 `try_recv` 分派
（`main.rs:650`）。曾经在别处再起消费线程，表现为「点托盘退出毫无反应」。

**预览节奏**：实时模式每 `LIVE_EVERY = 500ms` 抓一帧（`preview/mod.rs:316`）；最后一次
CUA 动作后 8s 进入 800ms 淡出，淡出期间每 16ms 推一次 alpha。计时器只在仍有
抓帧/淡出/待隐藏任务时存在（第一段实时流还没有画面时也会先抓一帧再显示）；隐藏后
变 `None`，runloop 回到纯等待，不空转（`preview/mod.rs` 的 `next_tick` /
`main.rs` 的 `preview_at`）。
抓帧路径整段包在 `autoreleasepool` 里，否则 CGImage/NSImage 会一路攒到上百 MB。

**App Nap**：隐藏态定时器会被系统降频到几乎不触发，所以启动时调
`NSProcessInfo.beginActivity`（`main.rs` 的 `begin_activity`）挡住 App Nap。

### 3.1 窗口与休眠行为

- **点 ✕ / ⌘W** → 窗口隐藏，dsh 继续跑（不走退出）；托盘图标与菜单栏都还在。
- **隐藏 `DSH_X_HIBERNATE_SECS`（默认 60s）后仍隐藏** → 休眠：页面卸成 `about:blank`，
  2s 后对**我们这条** WebContent 直接 `SIGKILL`（`app/shell.rs:114-132`），
  原页面进程占的 450–530MB 这时才真还给系统。**不加载「已休眠」占位页**——窗口本来就藏着，
  再加载一页只会多留一个渲染进程。
- **点 Dock / 托盘「打开 DSH X」** → 唤醒：60s 内页面还活着就只是亮出来，**不重新加载**；
  已休眠才重新导航上次的 URL；dsh 若不在（崩溃/被杀）则重新拉起。
- **只有两态**：App 活着 → dsh 活着（远程一直可用）；App 退出 → dsh 跟着走。
  没有「定时停服务器」——不需要远程时直接退出 App。
- **「桌面壳」是注入出来的**：官方 UI 靠 `document.documentElement.dataset.platform === 'darwin'`
  判断自己在桌面壳里。WebView 里没有 Electron，所以壳在页面加载前注入
  `data-platform="darwin"`（延后到布局挂载后：属性打早了页面起不来）、
  `assets/desktop-next-window-controls.css`（逐字取自 NEXT 2.0.28 的 `installWindowStyles()`），
  以及留白带上的 `mousedown → dshx:drag` / 双击 `→ dshx:zoom`（`WKWebView` 不认
  `-webkit-app-region`，只能 IPC 回 Rust 调 `drag_window()`）。

---

## 4. 配置与数据目录

三处目录，职责不重叠：**dsh 自己的数据全在 `~/.dsh`；壳自己的状态全在
`~/Library/Application Support/DSH X`；日志单独在 `~/Library/Logs/DSH X`。**
壳不写用户的 `cordis.patch.yml`；唯一会写 `~/.dsh` 的地方是内置插件安装（§7）。

路径字符串只出现在 `support/paths.rs` 一处（`data_dir()` / `support_dir()` / `url_txt()` /
`dsh_pid()` / `dsh_port()` / `instance_lock()` / `instance_pid()` / `log_dir()` / `log_file()` /
`log_rotated()`），别处一律调这些函数。

| 路径 | 谁写 | 存什么 | 能手动改吗 |
|---|---|---|---|
| `~/Library/Application Support/DSH X/instance.lock` | 壳（`main.rs:736` 单实例段） | flock 用的空锁文件 | **别删**：锁的是 inode，删掉/替换后新实例能立刻再拿到锁，等于单实例失效 |
| `…/DSH X/instance.pid` | 壳（`main.rs` 单实例段） | 当前壳 pid（仅用于「把已有实例叫到前面」） | 可删 |
| `…/DSH X/dsh.pid` + `dsh.port` | 壳（`host/port.rs`，原子写） | 自己拉起的 dsh 的 pid 与端口（两文件成对读）；崩溃后只用它认领孤儿 | 可删；壳就不再回收上次的 dsh（不会误杀，端口也不会自己换） |
| `…/DSH X/url.txt` | 壳（`host/auth.rs:24`，0600） | 带 token 的完整访问 URL | 可删；**含访问令牌，别外传** |
| `…/DSH X/remote.json` | 壳（菜单「工具 → 远程配置…」的表单写；「打开配置文件…」写空模板） | 公网地址 `publicUrl` + 额外放行的 authority `trustedHosts`（`host/remote.rs`） | **可以改**：改完点「重新加载远程配置」，不用退 App；表单保存会自动重启 dsh |
| `~/Library/Logs/DSH X/DSH X.log`（+ `.1`） | 壳（`main.rs:128`） | 全部 stdout/stderr（含 dsh 输出），2MB 轮转，只留一份 | 可删；`DSH_X_LOG=0` 关掉落盘 |
| `~/.dsh/`（`DSH_HOME` 可覆盖） | dsh 自己 | `profiles/web/`（`node_modules`、`cordis.patch.yml`）、`sessions/`、`attachments/` | 是用户主目录，随便改；壳只读其中三处（见下） |
| `~/.dsh/profiles/web/cordis.patch.yml` | **用户 / dsh UI** | 插件配置（含 `ui-cua` 的 helper 路径） | 可以手改；壳**不写**它 |
| `~/.dsh/sessions/<slug>/<session>/session.v4.jsonl.zstd` | dsh | 会话事件流（含 CUA 动作与截图 attachment 引用） | 只读；**壳不读它**（浮窗改由页面插件从事件流直接送，见 §6） |
| `~/.dsh/attachments/v1/objects/…` | dsh | 截图对象（按 sha256 分桶） | 只读；删了浮窗就没图 |

壳对 `~/.dsh` 的读只有两处：`cua/feed.rs`（只读 attachment 对象字节——事件本身由页面
插件送来）、`cua/helper.rs`（只在 `profiles/*/cordis.patch.yml` 里找 helper 路径，用来指路）。
写只有一处：`host/embed.rs`（内置插件装进 `profiles/web/dshx-embed/<名字>`，在
`node_modules/<名字>` 建一条相对符号链接，并在 `package.json` 的 `dependencies` +
`dsh.profile.bundles` 各登记一条）。

---

## 5. 启动链路

1. **自检入口**（`main.rs`，先于一切）：`DSH_X_EMBED_TEST` / `DSH_X_RESOLVE_TEST`
   命中就只打印结果后退出，不开窗口。用来在无 GUI 环境验证逻辑。
2. **日志接管**：`init_logging()` 打开 `~/Library/Logs/DSH X/DSH X.log`，2MB 轮转，然后
   `dup2` 到 stdout/stderr —— 之后所有 `eprintln!`（包括 dsh 子进程的转发）都落盘。
3. **读配置**：`Config::from_env()` → 端口、host、bin、休眠秒数、健康间隔、各种开关（§9）。
   bin 认 `DSH_X_BIN`，旧名 `DSH_BIN` 仍兼容。
4. **单实例**：`data_dir/instance.lock` 上 `flock(LOCK_EX|LOCK_NB)`。拿不到锁 →
   `NSRunningApplication activateWithOptions:` 把已有实例叫到前面 → **本进程静默退出**。
5. **回收上次的自己**：`cfg.reclaim_and_repick()` —— 只认 `dsh.pid`/`dsh.port` 记录：
   记录的 pid 还活着、且 `lsof` 显示正是它在监听这个端口，才 `SIGTERM` 进程组，
   10s 不退则 `SIGKILL`，然后重挑端口。没有记录 / pid 已死 / 端口对不上 → 一律不杀，
   日志写明原因（`端口 P 被其它进程占用（…），不回收`），**不换端口**：留到第 9 步报错。
   **不再看命令行**：正常 `dsh web` 的 argv 里没有可依赖的标记。
6. **建窗口**：1200×800（最小 640×400），去掉标题栏但保留红绿灯（`hide_titlebar` +
   `chrome::position_traffic_lights`），页面顶部让出 48pt 给红绿灯，那段留白可拖可双击缩放。
7. **建 WebView**（只建一次，永不重建）：注入 chrome/cua/guest 三段脚本，加载「加载中」占位页。
8. **托盘 + 菜单 + 预览浮窗** 就位；挂 3s 后复查红绿灯的只读自检。
9. **拉起 dsh**（`DSH_X_STATIC` 时跳过）：
   - 先 `embed::prepare("web")` 把包内插件同步进 profile（失败只打日志，不挡启动）；
   - `supervisor::start(port, base, bin, host)`：
     - 探测端口：**Refused** → spawn；**非 HTTP** → 报 `port_busy`（错误页写清占用者，
         且**不换端口**）；**HTTP** →
       - `needs_auth`（无 token 请求拿到 401）→ 认领本 App 遗留 dsh 杀掉重拉，否则报
         `port_busy`（端口上是别人的 dsh，token 拿不到；同样不换端口）；
       - 不需要认证 → **复用**（`UserEvent::Reusing`），直接导航，不 spawn。
   - spawn 命令行：`dsh web --no-open --port <P>`；设了 `DSH_X_HOST` 时补
     `--host <ip> --trusted-host <ip>:<P>`。**壳不注入任何 `--patch`**：内置插件走 profile
     安装（§8），CUA 也不再靠 patch 钉 helper 路径。子进程 `setsid`（独立进程组，
     壳被强杀也不带走它），`PATH` 用 dsh 所在目录打头。
   - 读 stdout 抓 `dsh web: …token=…`；抓到就写 `url.txt` 并 `Navigate`。
     端口先 HTTP-ready、5s 内仍没 token → 导航无 token 的 base；60s 没 ready → `timeout`。
10. **健康巡检**：导航成功后起 `start_health(base, …)`，base 取 `Config::base()`
    （远程模式就是绑定的网卡地址，不是写死的回环），连续 3 次探测失败 → 错误页 `unreachable`。
11. **渲染进程看门狗**：页面就绪后每 20s 检查一次页面进程是否还在；不在就静默重载一次，
    再死才报错（不重建 WebView）。休眠中跳过这项检查，否则会把我们自己杀掉的进程当成崩溃。

**端口**：默认 **3080**（与 `dsh web` 惯例一致，反代/隧道直接对着它写）。**被占就报错，不换端口**：
隧道那边（例如 frpc 的 `localPort`）写死的是这个数，壳偷偷换端口只会让公网 503 而用户看不出原因，
所以宁可让错误页说清楚「谁占着、隧道指着它、释放或改隧道端口」。端口只由壳决定，dsh 从不自己挑。

---

## 6. 预览浮窗（CUA 被操作应用的小窗）

agent 操作桌面时，壳里浮出一个小窗显示「正在操作的那个应用」。它是主窗口内容视图里的
一块 `NSView`（`src/preview/mod.rs`），**不是第二个 WebView**，也没有第二个 WebContent 进程。

数据来源是**页面里的会话事件流**：内置插件 `plugins/cua-preview` 订阅「正在跑」的会话
（`uiSession.sessionStatus` 里 `running`），把 `tool/ptc-dispatch` 里 `name === "cua"` 的
那几条（以及老式 `cua_*` 工具调用）原样经 `window.ipc.postMessage('dshx:cua:<json>')` 送进壳。
壳侧 `src/cua/feed.rs` 只做三件事：解析、把 `appHandle` 学成 pid/bundle、生成一行摘要；
截图字节仍按 attachment 引用去 `~/.dsh/attachments/**` 读，**不碰屏幕录制权限**。
只有实时模式（`DSH_X_PREVIEW_LIVE`，默认开）才用 `CGWindowListCreateImage` 抓目标 pid 的一帧。

为什么不再 tail 日志：日志是分帧 zstd，要自己找活跃会话、维护偏移、遇到格式变化就哑；
而页面本来就从宿主收着完整事件（含截图 attachment 引用），一条 IPC 就够，壳还能省掉
`ruzstd` 依赖。「只有跑完才有图」这一点没变——截图是 cua 调用的**返回值**，事件流里最早也在
settle 时出现。

| 项 | 值 |
|---|---|
| 画面 | 直接画到复用的 `NSBitmapImageRep`，Retina 2x，缩略到 ≤720×480 |
| 尺寸 | 360×240pt，挂在主窗口内容视图左上，避让红绿灯（`INSET_X=12`、`INSET_TOP=56`） |
| 圆角 | 18pt，画面 `addClip()` 裁进圆角内（不然方角会盖掉圆角） |
| 描边 | 1px 白 12%，比投影轻、又不压暗画面 |
| 名字 | 左下角胶囊（高 28pt），15pt 白字；**只在 hover 时出现**（和 × 一起） |
| 关闭 | 右上角 20pt ×，同样只在 hover 时出现；关掉后静默 20s 或换目标会自己回来 |
| 自动隐藏 | 最后一次 CUA 动作后 8s 开始淡出，alpha 800ms 线性到 0 后 hidden；hover/拖动时顺延，新动作会把画面拉回来 |
| 位置 | 拖动后记住（写进 STATE，跨会话不落盘）；尺寸变化按中心锚定，不会弹回左上角 |
| 按需抓帧 | 每帧对位图做 FNV-1a 采样摘要，内容没变就不重绘、不吃 CPU |
| 内存 | 每帧开一个 `autoreleasepool`：不手动收的话 CGImage/NSGraphicsContext 会一路攒到 170MB+ |

排障：`DSH_X_DEBUG=1` 打印浮窗窗口号与位置；`screencapture -l <窗口号>` 只截这一块。
不接真实 CUA 也能看效果：`DSH_X_PREVIEW_DEMO=1`（合成一条动作，锁定壳自己的 pid
走实时抓帧）或 `DSH_X_PREVIEW_DEMO=/path/to.png`（显示那张图）；`DSH_X_PREVIEW_PID=<pid>`
则直接抓某个应用。

---

## 7. 打包与发布

```bash
./scripts/make-app.sh              # → target/dist/DSH X.app
open "target/dist/DSH X.app"
```

- 产出 `target/dist/DSH X.app`：`CFBundleIdentifier=dev.dshx.shell`，版本 0.5.4，
  `LSMinimumSystemVersion=12.0`，`LSEnvironment` 里带 `DSH_X_FROM_BUNDLE=1`。
- **默认内置插件**（`EMBED=1`）：两个 bundle 各拷一份运行时文件进
  `Contents/Resources/embed/`，首次启动装进 `~/.dsh/profiles/web` 并登记
  `package.json`（真身放 `dshx-embed/<名字>`，`node_modules/<名字>` 是指过去的相对
  符号链接，`dependencies` 里写 `link:./dshx-embed/<名字>`）：
  - `dsh-deepseek-chat`：聊天页插件（去掉 `src/`、`v3/`、`*.d.ts`、`*.map` 等）；
  - `dshx-auth-gate`：账号密码门（`lib/` + `bin/` + `cordis.patch.yml`）。**装进去不等于
    启用**：没有任何账号时它自己直通（见 §7.4），不会把人锁在自己窗口外。

  要小包用 `--no-embed`；`--skip-build` 跳过 cargo。
- **ad-hoc 签名**（`codesign --force --deep --sign -`）：没有开发者证书也能跑，但每次重新
  构建签名都会变。**TCC 授权（屏幕录制 / 辅助功能）认的是签名 + bundle id + 路径**：
  换构建、换路径（例如从 `target/dist` 换到 `/Applications`）都要重新授权一次。
- **拖拽插件**：`plugins/dshx-workspace-drop` 会被复制到
  `Contents/Resources/embed/dshx-workspace-drop/`（`package.json` / `index.js` / `client.js`
  三个文件，缺一个就退回「不接管拖拽」）。源码树里直接 `cargo run` 时走
  `plugins/` 那份，不需要打包。
- 安装建议：拖进 `/Applications` 后再授权。放在 `target/dist` 里跑、之后又换位置，
  会出现「系统设置里明明勾了、还是没权限」的假象。
- 未做：DMG、正式签名与公证、自动更新。分发给别人需要他们自行处理「未验证开发者」。

---

## 7.1 拖入文件夹 → 添加工作区

把 Finder 里的**文件夹**拖进 DSH X 窗口松手，等价于点「添加工作区」：壳拦下这次拖拽，
在页面里调 `__dshxShell.addWorkspace(path)`，由页面侧插件执行
`workspaces.create({ path })` + `uiWorkspace.openWorkspace(workspaceId)`（和界面上的
「添加工作区」完全同一条路，所以侧栏会立刻出现这个工作区并打开它的会话）。

实现分三步，缺一不可：

| 半边 | 位置 | 干什么 |
|---|---|---|
| 拿到路径 | `src/platform/drop.rs` | 给 WebKit 自己的拖拽目的地（`NSDraggingDestination`）换实现：`method_setImplementation` 只包 `draggingEntered:` 和 `draggingUpdated:` 两个方法，记下 `NSDraggingInfo` 里的 `file://` 文件夹路径后**立刻调原实现并原样返回**。不改类、不改返回值，拖文件/拖文本的页面行为不受影响。 |
| 页内桥 | `plugins/dshx-workspace-drop/` | 客户端半把 `addWorkspace` 挂到 `globalThis.__dshxShell`，宿主半是空实现。壳启动时写一份只含 `insert:` 的覆盖层文件，用 `dsh --profile web --patch <yml>` 把它插进本次插件树，**不碰用户的 profile、不改 bundles**。 |
| 页内接管 | 同上的 `client.js` | 捕获阶段只听 `drop`：`dataTransfer.items` 里有目录才接管（`preventDefault` + `stopImmediatePropagation`），然后**补发一个 `dragend`** 把页面拖拽浮层的计数清零。不接管时页面原有上传/粘贴逻辑一字不改。 |

边界与已知情况：

- 拖进来的是**文件**不是文件夹 → 不接管（照旧由页面处理）。
- **为什么只包两个方法**：整类 isa-swizzle 过一次，页面拖拽和 `Ctrl+V` 贴图都会坏，已退回。
  单方法包装 + 原样转发，实测页面所有原生拖拽/粘贴行为不变。
- **为什么要包 `draggingUpdated:`**：`draggingEntered:` 只在进入窗口时打一次，路径有效期
  5 秒；用户「拖着停一会儿再松手」会过期。`draggingUpdated:` 在拖拽期间一直打，每次刷新
  时间戳，停多久都不会丢。
- **怎么找目标视图**：遍历视图树，问每个视图 `registeredDraggedTypes` 里有没有文件。
  匹配必须用**包含**而不是等值——这台机器上 WKWebView 报的是老名字
  `NSFilenamesPboardType`（不是 `public.file-url`），等值比会一个都认不出来，
  表现就是「拖了不建工作区」。改名/换系统时先看日志里
  `拖拽目的地: <类名> 注册类型=…` 这一行。
- **为什么要退避重试**：页面刚加载时那个视图还没注册拖拽类型（`registeredDraggedTypes`
  是空的），所以第一次扫描多半落空。页面加载完成后按 2/4/8/12/20 秒退避重扫，装上即止；
  本质是「等 WebKit 自己把类型注册好」，不替它注册、不改页面行为。
- 装不上（WebKit 私有实现变动）时 `intercept_drag_destination` 返回 false，日志里是
  `拖拽目的地: 没找到注册文件拖拽的视图`，拖拽回到原生行为，不会崩。
- **重复拖同一个目录**：`workspaces.create({ path })` 按 canonical 路径幂等，返回已有工作区，
  随后照常 `openWorkspace` 切过去，不会报错。
- **浮层卡住的老坑**：我们吞掉了 `drop`，页面 `installDocumentDropEvents` 的 `dragDepth`
  永远回不到 0，浮层会一直挂着。所以接管后必须补发 `window` 上的 `dragend`（它的 `reset()`
  不看事件内容），这一条不能省。
- `DSH_X_DROP_TEST=<绝对路径>` 是自检钩子：页面起来 3s 后当作一次「拖入」处理，用来验证
  「拖进来之后」那半段（不模拟原生拖拽本身）。

---

## 7.2 消息提醒（横幅 / Dock 角标 / 点回会话）

壳关在后台时，会话跑完、等你批准、问你问题这三种「需要你」的时刻要能看见。
四条通路按「用户此刻在不在看」分级：

| 情形 | 壳做什么 |
|---|---|
| 窗口可见 **且** App 在前台 | 什么都不做，只留一行调试日志——人正看着，别打扰 |
| 藏在后台 | ① 有通知权限发一条系统横幅；② Dock 角标 = 待处理数 |
| 点横幅 / 点 Dock / 托盘「打开」 | 唤醒窗口并**打开那条会话**（页面已休眠就先记 `pending_open`，桥就绪后补上） |
| 有会话在跑 | 休眠往后推（否则页面一卸，跑完的结果根本没人在页面上报），**最多推 30 分钟**——长任务不能把内存一直占着 |

实现分三块，各管一段：

| 半边 | 位置 | 干什么 |
|---|---|---|
| 页内半 | `plugins/dshx-notify/client.js` | 订阅 `uiSession.sessionStatus`——**跟侧栏未读红点同一份状态**，所以「前台正开着的那个会话，又一次完成不算未读」这条规则天然一致。差分出三类事件：`completionUnread` 由假变真 → 完成（带 `completionFailed`）；`pendingInteraction` 变化 → 等批准 / 等回答；`running` 计数 → 在跑几个。凑成 `dshx:attention/<unread>/<busy>` 三条 IPC，并暴露 `globalThis.__dshxNotify.openSession(id)` 给壳回调（不走 `__dshxShell`：拖拽插件把它 `Object.freeze` 了）。 |
| 壳 | `src/app/shell.rs` + `src/main.rs` | 认三条 IPC（必须排在 `dshx:log:` 那条链**前面**）、`UserEvent::{Attention, AttentionClick, Unread, Busy, BridgeReady}`；横幅标题按 kind 映射（done+failed → 会话失败）、正文用会话标题（`SessionSummary.displayTitle`）；点横幅 → `AttentionClick` → `wake()` + 页面里调 `openSession`。 |
| 系统 | `src/platform/notify.rs` | `dlopen` 运行系统的 `UserNotifications.framework`，类名运行时取——**链接期不依赖**它，老系统/未打包成 `.app` 时只是没有横幅，角标照旧。横幅点击由 `UNUserNotificationCenterDelegate` 的 `didReceiveNotificationResponse:` 接回来，`userInfo[@"session"]` 带会话 id。 |

边界与已知情况：

- **通知权限只影响横幅**。第一次启动会弹「DSH X 想给你发通知」；不给也还有 Dock 角标
  （不需要任何权限）。没授权时 `addNotificationRequest` 静默丢弃，日志里照常有「提醒」那行。
- **必须先打包成 `.app`**：`UNUserNotificationCenter` 在无 bundle 的裸二进制里会直接抛异常。
  `available()` 先看 bundle id 再看框架，非 `.app` 形态自动退回「只有角标」。
- **`completionHandler` 不能在这里就撒手**（踩过一次，见 §8）。`addNotificationRequest:withCompletionHandler:`
  不保证把 block 拷走，`RcBlock` 一 drop 回调就成了野指针：崩在
  `dispatch_call_block_and_release` 调 invoke 那一下，`EXC_BAD_ACCESS / SIGBUS`。
  现在统一用 `handler()` 把那一份引用交给系统（进程结束才回收，一次几十字节）。
- **前台判定要两个条件**：`window.is_visible() && NSApp.isActive`。只看 `isActive` 会把
  「窗口藏了但 App 还是活动应用」算成「人在看」，横幅就永远不出来。
- `DSH_X_NOTIFY_TEST=<会话 id>` 是自检钩子：页面桥就绪后自动走一遍
  「藏窗口 → 合成一条回答完成 → 角标 2 → 模拟点横幅 → 打开会话 → 角标清零」。
- `DSH_X_NOTIFY_NOASK=1` 只查授权状态（`getNotificationSettingsWithCompletionHandler:`），
  不弹系统授权框——自测用，免得每跑一次都打断人。

## 7.3 语音输入（麦克风）

页面插件 `@deepseek-ai/dsh-experimental-voice-input` 靠 `getUserMedia` + `MediaRecorder`
录音，再把音频交给 host 识别。WKWebView 只有在**进程的 Info.plist 里有
`NSMicrophoneUsageDescription`** 时才暴露 `navigator.mediaDevices`——缺这条时插件直接
报「当前浏览器不支持录音，请使用支持麦克风的浏览器」，和浏览器本身无关。

| 情形 | 结果 |
|---|---|
| 打包后的 `DSH X.app`（`make-app.sh` 写入了麦克风/摄像头用途说明） | `navigator.mediaDevices` 存在；首次录音弹系统「DSH X 想访问麦克风」，允许后正常录音 |
| `cargo run` / 裸二进制 | 没有 bundle Info.plist → `navigator.mediaDevices` 不存在，语音输入报「不支持录音」。属预期，验语音请用打包后的 App |

页内权限由 wry 的 `with_permission_handler` 直接放行（`PermissionKind::Microphone / Camera`），
系统那层才弹 TCC 授权框；拒绝后插件报「麦克风权限未开启」。录音只在本地做，
识别用本地模型还是云端由插件自己的设置决定。

---

## 7.4 远程访问（局域网 / 公网 + 账号密码门）

两个插件各管一段，**壳只负责把参数传给 dsh**，不参与鉴权：

| 层 | 谁做 | 作用 |
|---|---|---|
| 传输 | 用户自己的 frp / 反代 | 把公网域名打到本机端口 |
| 放行 | dsh 的 `--public-url` / `--trusted-host`，由壳从 `remote.json` 读出后透传 | 不配就 403 `UntrustedHost`：dsh 只认回环来的 Host |
| 认证 | 插件 `dshx-auth-gate` | 账号+密码换 30 天 cookie，挡住所有页内与 API 请求 |

配置走 `~/Library/Application Support/DSH X/remote.json`：

```json
{
  "port": 3080,
  "publicUrl": "https://d.xfeng.cc",
  "trustedHosts": ["d.xfeng.cc", "192.168.31.149:3080"]
}
```

- `port`：固定本机监听端口。隧道那边写死了「域名 → 本机端口」（例如 frpc 的
  `d-site` → `127.0.0.1:3080`），端口每次自己挑就会时通时不通。优先级：
  `DSH_X_PORT` > 本字段 > 默认 3080。**被占不会换端口**（换了隧道就对不上），只会报错。
- `publicUrl`：手机/外网用的地址，会作为 `--public-url` 传给 dsh（dsh 打印的 token 链接
  就用它）。地址里的 authority 自动算进放行名单。
- `trustedHosts`：额外放行的 `host[:port]`，局域网直连（如 `10.0.89.102:3080`）要写进来。
- 环境变量 `DSH_X_PUBLIC_URL` / `DSH_X_TRUSTED_HOSTS` 优先级高于文件，且**追加**、不覆盖文件内容。
- 菜单「工具 → 远程配置…」在页面里弹出表单（公网地址 / 监听端口 / 额外受信地址），
  保存时壳做校验、原子写 `remote.json`、再重启 dsh 子进程，页面随导航刷新；不用退 App。
  表单在 `assets/js/remote-settings.js`（Shadow DOM，样式与宿主页隔离）：提交走
  `dshx:remote:save` IPC 回到壳，结果由壳 `evaluate_script` 调
  `window.__dshxRemoteSettings.result({ok,error})` 送回表单显示。
- 想要手改文件：菜单「工具 → 打开配置文件…」用默认编辑器打开同一份 JSON（没有就写空模板），
  改完点「重新加载远程配置」。环境变量在覆盖文件时，表单里会提示「改这里不生效」。
- 没配公网地址时，「复制公网访问链接」置灰。
- **窗口始终导航到本机 `http://127.0.0.1:<port>/?token=…`**：dsh 广播的是公网地址，
  但壳会把它改写成同一条路径+查询串的本机地址（`host/auth.rs:localize`）。理由：
  这台机器上公网域名未必解析得通，而 token 只跟监听器有关；公网链接另存进 `url.txt`
  供「复制远程访问链接」使用。

门的取舍（细节见 `plugins/dshx-auth-gate/README.md`）：

- **本机窗口也要登录**：门对所有请求生效（含 `127.0.0.1:3080`），桌面 App 窗口同样
  走一次登录，之后 30 天免登录。想跳过可以在 `lib/index.js` 的 `apply()` 里给
  `Host` 是本机 authority 的请求放行，但要清楚这正是「本机=已信任」的假设。
- **没有账号时门是关的**（pass-through）。随 App 分发时装进去就加载，若默认全挡会把
  用户锁在自己窗口外面；建第一个账号才是启用动作，下次启动生效。
- cookie 是服务端会话（存 `~/.dsh/auth-gate/state.json`），撤销/改密/降级 TTL 用
  `dshx-gate` CLI；`scrypt` 参数固定，单次校验 60–100 ms，本身就是限速的一部分。
- 登录页、`/__gate/*` 路由由插件自己注册；页面侧用 `cordis.patch.yml` 的 client 段接
  `login-page` 槽位。

---

---

## 8. 关键设计决策与教训

| 决策 | 原因 |
|---|---|
| 用 objc2 直接调 AppKit/WebKit，不写 Swift | 不需要 Xcode 工程与 Swift 运行时，二进制 1.4MB；代价是所有 AppKit 调用都是 `unsafe` + `msg_send!`，必须成对管理 retain/release |
| 只建一次 WebView | 重建会泄漏一整个 WebContent 进程（唤醒后并存、旧的 256MB 不回收） |
| 休眠 = `about:blank` + **SIGKILL 页面进程** | 只清 bfcache/换 `about:blank` 只把脏页压缩换出，footprint 仍 400MB+；只有杀进程真的把物理内存还给系统。休眠时**不加载占位页**：窗口藏着，用户看不到，加载只会多一个渲染进程 |
| 菜单事件单消费者 | `muda::MenuEvent` 是全局通道，多个消费者会互相抢事件（表现为托盘菜单点不动） |
| 内置插件不用 `--patch` | patch 里写 `name: ./dsh-deepseek-chat` 会被解析成 `file:///…` 目录 URL，ESM 不支持目录导入；而且会丢掉 bundle 语义（`dsh.bundle.patch` / `dsh.client`）。改为直接装进 profile 的 `node_modules` 并登记 `package.json` |
| 内置插件落 `dshx-embed/` + `node_modules` 里一条链接 + `dependencies: link:./dshx-embed/<名字>` | 三步缺一不可。① `dependencies` 必须**有**这个键：插件管理界面的「已安装」标记就是 `Object.keys(dependencies)` 算的（`dsh-plugin-manager` 的 `readBundles`），不写的话插件行会从「插件」界面消失。② 值不能指向 `node_modules` 自己：`link:./node_modules/<名字>` 是自指 link，pnpm 在 `linkDirectDepsOfProject` 阶段把实体目录移进 `.ignored` 并删掉，dsh 随即报 `cannot resolve profile bundle "<名字>"`。③ 指向 `node_modules` 之外的真实目录才是 pnpm 认识的正常写法，`install` / `install --frozen-lockfile` / `add` / `remove` 全都不动它。链接被外部删掉时 pnpm 不重建（`Already up to date`），所以每次启动 `ensure_plugin` 都自己补一次。旧版本直接躺在 `node_modules` 里的实体目录会被 `adopt_legacy_install` 搬到 `dshx-embed/`。另有一条同类坑：`node_modules/.modules.yaml` 里残留的 `hoistedLocations` 记录会让 pnpm 重建整个 `node_modules`，`repair_manifest` / `repair_hoisted_locations` 每次启动都会把这两种毒记录清掉 |
| 休眠/唤醒只做两态 | 用户明确不需要「关了壳还让服务器活着」；定时停 dsh 是多余状态机，已删 |
| 拖文件夹走「加工作区」，不接 `__DSH_HOST_PATHS__` | Web 端本来就有桌面版钩子（`globalThis.__DSH_HOST_PATHS__.pathFor(file)`），接上后拖文件夹会变成输入框里的**文件夹引用条**，不是「添加工作区」。两条语义互斥，按需求选前者；接钩子这件事留给「拖文件变成 @ 引用」的单独需求 |

### 教训：`--patch` 里带 `config:` 会**整份替换**插件配置

壳曾经为了把 CUA helper 钉到固定路径，用 `dsh web --patch cua-helper.yml` 注入：

```yaml
- id: ui-cua
  name: "@deepseek-ai/dsh-cua"
  config:
    <helper 路径键>: <固定副本路径>
```

patch 层里只要出现 `config:`，就是**整份替换**该插件的配置，不是深合并。后果：
插件设置页读出来是错的（回显为关/旧值），保存时报「设置未保存，请重试」——用户以为
是 UI bug，其实是壳把配置顶掉了。

现状：**壳不注入任何 `--patch`**，也不再 pin helper 路径。helper 的 `.app` 每次按
`native/bin/darwin-<arch>/current.json` 的 hash 现算（`cua/helper.rs`）；启动时顺手删掉
早期版本留在数据目录里的 `Computer Use/current` 与 `cua-helper.yml`（只删我们生成过的
这两样），并打一行当前状态：路径、是否可执行、是否已授权。

为什么 pin 没用：helper 是 ad-hoc 签名，TCC 记的是 **cdhash** 而不是路径。升级换掉
helper 后旧授权本来就对不上，pin 路径并不能跨升级保住授权，却会让 dsh 继续跑旧副本；
旧实现还要写 `cua-helper.yml`，正好触发上一条「整份替换插件配置」。若将来必须用 patch，
只能带 `config:` 之外的字段，或先读原配置再写回整份。

### 教训：completion block 交给 ObjC 之后不能再自己撒手

第一版消息提醒在 `addNotificationRequest:withCompletionHandler:` 里传了 `&*block`，
`banner()` 一返回 `RcBlock` 就析构。日志看着一切正常（「提醒 回答完成」那行都打出来了），
一两百毫秒后整个 App 直接没——崩溃报告是
`EXC_BAD_ACCESS (SIGBUS)`，栈顶没有符号（PC 落在数据里），
frame 1 是 `_dispatch_call_block_and_release`：

```
0  ???                        <-- invoke 指针已经是垃圾
1  libdispatch _dispatch_call_block_and_release
2  libdispatch _dispatch_client_callout
3  CoreFoundation __CFRUNLOOP_IS_SERVICING_THE_MAIN_DISPATCH_QUEUE__
```

也就是说：**框架没把 block 拷走**，回调被 libdispatch 从队列里取出来时，
那块内存早就还回去了。现在统一走 `notify::handler()`：`RcBlock::as_ptr` 取出薄指针，
`mem::forget` 把那份 +1 引用交给系统，进程结束才回收。

同一类坑还有两处：`requestAuthorizationWithOptions:` 与
`getNotificationSettingsWithCompletionHandler:`，一并改成 `handler()`。

判据：**任何传给 ObjC 的 completion handler，只要不能在调用返回时确定框架已经
Block_copy，就必须由我们保证它的寿命**。角标（`setBadgeLabel:`）不用 block，
所以一直没被这个问题咬到。

### 教训：ObjC block 的 `invoke` 在偏移 **16**，不在 24

修好上面的野指针之后，真点一次横幅又是同一个 `SIGBUS`，但栈不一样了：

```
0  ??  __block_descriptor_80_e8_32o40o48r_e5_v8?0l   <-- PC 落在 block 元数据里
1  DSH X                                   (我们的 delegate)
2  UserNotifications -[UNUserNotificationCenter didReceiveNotificationResponse:withCompletionHandler:]
3  libdispatch _dispatch_call_block_and_release
```

自己解 block 布局时把 `flags` / `reserved` 都写成了 `usize`：

```rust
isa: *const c_void, flags: usize, reserved: usize, invoke: Option<fn(*mut c_void)>
```

真实 ABI 是 `isa | int32_t flags | int32_t reserved | invoke | descriptor`
——两个 4 字节字段，`invoke` 在 24 字节结构的偏移 **16**。按两个 `usize` 算，
`invoke` 读到的是偏移 24 的 **descriptor 指针**，跳过去就落进块描述符的数据里，
符号就是那个 `__block_descriptor_…`。

现在把这些手写布局全删了，直接 `block2::Block::call`（它的 `BlockHeader` 就是
真实 ABI）。别为了「少引一个 crate」手写 ABI 结构——省下的依赖远不值一次线上崩溃。

### 教训：壳崩了也要把 dsh 子进程带走

`SIGBUS` 那两次崩溃，App 死了但 `dsh web` 还活着（PPID 变成 1），继续占着端口，
下次启动只能换新端口。现在 `install_exit_signal_handlers()` 除了
`SIGTERM/SIGINT/SIGHUP`，还给 `SIGSEGV/SIGBUS/SIGABRT/SIGILL/SIGFPE` 装了
`on_fatal_signal`：先 `kill(-pgid, SIGKILL)` 带走子进程组，再恢复默认处理重发信号
——这样崩溃报告照常生成，排障不受影响。

### 自测：怎么在不点通知的前提下验真回调

页内合成的 `AttentionClick` 走的是我们自己发的事件，**碰不到**
`userNotificationCenter:didReceiveNotificationResponse:`。补了
`DSH_X_NOTIFY_SELFTEST=1`：拿真 delegate 实例 `msg_send` 那两个回调，
response 传 nil、completion 用堆块顶替，验的正是「拿到 completion → 调它」。
这次修复后日志是「delegate 两个回调都走通，completion 共调用 2 次」。

状态查询：`cua::helper::status()` → `HelperStatus { path, executable, authorized }`。
TCC 没有「只读授权位、不弹窗」的公开接口，`authorized` 以「`.app` 里有可执行二进制」
代理（不可执行时勾了也跑不起来）；菜单/诊断读同一份，找不到时日志给出重装指引。

---

## 9. 开发与排障

### 环境变量

真假判定统一走 `support/env.rs`：`flag()` 认 `1/true/yes/on`，**`0`/`false`/`off`/`no`/空
都是关**；`opt()` 把空串当未设置。

| 变量 | 默认 | 说明 |
|---|---|---|
| `DSH_X_PORT` | 3080 | 监听端口；被占则报错，不顺延（隧道要跟它对齐） |
| `DSH_X_HOST` | 回环 | 绑定地址。给局域网用填网卡 IP（如 `10.0.89.102`）；**`0.0.0.0` 会被 dsh 拒绝**；非回环会自动补 `--trusted-host <ip>:<port>` |
| `DSH_X_BIN` | PATH 查找 | dsh 可执行文件（旧名 `DSH_BIN` 仍兼容，优先 `DSH_X_BIN`） |
| `DSH_X_HIBERNATE_SECS` | 60 | 隐藏多久后卸页面 + 杀页面进程（0 = 关窗即进入） |
| `DSH_X_HEALTH_SECS` | 15 | 健康巡检间隔（0 = 关） |
| `DSH_X_STATIC` | 关 | 不拉起 dsh，只显示占位页（调 UI 用） |
| `DSH_X_LOG` | 开 | `0` 关掉日志落盘 |
| `DSH_X_DEBUG` | 关 | 高频调试日志（IPC 探测、拖动、浮窗位置） |
| `DSH_X_DEBUG_CHROME` | 关 | 启动 3s 后 dump 红绿灯/视图层级 |
| `DSH_X_DEV` | 关 | 启动即打开 Inspector（常驻对象；`0`/`false`/空 = 关） |
| `DSH_X_DEVTOOLS` | 关 | 允许网页检查器（菜单「开发者功能」等价） |
| `DSH_X_METRICS` | 关 | 每 10s 打印一行内存（壳自身 26–28MB 恒定；dsh 侧见 `scripts/memory.sh`） |
| `DSH_X_PREVIEW` | 开 | `0` 关掉预览浮窗 |
| `DSH_X_PREVIEW_LIVE` | 开 | `0`/`off`/`false` 关掉实时抓帧，只留截图事件流 |
| `DSH_X_PREVIEW_PID` | 空 | 直接抓指定 pid 的画面 |
| `DSH_X_PREVIEW_DEMO` | 关 | 合成一条演示动作：`1` 自拍（锁壳 pid 实时抓帧），给绝对路径则显示该图 |
| `DSH_X_CUA_HELPER` | 空 | 指定 helper `.app` 路径（跳过自动查找） |
| `DSH_X_EMBED_DIR` | 包内 | 内置插件源目录（调试打包用） |
| `DSH_X_DROP_PLUGIN_DIR` | 自动 | 拖拽插件目录（覆盖 `Resources/embed` 与源码树两处查找） |
| `DSH_X_DROP_TEST` | 空 | 自检：填一个文件夹绝对路径，页面起来 3s 后当作一次「拖入文件夹」处理 |
| `DSH_X_NOTIFY_TEST` | 空 | 自检：页面桥就绪后合成「藏窗口 → 提醒 → 点横幅 → 打开会话」整条流程 |
| `DSH_X_NOTIFY_NOASK` | 关 | 自测用：只查通知授权状态，不弹系统授权框 |
| `DSH_X_NOTIFY_TEST_KEEP` | 关 | 配合 `DSH_X_NOTIFY_TEST`：只摆横幅，不合成「点横幅」 |
| `DSH_X_NOTIFY_SELFTEST` | 关 | 自测：用真 delegate 走一遍两个系统回调入口（验 completion 调用） |
| `DSH_X_EMBED_TEST` / `DSH_X_RESOLVE_TEST` / `DSH_X_BRIDGE_TEST` | — | 自检：装插件 / 解析 dsh 路径 / 页内桥覆盖层，打印后退出 |
| `DSH_X_TRACE_GUEST` / `DSH_X_GUEST_SMOKE` / `DSH_X_AUTO_PROBE` | 关 | 官网子 WebView 排障 |
| `DSH_X_AUTOHIDE_SECS` / `DSH_X_AUTOSHOW_SECS` | 空 | 压测用：自动隐藏/唤醒 |
| `DSH_X_PORT` 优先于 `remote.json` 的 `port` | — | 见 §7.4：固定端口是隧道转发的前提 |
| `DSH_X_PUBLIC_URL` | 空 | 公网地址（如 `https://d.xfeng.cc`），覆盖 `remote.json` 的 `publicUrl`；等于 dsh 的 `--public-url` |
| `DSH_X_TRUSTED_HOSTS` | 空 | 追加放行的 authority，逗号分隔（`a.example,b.example:3080`）；等于若干条 `--trusted-host` |
| `DSH_HOME` | `~/.dsh` | dsh 的 home（壳读会话与 attachments 也走它） |

### 常用命令

```bash
cargo build --release                 # 二进制 → target/release/dshx
cargo run                             # 直接跑（终端会看到日志）
cargo check --all-targets             # 当前无警告

DSH_X_METRICS=1 ./target/release/dshx          # 每 10s 一行内存
DSH_X_STATIC=1 ./target/release/dshx           # 只调 UI，不起 dsh
DSH_X_PREVIEW_PID=$(pgrep -x Safari) ./target/release/dshx
DSH_X_RESOLVE_TEST=1 ./target/release/dshx     # dsh 找没找到
DSH_X_EMBED_TEST=1 ./target/release/dshx       # 内置插件装没装上
DSH_X_BRIDGE_TEST=1 ./target/release/dshx      # 页内桥：找到哪些插件、--patch 长什么样
./scripts/memory.sh 10 5                        # 采样内存曲线（10 次，每 5s）
```

### 排障顺序

1. **双击没反应 / 窗口空白** → 看 `~/Library/Logs/DSH X/DSH X.log`；没有文件说明启动更早就
   失败了（终端里跑一次看 stderr）。
2. **错误页有码** → 按码定位：`not_found`（dsh 没装/路径不对）、`spawn_failed`、
   `port_busy`（端口被别的程序占着，页面会写清是谁、为什么不能换端口）、
   `timeout`（60s 没就绪）、`dsh_exited`、`unreachable`、`renderer_failed`。
3. **远程打不开** → 确认 `DSH_X_HOST` 是具体网卡 IP、防火墙放行该端口；注意绑了网卡就
   不再监听回环（本机也要用那个 IP 访问）。菜单「工具 → 复制远程访问链接」拿完整 URL。
4. **错误页说 `端口 3080 被占用`** → 端口不会自己换（换了隧道就对不上）。错误页里已经写明
   占用者的 pid 与命令行；结束它，或把它挪到别的端口，再点重试。若是本 App 上次拉起的 dsh
   没退干净，日志里搜 `回收` / `不回收` / `SIGKILL`，只有 `dsh.pid`+`dsh.port` 记录在案、
   且该 pid 正在监听目标端口的 dsh 才会被回收。`./scripts/port-selftest.sh` 可独立验证这四条判定。
5. **内存没降** → 确认隐藏超过 `DSH_X_HIBERNATE_SECS`；日志应有
   `hibernate: 卸载页面 -> about:blank` 与杀页面进程的记录；用 `DSH_X_METRICS=1` 对照
   `page=` 是否归零。
6. **浮窗不出现 / 不刷新** → 先看 `DSH_X_DEBUG=1` 的窗口号与抓帧日志，再用
   `DSH_X_PREVIEW_DEMO=1` 验证渲染链路；仍无动作时看页面日志里有没有
   `[cua-preview]` 前缀（插件没装上 / 页面与宿主版本不匹配时它会自己报）。
7. **CUA 没权限** → 系统设置里勾的是「屏幕录制」+「辅助功能」两项，且必须勾 **dsh 自带**的
   那份 helper（`native/bin/darwin-<arch>/<hash>/DSH Computer Use.app`）；换过构建或路径要
   重新授权。清扫旧授权用面板里的「重置」。

### 测试现状

`cargo test` 覆盖 `support/paths.rs`（数据目录层级）、`host/auth.rs`（token、统一 HTTP
探测）、`host/port.rs`（端口占用详情）、`cua/helper.rs`（路径选择 / 可执行判定）、
`cua/feed.rs`（帧解析/去噪）、`app/shell.rs`（内部 URL 判定）、`preview/mod.rs`（淡出
曲线）的纯函数，共 44 个用例；
端口认领走 `scripts/port-selftest.sh` 的进程级自测（真实 `nc` 监听 + 临时 HOME）。
GUI 行为靠 `DSH_X_*` 自检入口与 `scripts/` 下的压测脚本人工验证。
