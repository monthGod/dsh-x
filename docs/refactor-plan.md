# DSH X 重构整改计划（v1）

> 成文时包名/产品名还是 `dsh-x`；现在 crate 名 `dshx`、产品名 `DSH X`。
> 这份是阶段 1–3 的施工记录，本轮的收尾追加见 §6。

本文是「框架重整」的施工图。目标：目录一眼看懂、依赖方向单向、同一事实只有一处实现。
**行为不变的部分**（阶段 1）与**行为修复的部分**（阶段 2）分两批做，每批结束都必须 `cargo build --release` 通过。

## 1. 目标目录

```
src/
  main.rs            进程引导：自检 → 日志 → 单实例 → 配置 → 起窗口 → 退出清理
  app/
    mod.rs           App 装配：持有窗口、状态机、把四条事件源接起来
    shell.rs         主窗口 + WKWebView + 外链拦截
    chrome.rs        自绘标题栏/红绿灯/拖拽区
    pages.rs         内置占位页与错误页 HTML
    menu.rs          菜单
    tray.rs          托盘
  host/              与 dsh 进程相关的一切（原来散在 runtime/）
    mod.rs
    bin.rs           定位 dsh 可执行文件、版本探测
    port.rs          端口挑选 + 端口认领
    spawn.rs         进程启动、参数、环境变量
    auth.rs          token 生成/写入/认证探测
    supervisor.rs    健康巡检、重启、停止
    embed.rs         内置插件投递
  cua/
    mod.rs           CUA helper 部署与权限入口
    helper.rs        helper 路径/状态查询（**不 pin、不再有 --patch**）
    feed.rs          CUA 事件流 → UserEvent
  preview/
    mod.rs           预览浮窗（原 app/preview.rs）
  platform/
    mac.rs           系统能力（TCC、LaunchServices、版本）
    guest.rs         WKWebView 注入脚本与 JS 桥
    devtools.rs      DevTools / 诊断
    filedialog.rs    文件选择
  support/
    paths.rs         所有路径的唯一来源（data dir、profile、url.txt、pid、日志）
    env.rs           所有 DSH_X_* 环境变量的唯一读取处
    fsx.rs           atomic_write（tmp + rename，权限可指定）
    errors.rs        错误类型与用户文案
    metrics.rs       内存/指标
    log.rs           日志写入
```

依赖方向（硬规则，README 同步）：

```
main → app → { host, cua, preview, platform } → support
platform 可以依赖 support；app 可以依赖 platform。
host/cua/preview 不允许依赖 app；platform 不允许依赖 host/cua/preview。
```

## 2. 迁移映射（阶段 1，纯搬家 + 改 import，不改逻辑）

| 现在 | 之后 |
|---|---|
| `src/runtime/config.rs` | `src/host/config.rs`（配置读取仍只有一处） |
| `src/runtime/dsh.rs` | 拆 `host/bin.rs` + `host/port.rs` + `host/auth.rs` + `host/spawn.rs` |
| `src/runtime/supervisor.rs` | `src/host/supervisor.rs` |
| `src/runtime/embed.rs` | `src/host/embed.rs` |
| `src/runtime/cua.rs` | `src/cua/helper.rs` |
| `src/runtime/cua_feed.rs` | `src/cua/feed.rs` |
| `src/app/preview.rs` | `src/preview/mod.rs` |
| `src/app/{shell,chrome,pages,menu,tray}.rs` | 原地不动 |
| `src/platform/*` | 原地不动 |
| `src/support/errors.rs`, `metrics.rs` | 原地不动 |
| — | 新增 `support/paths.rs`、`support/env.rs`、`support/fsx.rs`、`support/log.rs` |

阶段 1 出口：`cargo build --release` 绿、`cargo clippy` 无新增警告、App 能起、预览浮窗能出。

## 3. 阶段 2：行为修复（已拍板）

1. **远程健康巡检 P0**：`start_health` 收 `&Config`（或 base 字符串），探 `cfg.base()` 而不是写死 `127.0.0.1`。
2. **错误页文案**：`support/errors.rs` 里的 `DSH_BIN` 全部改成 `DSH_X_BIN`（并在 `host/bin.rs` 同时认旧名做兼容）。
3. **删休眠占位页**：删除 `show_sleep`/`load_html` 占位页路径；休眠就是隐藏窗口 + 停动画，不重载页面。
4. **彻底删 patch**：删除 `overlay_patch`、`DSH_X_CUA_PATCH`、`patch_enabled`、`--patch` 参数拼装及其注释；README §8 的教训段落保留（作为历史结论），但不再提该开关。
5. **合并 is_internal**：`main.rs` 内联判定改为调用 `app::shell::is_internal`（或下沉到 `support`）。
6. **路径收敛**：`support/paths.rs` 提供 `data_dir()`、`support_dir(name)`、`url_txt()`、`dsh_pid()`/`dsh_port()`、`log_dir()` 等，消灭 7 处字符串硬编码；另含 `Application Support/dsh-x` → `Application Support/DSH X` 的一次性迁移。
7. **env 收敛**：`support/env.rs` 统一 `flag(name)`/`num(name)`/`opt(name)`，修正“`0` 也算开”的语义（`0`/`false`/空 → 关）。
8. **原子写**：`support/fsx.rs::atomic_write(path, bytes, mode)`，先用于 `url.txt`(0600)、`dsh.pid`、`dsh-config` 类小文件。
9. **README**：内存数字只写壳自身（26–28MB），dsh 侧数字由 `scripts/memory.sh` 输出；§9 清单勾掉已完成项。

## 4. 阶段 3：验证

- `cargo build --release`、`./scripts/make-app.sh`、安装 `/Applications`、冷启动一次
- 冒烟：首屏可加载、菜单「复制远程链接」、预览浮窗、两个设置开关可保存
- 远程模式：`DSH_X_HOST=<网卡IP>` 起一次，确认 30s 后不出现 unreachable 错误页

## 5. 不做（本轮范围外）

- 不引入 async runtime、不改用 Tauri
- ~~不动 CUA helper 的固定路径/软链策略~~ **已完成**：不再 pin 路径，按 dsh 包内
  `native/bin/darwin-<arch>/current.json` 现算，并清理早期留在数据目录的副本
- ~~不给 objc2 视图补 accessibility label~~ **已完成**：预览浮窗带「DSH X 预览：<应用名>」

## 6. 本轮追加（收尾）

1. **命名统一**：`[package]`/`[[bin]]` → `dshx`，产品名与日志前缀 → `DSH X`，日志文件
   → `~/Library/Logs/DSH X/DSH X.log`，数据目录 → `Application Support/DSH X`（带一次性
   迁移）；bundle id `dev.dshx.shell` **保持不变**（改了会静默重置 TCC 授权与 WebView 数据）。
2. **端口认领**：删掉「命令行含 `dsh-x`/`dsh`」的猜测，改为只认 `dsh.pid`/`dsh.port`
   记录的 pid；只有该 pid 活着且正在监听目标端口才回收，否则不杀并顺延。
   `scripts/port-selftest.sh` 覆盖四条判定。
3. **CUA helper**：不 pin；启动清理旧 `Computer Use/current` + `cua-helper.yml`；
   `helper::status()` 提供路径/可执行/授权代理三项，诊断与菜单共用。
4. **P2**：预览浮窗 `accessibilityLabel` 跟随目标应用更新；「复制远程访问链接」失败时
   置灰 + 标题「（当前不可用）」+ `NSBeep`，3 秒恢复。
