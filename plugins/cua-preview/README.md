> **v2 变更（按用户 2026-12-20 的最新口径）**：浮窗回归「只显示画面」——
> 360×240 的截图，鼠标悬停右上角出现 ×，按住拖动可把浮窗拖离主窗口（拖走后不再
> 跟随）。**去掉了应用名/动作文字行**，也去掉了自动淡出（`DSH_X_PREVIEW_IDLE_SECS`
> 已失效）。下面第 3~4 节里关于「动作摘要文字」的描述是 v1 设计，保留作历史记录。
> 实时流（B）尚未实现，方案见文末「实时流」一节。

# DSH X 操作预览浮窗（P1 实现文档）

> 状态（2026-12-20）：**P1 已实现并本机跑通**（编译零 warning、13 个单测通过、demo 回放
> 浮窗可见）。剩下的是人工验收第 2~6 项（需要 agent 真调 cua 时观察）。

CUA（`DSH Computer Use.app`）在别的窗口里点击、输入时，用户看不到它在做什么。
本功能在 DSH X 主窗口上挂一个只读小浮窗，实时显示**它在操作哪个应用、做了什么动作**，
有截图就顺带显示截图。

## 1. 边界（先说不做什么）

| 做 | 不做 |
|---|---|
| 在 DSH X 壳里新增一个原生浮窗 | 不修改、不重编、不重签 `DSH Computer Use.app` |
| 复用 dsh 已产生的事件日志作为数据源 | 不引入新的 TCC 授权（不需要录屏/辅助功能） |
| 浮窗用 AppKit 原生绘制（目标 +8~14MB） | 不新增第二个 WKWebView（+50~90MB） |

一句话：**helper 不动，浮窗是 DSH X 的旁路观察者。**

## 2. 数据流

```
dsh runtime ──写──> ~/.dsh/sessions/<slug>/session-*/session.v4.jsonl.zstd
                              │  （分帧追加的 zstd，可增量 tail）
                              ▼
                   src/runtime/cua_feed.rs（后台线程）
                     · 定位活跃会话
                     · 帧边界增量解压
                     · 过滤 cua 事件 → CuaEvent
                              │ UserEvent::CuaPreview
                              ▼
                   src/app/preview.rs（主线程）
                     · 浮窗内容/显隐
                     · 图片来自 ~/.dsh/attachments/v1/objects/<2位>/<sha256>
```

## 3. 数据源事实（本机实测，2026-12-20）

**日志文件**：`~/.dsh/sessions/<slug>/session-<uuid>/session.v4.jsonl.zstd`
当前会话快照 13.8MB / 9976 个 **独立 zstd 帧**，帧头 `28 B5 2F FD`；
从任意帧边界单独解压都成功 → 可「记住偏移 + 扫帧头 + 只解压新增」，不必读全文件。

**动作事件**（代码模式下每个 `cua.*` 调用一条）：

```json
{"type":"tool/ptc-dispatch","seq":4298,"time":1797588493744,"data":{
  "name":"cua",
  "arguments":{"method":"click","params":{
      "appHandle":"112EB9B5-…-AD4D3EF56106:app:35","windowId":"141795",
      "snapshotId":"…","x":600,"y":400,"mouseButton":"right","clickCount":1}},
  "content":[{"type":"text","text":"{…}"}]}}
```

- `appHandle` 形如 `<uuid>:app:<pid>`，**末尾就是目标进程 pid**
  → 用 `NSRunningApplication(processIdentifier:)` 取应用名/图标。
- `windowId` 是 CGWindowID（字符串）。
- 老式工具面（MCP `cua_click` 之类）走 `tool/call`，name 带 `cua` 前缀，同一过滤器兼容。

**画面**：事件 `content[]` 里 `{"type":"image","attachment":{"attachmentId":"sha256:320ce1eb…","mediaType":"image/webp"}}`
→ 落盘在 `~/.dsh/attachments/v1/objects/32/320ce1eb…`，浮窗直接读文件。
只有模型主动 `screenshot/getState` 时才有图，所以是「有图显示图、无图显示动作」。

**已排除的取数路径**：

- helper 的 `takeWindowActivity` 是 **per-owner** 的（`RecentActivity.take(owner:)` 按连接隔离），
  第二个客户端看不到 dsh 客户端的活动。
- 整文件解压不可持续（会话会涨到几百 MB），必须走帧边界增量。

## 4. 浮窗规格（按用户确认）

