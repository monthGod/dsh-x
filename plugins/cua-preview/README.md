# cua-preview（页内插件）

DSH X 壳的内置页内插件之一，和 `dshx-workspace-drop`、`dshx-notify` 同一个机制：
壳启动 dsh 时用 `--patch <数据目录>/boot.patch.yml` 把插件插进 `web` profile
（`src/host/bridge.rs`），插件跑**在页面里**（WKWebView），不新增进程、不加 WebView。

## 它解决什么

CUA（`DSH Computer Use.app`）在别的窗口里点、输、拖时，用户看不到它在做什么。
浮窗（`src/preview/mod.rs`，AppKit 原生）负责显示，这个插件负责**喂数据**。

老做法是壳去 tail `~/.dsh/sessions/**/session.v4.jsonl.zstd`（分帧 zstd），
问题一堆：得自己找「最新活跃会话」、维护 offset/carry、格式一变就哑、还要背一个 `ruzstd`。
而页面本来就从宿主收着完整事件流（`SessionWireEvent = {type, seq, time, data}`，
与日志行同形），所以改成：**页面挑出 cua 那几条，原样送进壳**。

## 数据流

```
dsh Host ──事件流(ws)──> 页面
                          │  client.js：sessionStatus 里 running 的会话
                          │             remote.session.observeEvent({address})
                          ▼
                  过滤 tool/ptc-dispatch(name=cua) 与 tool/call(name=cua_*)
                          │  同一次动作的 dispatch-start / result 不重发（一次动作一行）
                          │  大文本截到 8KB（图片块不动）
                          ▼
        window.ipc.postMessage('dshx:cua:<event json>')
                          │
                     WKWebView message handler（src/app/shell.rs）
                          ▼
             cua::feed::parse_event → UserEvent::CuaPreview → 浮窗
```

壳侧解析器（`src/cua/feed.rs`）与日志时代**同一套**摘要/取图逻辑：
`click (600, 400)`、`按键 ⌘⇧A`、`拖拽 … → …`、截图 attachment → `~/.dsh/attachments/…`。
另外它仍然从事件里学 `appHandle → 应用名/bundle/pid`（只读查询的返回里才有 pid，
所以那几条「安静」事件也要转，显示与否由壳决定）。

## 协议（一行一条，`window.ipc.postMessage`）

| 前缀 | 内容 |
|---|---|
| `dshx:cua:` | 一条会话事件 JSON，形如 `{"type":"tool/ptc-dispatch","seq":…,"time":…,"data":{…}}` |
| `dshx:log:` | 排障文字，进壳日志（`[cua-preview] …` 前缀） |

页面还暴露 `globalThis.__dshxCuaPreview.sessions()`（当前订阅中的 sessionId），排障用。

## 订阅生命周期

- 依据 `uiSession.sessionStatus`（与侧栏未读红点同一份状态）：`running === true` 的会话订阅。
- 会话跑完 → 留 2 秒尾巴再收（最后几个事件可能晚到）。
- 流自己断了（宿主重开、页面唤醒）→ 0.5s 起指数退避重连；连续 5 次失败就放弃并报日志，
  不在后台空转。
- 页面休眠（`DSH_X_HIBERNATE_SECS`）期间收不到推送——这是既有语义：休眠只在没有会话在跑时发生。

## 为什么不在宿主进程里做

试过两条路，都更差：

1. **壳直连 dsh 的 `/api` + ws `/api/remote.mux`**：要 `dsh web` 启动时打印的 launch token
   （进程内随机），还要重实现 typert 的流协议，成本远高于一个页内插件。
2. **问 helper**：helper 的活动队列是 per-owner 的（`RecentActivity.take(owner:)` 按连接隔离），
   第二个客户端看不到 dsh 客户端刚做的事。

## 自测

```bash
node --test plugins/cua-preview/selftest.mjs
```

用假的 `window`/`ctx` 驱动真 `client.js`，锁四件事：订阅时机（running→订阅，跑完 2s 收）、
过滤（非 cua 不发、`cua_run_code` 不发、只读查询照发供壳学 pid）、截断（文本 8KB、图片块原样）、
断流退避重连。

## 装进 App 包

`scripts/make-app.sh` 会把 `package.json`/`index.js`/`client.js` 拷到
`Contents/Resources/embed/cua-preview/`；`src/host/bridge.rs` 的 `PLUGIN_DIRS` 里
顺序插入（缺目录就跳过）。加/删插件时这两处要一起改。
