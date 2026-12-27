# 项目结构

壳只做一件事：把 `dsh web` 的输出塞进系统自带的 WKWebView，并且在「不用的时
候」把内存还回去。所有代码按**职责**分四层，依赖只能单向向下：

```
main.rs  ──►  app/  ──►  ┌─ host/     ─┐
                │        ├─ cua/       ├──►  support/   （谁都可以调，它不反过来依赖谁）
                ├──────► ├─ preview/  ─┤
                └──────► └─ platform/ ─┘
```

`host/`、`cua/`、`preview/`、`platform/` 四个模块**平级**，互相不依赖：原生能力不知道
怎么拉起 dsh，dsh 运行时也不知道窗口长什么样。`host`/`cua`/`preview` 都不得引用 `app`，
`platform` 也不得引用 `host`/`cua`/`preview`——需要的小工具下沉到 `support/`。

## 目录

```
src/
  main.rs                入口：日志落盘 + 装配 + 事件循环 + UserEvent 定义（唯一的全局状态交换点）
  app/                   壳自己的 UI 与生命周期，纯 macOS 窗口语义
    shell.rs             App：三态（加载/就绪/错误）、导航策略、隐藏/休眠、重试
    chrome.rs            窗口外观：隐藏标题栏、红绿灯重摆、全屏同步、右键菜单裁剪
    menu.rs              应用菜单（⌘C/⌘V 能用的前提）+ 菜单事件处理函数
    tray.rs              菜单栏图标与菜单项 id
    pages.rs             内嵌的加载中 / 错误占位页（load_html，不落盘；就绪态直接显示 dsh 页面）
  host/                  dsh 进程与它的配置
    config.rs            环境变量 → 运行期配置
    supervisor.rs        启动状态机：探测端口 → 拉起/等待 → 就绪 → 健康检查
    bin.rs               找 dsh 可执行文件（DSH_X_BIN，旧名 DSH_BIN 兼容）
    auth.rs              解析 token URL、写 url.txt、把公网链接改写成本机链接
    remote.rs            remote.json（publicUrl / trustedHosts）读写 + 环境变量覆盖
    spawn.rs             命令行组装与 setsid 拉起
    port.rs              端口探测 + 认领（只认 dsh.pid/dsh.port 记录的 pid 与端口）
    embed.rs             内置 bundle 列表：profile 里没装时才从 App 包里装
  cua/                   CUA 周边（不碰 AppKit 视图）
    helper.rs            helper .app 路径解析 + 状态查询；清理早期 pin 副本
    feed.rs              页面插件送来的会话事件 → CUA 动作/截图一帧（含摘要文案）
  preview/               预览浮窗（NSView，不是第二个 WebView）
    mod.rs               浮窗视图、hover/淡出、位置记忆、抓帧节流
  platform/              macOS 原生能力：wry/tao 没暴露、必须自己补的部分
    mac.rs               NSStatusItem（菜单栏图标）、渲染进程看门狗
    guest.rs             官网子 WebView 宿主（Electron <webview> 的替代物）
    filedialog.rs        <input type="file"> 的 NSOpenPanel 桥
    devtools.rs          Inspector / 诊断信息 / 日志打开
    live.rs              CGWindowListCreateImage 抓帧
    window.rs            原生窗口拖动（NSApp.currentEvent）
  support/               横切工具，不含业务
    errors.rs            错误码与中文文案
    metrics.rs           内存度量（验收用）
    paths.rs             数据目录 / 日志 / 锁文件路径（唯一硬编码处）
    env.rs               DSH_X_* 读取与真假判定（0/false/空 = 关）
    fsx.rs               atomic_write（同目录 tmp + rename + chmod）
    js.rs                JS 字符串字面量转义
assets/                  注入用的 JS/CSS、图标源文件
scripts/                 打包与验收脚本（make-app.sh 是唯一的出包入口）
plugins/                 随包分发的 dsh 页内插件（壳经 --patch 插入 web profile）
  dshx-workspace-drop/   拖入文件夹 → 添加工作区
  dshx-notify/           会话状态 → 未读角标 / 「需要你」提醒
  cua-preview/           会话事件流里的 cua 动作 → 预览浮窗
docs/                    方案与结构文档
```

## 加东西时放哪

| 要做的事 | 放哪 |
|---|---|
| 新增一个菜单项 | `app/menu.rs` 建项 + `main.rs` 的事件分派里处理 |
| 新增原生能力（通知、快捷键、截图） | `platform/` 下新建模块，`app/` 调它 |
| 改 dsh 启动参数 / 换端口策略 | `host/config.rs` + `host/supervisor.rs` + `host/spawn.rs` |
| 新增错误码与文案 | `support/errors.rs` |
| 新增注入到网页的脚本 | `assets/*.js`，在 `app/shell.rs` 的 builder 上挂（脚本内容在 `app/chrome.rs`） |
| 新增 CUA 数据来源 | `cua/feed.rs`（解析一帧；来源是 `plugins/cua-preview`）或 `cua/helper.rs`（路径） |
| 改预览浮窗 | `preview/mod.rs` |
| 新增数据目录/日志路径 | `support/paths.rs`（别处不许硬编码） |
| 读环境变量 | `support/env.rs`（别直接 `env::var`） |

## 两条不能破的约束

1. **WebView 只建一次**，永不重建。实测重建会泄漏一个 WebContent 进程，
   内存目标直接破产；隐藏用「卸页面」而不是销毁视图。
2. **`muda::MenuEvent` 只有一个消费者**。它是全局通道，谁先 `recv` 谁拿走；
   多处消费会让托盘项静默失效（曾经「点退出没反应」就是这么来的）。
   统一在 `main.rs` 的 `Event::MainEventsCleared` 里分派。