| 项 | 值 |
|---|---|
| 位置 | 悬浮在 **DSH X 主窗口之上**，锚定主窗口**左上角内侧**（默认内缩 12pt） |
| 跟随 | 主窗口移动/缩放时同步重算原点；主窗口最小化时隐藏 |
| 宽度 | 320pt（图片高度按截图宽高比，最小 96pt，最大 240pt） |
| 层级 | `NSFloatingWindowLevel`，非激活（`canBecomeKey=false`），不抢焦点 |
| 只读 | 不响应键盘；不遮挡系统输入；`sharingType=.none`（自己不进截图） |
| 关闭 | 鼠标移入 → 显示右上角 × → 点击关闭本次运行（托盘菜单可再打开） |
| 内容 | 第一行：应用名（+窗口号）；第二行：动作摘要；下方：截图（若有） |
| 空态 | 最近 8 秒无 cua 事件 → 淡出隐藏；有事件 → 淡入 |

动作摘要文案：

| method | 文案 |
|---|---|
| `click` | `点击 (600, 400)` / `右键 (600, 400)` |
| `drag` | `拖拽 (x1, y1) → (x2, y2)` |
| `typeText` | `输入 "…"`（截断 40 字） |
| `pressKey` | `按键 ⌘⇧A` |
| `scroll` | `滚动 ↓3` |
| `getState` / `screenshot` | `读取界面` |
| `activate` / `show` | `切换到该窗口` |
| 其它 | 原样 method |

## 5. 状态机

```
空闲 ──cua 事件──> 显示（淡入） ──8s 无事件──> 淡出 ──> 空闲
  ▲                  │
  └── 托盘「预览」──┴── 用户点 × ──> 已关闭（本次运行不再自动弹出）
```

## 6. 模块与依赖

> 开关：`DSH_X_PREVIEW=0` 关掉浮窗（连解析线程都不起）。
> 自检：`DSH_X_PREVIEW_DUMP=1` 只解析日志打印最近 20 条；`DSH_X_PREVIEW_DEMO=1` 回放最近一条带图动作；`DSH_X_PREVIEW_DEBUG=1` 打浮窗状态。


| 文件 | 职责 |
|---|---|
| `src/runtime/cua_feed.rs` | 会话定位、zstd 帧增量解压、事件过滤 → `CuaEvent` |
| `src/app/preview.rs` | NSPanel + 图片/文案、跟随主窗口、hover/关闭、显隐状态机 |
| `src/main.rs` | 300ms 轮询线程 → `UserEvent::CuaPreview`；事件循环里 `preview_at` 定时器 + `tick()`（80ms，只在可见时）；隐藏/关窗时 `hide_now()` |

新增依赖（均已在本机 cargo 缓存/可下载）：

- `ruzstd`（纯 Rust zstd 解码，无 C 工具链依赖；本机只有 homebrew zstd，不能依赖 PATH）
- `objc2-app-kit` 0.3（已有 `objc2`/`objc2-foundation` 同版本族）

不引入：HTTP 客户端、WebView、Swift 子进程、任何 TCC 相关能力。

## 7. 内存（本机实测，2026-12-20，debug 构建 + 静态页）

同一台机器、同一页面，交替跑 `DSH_X_PREVIEW=0/1` 各 5 次采样（10s 后每 1s 一次 RSS）：

| 配置 | 壳进程 RSS |
|---|---|
| 关浮窗 | 94.1 / 103.0 MB |
| 开浮窗（无动作） | 107.9 / 122.3 / 126.3 / 140.5 MB |
| 开浮窗 + 一张 1000×1000 图 | 122.1 / 140.2 MB |

读法（别被大数字骗了）：

- 页内 WKWebView 自己在 94~140MB 之间抖，**同一配置两次能差 10MB**，所以只能看量级；
  「开浮窗」相对「关浮窗」的中位差约 +5~14MB。
- 浮窗是**进程内**的 AppKit 视图：**不新增进程**，不加 WebContent，这才是「打包后内存低」的关键；
  替代方案（第二个 WKWebView）会多一个 50~90MB 的渲染进程，直接否决。
- 常驻上限可控：图按 `PIXEL_BUDGET = 2e6` 像素门限（2000×1000，位图约 8MB），超过就只显示文字；
  同一时刻只持有一张 NSImage，换动作即释放。
- 全部 8s 后淡出并 `orderOut`，视图不销毁（复用同一个窗口，避免反复建窗的抖动）。

## 8. 验收清单（P1）

1. `cargo build --release` 通过，`make-app.sh` 产物体积增量 < 300KB。
2. 让 agent 用 cua 点一次按钮：浮窗在主窗口左上角淡入，显示应用名 + `点击 (x, y)`。
3. 让 agent 调 `screenshot`：浮窗显示该截图（与模型看到的一致）。
4. 8 秒无动作后浮窗淡出；再有动作重新出现。
5. 鼠标移入出现 ×，点击后浮窗消失，本次运行不再自动弹出（重启应用恢复）。
6. 拖动/缩放主窗口，浮窗跟随。
7. 两次完整会话后 `pleak`/`ps` 观察壳进程 RSS 增幅 ≤ 15MB，无持续爬升。

