# 项目结构

壳只做一件事：把 `dsh web` 的输出塞进系统自带的 WKWebView，并且在「不用的时
候」把内存还回去。所有代码按**职责**分四层，依赖只能单向向下：

```
main.rs  ──►  app/  ──►  platform/          （app 可以调 platform）
                │
                ├──►  runtime/             （app 可以调 runtime）
                │
                └──►  support/             （谁都可以调，它不反过来依赖谁）
```

`platform/` 和 `runtime/` 之间不允许互相依赖：原生能力不知道怎么拉起 dsh，
dsh 运行时也不知道窗口长什么样。

## 目录

```
src/
  main.rs                入口：日志落盘 + 装配 + 事件循环 + UserEvent 定义（唯一的全局状态交换点）
  app/                   壳自己的 UI 与生命周期，纯 macOS 窗口语义
    shell.rs             App：三态（加载/错误/页面）、导航策略、隐藏/休眠、重试
    chrome.rs            窗口外观：隐藏标题栏、红绿灯重摆、全屏同步、右键菜单裁剪
    menu.rs              应用菜单（⌘C/⌘V 能用的前提）+ 菜单事件处理函数
    tray.rs              菜单栏图标与菜单项 id
    pages.rs             内嵌的加载中 / 错误 / 休眠三态页面（load_html，不落盘）
  platform/              macOS 原生能力：wry/tao 没暴露、必须自己补的部分
    mac.rs               NSStatusItem（菜单栏图标）、渲染进程看门狗
    guest.rs             官网子 WebView 宿主（Electron <webview> 的替代物）
    filedialog.rs        <input type="file"> 的 NSOpenPanel 桥
  runtime/               dsh 进程与它的配置
    config.rs            环境变量 → 运行期配置
    supervisor.rs        启动状态机：探测端口 → 拉起/等待 → 就绪 → 健康检查
    dsh.rs               找 dsh 可执行文件、解析 token URL、回收端口
    embed.rs             内置插件：profile 里没装时才从 App 包里装
  support/               横切工具，不含业务
    errors.rs            错误码与中文文案
    metrics.rs           内存度量（验收用）
assets/                  注入用的 JS/CSS、图标源文件
scripts/                 打包与验收脚本（make-app.sh 是唯一的出包入口）
plugins/                 随包分发的 dsh 插件（dsh-deepseek-chat）
docs/                    方案与结构文档
```

## 加东西时放哪

| 要做的事 | 放哪 |
|---|---|
| 新增一个菜单项 | `app/menu.rs` 建项 + `main.rs` 的事件分派里处理 |
| 新增原生能力（通知、快捷键、截图） | `platform/` 下新建模块，`app/` 调它 |
| 改 dsh 启动参数 / 换端口策略 | `runtime/config.rs` + `runtime/supervisor.rs` |
| 新增错误码与文案 | `support/errors.rs` |
| 新增注入到网页的脚本 | `assets/*.js`，在 `app/shell.rs` 的 builder 上挂 |

## 两条不能破的约束

1. **WebView 只建一次**，永不重建。实测重建会泄漏一个 WebContent 进程，
   内存目标直接破产；隐藏用「卸页面」而不是销毁视图。
2. **`muda::MenuEvent` 只有一个消费者**。它是全局通道，谁先 `recv` 谁拿走；
   多处消费会让托盘项静默失效（曾经「点退出没反应」就是这么来的）。
   统一在 `main.rs` 的 `Event::MainEventsCleared` 里分派。