## 9. 风险与回退

| 风险 | 处理 |
|---|---|
| dsh 日志格式随版本漂移 | 解析器只认已知字段，未知事件忽略；最坏退化「只显示工具名」，不崩 |
| 帧头字节偶发出现在压缩数据内 | 解压失败即跳过该段并重新对齐（下一帧头继续），不阻塞 |
| 截图为 webp/png | NSImage 原生支持，无需转码 |
| 浮窗挡住主窗口内容 | 位置/尺寸可配置（托盘菜单：显示/隐藏、重置位置） |
| 隐私（浮窗展示他人窗口画面） | 默认跟随动作出现，× 一键关闭，关闭状态本次运行保持 |

## 10. 分期

- **P1（本次）**：动作 + 模型截图 + 显隐/关闭/跟随。
- P2（备选，先不做）：在模型没截图时给实时画面——要么 DSH X 作为第二客户端连 helper socket 主动拉 `screenshot`（`runtimeKey = sha256(helper 可执行文件)`，来自 `/tmp/dsh-cua-<uid>/*.ready`），要么 DSH X 自己用 SCK 抓窗口（需新增录屏授权）。

## 11. 最终实现要点（已落地）

**结构**：浮窗 = `PreviewBox`（`NSView` 子类，`#[unsafe(super(NSView))]`）+ 一个 `NSImageView`（× 关闭钮）。**不要用 `NSBox`**：它会按 `contentView + contentViewMargins` 自己排版，子视图被塞进偏移的小区域，画面缩在左下角——在 NSBox 内部怎么调都修不好（换父类才解决）。

**绘制**：画面由 `PreviewBox` 自己的 `drawRect:` 单层画——先 `NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, 14, 14)` 填充 `rgba(23,23,28,0.92)`，再 `img.drawInRect_fromRect_operation_fraction(self.bounds(), 全幅, Copy, 1.0)`。全程不经过 `NSImageView` 的缩放/对齐/表示选择（就是它把图缩在左下角）。圆角 14pt + `NSShadow`（offset (0,-4)、blur 14、黑 45%）做浮层投影。

**框尺寸跟画面比例走**：`aspect_of(img) -> f64` 取 `img.size()` 的 w/h；`box_size()` 在 `aspect.clamp(0.35, 3.0)` 下算 `(W, W/a)` 或 `(H*a, H)`，所以竖窗口（如「系统设置」358×480）不再在横框里留大片黑边。

**实时抓帧（CuaEvent.pid 驱动）**：`pid` 来自事件 `appHandle` 的 `:app:<pid>` 后缀，是**被操作的目标应用**（`AB:app:35` → 35）。注意 `DSH Computer Use.app`（`dsh-cua-native --serve`）本身是**无窗口的后台服务**，抓它什么也看不到；要看的是它操作的窗口，抓到它操作的窗口就等于「看它操作的视频流」。

**关键坑：位图上下文用户坐标是像素，不是点**。2x 位图宽高各是点数的两倍，翻转/绘制若用点数，图只画进下半块并缩小一半，剩下一半是从没画过的**透明像素**（现象：画面里一大片透明）。正确写法：

```rust
let (pw, ph) = (px as f64, py as f64);  // 像素
CGContextTranslateCTM(ctx, 0.0, ph);
CGContextScaleCTM(ctx, 1.0, -1.0);
CGContextDrawImage(ctx, CGRect::new(CGPoint::zero(), CGSize::new(pw, ph)), cg);
```

**按需抓帧**：每帧画完对位图按 4KB 步长采样算 FNV 摘要，和上一帧相同就返回 `None`，调用方不重绘（省一次整帧合成 + 重提层级）。实测 90 秒采样：min 100MB / p50 116MB / p90 135MB / max 178MB（开启按需之前 p50 132MB）。

**双位图轮转**：`thread_local SLOTS: Vec<(Retained<NSBitmapImageRep>, Retained<NSImage>)>` 两块交替，必须交替否则 `NSImageView`/绘制不刷新；尺寸变了才重建。

**排障口**：`DSH_X_DEBUG=1` 打出窗口号（`screencapture -l <id>` 只截自己窗口，不受遮挡影响）；`DSH_X_PREVIEW_PID=<pid>` 锁定抓帧目标；`DSH_X_PREVIEW_LIVE=0` 关实时流只留截图事件。
