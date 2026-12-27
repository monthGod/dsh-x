# dshx-auth-gate

账号密码门，挡在 DSH web 监听器前面。给人的效果：

- 手机/平板打开公网地址，输一次账号密码，**30 天不用再输**；
- 官方那层 launch token cookie 由门**静默补票**，用户永远看不到 token 交换；
- 官方 cookie 到期、换设备、服务重启，都只是后台多跳一次，不打扰用户。

## 为什么不是「自己签发官方 cookie」

官方 `@deepseek-ai/dsh-host-authentication-token` 的 cookie 名、签名载荷版本、PID 生命周期内的 launch token 都是私有实现，手工铸造会在任何一次升级后碎掉。

本插件只做两件事：自己判断「这个人能不能用」，然后把**官方自己广播出来的 launch URL** 拿来当补票入口。官方插件负责签发它自己的 cookie，我们从不伪造。

## 两层 cookie

| 层 | 名字 | 寿命 | 谁签发 | 失效后果 |
|---|---|---|---|---|
| 门 | `dshx_gate` | 30 天滑动 | 本插件（HMAC 签名 + 服务端会话表） | 重新输账号密码 |
| 官方 | `dsh__session__<hash>` | 30 天（`cookieMaxAgeDays`） | 官方插件 | 无感：门 303 到 launch URL 静默续签 |

门是权威：**只有官方 cookie 而没有门 cookie 的请求会被踢回登录页**（已实测）。

## 安装

插件必须作为包出现在 profile 的 `node_modules` 里，不能靠 patch 指向目录（ESM 拒绝 `file://` 目录导入）。

从 npm 装（发布后）：

```sh
dsh plugin --profile web add dshx-auth-gate
```

从本仓库装（开发时，直接复制包体）：

```sh
cd plugins/dshx-auth-gate
./scripts/install-into-profile.sh --profile web --dsh-home ~/.dsh
```

脚本落成这样的布局（`/Applications/DSH X.app` 内置安装用的是同一套）：

```text
<profile>/dshx-embed/dshx-auth-gate/         真身（包体副本）
<profile>/node_modules/dshx-auth-gate -> ../dshx-embed/dshx-auth-gate
<profile>/package.json  dependencies: {"dshx-auth-gate": "link:./dshx-embed/dshx-auth-gate"}
                        dsh.profile.bundles: [..., "dshx-auth-gate"]
```

三步各有各的用处，缺一条就出问题：

- **`node_modules` 里要有这个包**：靠 patch 指向目录会被 ESM 拒绝（`file://` 目录导入）。
- **`dependencies` 里要有这个键**：插件管理界面的「已安装」标记就是按
  `Object.keys(dependencies)` 算的（`dsh-plugin-manager` 的 `readBundles`），
  不写的话这一行会从「插件」界面里消失。
- **值必须指向 `node_modules` 之外**：早期版本写的是
  `link:./node_modules/dshx-auth-gate`（指向自己的 link），pnpm（也就是
  `dsh plugin add/remove` 背后跑的东西）会在 `linkDirectDepsOfProject` 阶段把
  实体目录移进 `node_modules/.ignored` 并删掉，之后 dsh 启动就报
  `cannot resolve profile bundle "dshx-auth-gate"`。指向 `dshx-embed/` 的写法
  pnpm 认，`install` / `install --frozen-lockfile` / `add` / `remove` 都不动它（实测）。

链接被外部删掉时 `pnpm install` 不会重建（它认为「已经 up to date」），所以 App
每次启动都会自己补一遍。脚本另外会清掉两处历史遗留的毒记录
（`dependencies` 里的自指 link、`node_modules/.modules.yaml` 里指向本目录的
`hoistedLocations`）。

### 没有账号时门是「关」的

随 App 分发时，插件被装进 profile 就自动加载——如果此时它挡住所有请求，
用户会被锁在自己的窗口外面。所以：**没有任何账号时插件完全不介入**（纯直通），
只打一条警告。在 **设置 → 远程设置** 里建第一个账号（或跑一次 `useradd`）才真正启用，
**立刻生效，不用重启**。

### 建账号

设置页里点「保存账号」即可。命令行同样可用（脚本化、或设置页进不去时）：

```sh
node ~/.dsh/profiles/web/node_modules/dshx-auth-gate/bin/dshx-gate.js useradd alice
```

密码走隐藏输入，scrypt(N=32768,r=8,p=1) 存在 `~/.dsh/auth-gate/users.json`（0600）。
设置页与 CLI 的下限一致，都是 **6 位**（方便局域网自用的弱口令）。但**公网可达时建议
至少 12 位**：单靠失败锁定挡不住慢速撞库。

### 启动监听器

门不复制官方参数，它要求你已经把「浏览器实际访问的地址」告诉 DSH：

```sh
# Mac（frp 隧道到 d.xfeng.cc，本机监听 127.0.0.1:3280）
dsh --profile web --port 3280 \
    --public-url https://d.xfeng.cc --trusted-host d.xfeng.cc

# VPS（nginx 反代到 127.0.0.1:3080）
dsh --profile web --port 3080 \
    --public-url https://dsh.xfeng.cc --trusted-host dsh.xfeng.cc
```

`--public-url` 决定 launch URL 里的主机名，`--trusted-host` 决定官方 `/api` 信任围栏放行的 authority。**两者都要有**，否则补票会跳到 127.0.0.1。

## 发布到 npm

已发布：`dshx-auth-gate@0.1.1`（npmjs 为源，npmmirror 镜像同步）。

```sh
# 改完代码后：先动版本号，同一版本号不能重复发布
npm version patch          # 或 minor / major
npm publish --access public --registry=https://registry.npmjs.org
```

碰到过的两件事，别当故障：

- **E403 2FA**：账号是 auth-and-writes 时，发布要动态码；`npm publish --otp=<6 位>`，或把 token 换成勾了 Bypass 2FA 的 Granular Token。
- **E409 "Cannot publish over previously staged version"**：上一次发布已被接受、还在服务端异步处理（`+ pkg@x.y.z` 已打印）。等 2–5 分钟即可，别改版本号重发。首次发布会先出现一个 `0.0.0-stage` 占位版本占住包名。

镜像同步：发布后 npmmirror 会自动抓，想立刻生效就
`curl -X PUT https://registry.npmmirror.com/-/package/dshx-auth-gate/syncs`。

## 配置

两层，**运行时层优先**：

1. `~/.dsh/auth-gate/settings.json` —— DSH 设置页 **设置 → 远程设置** 写入，立刻生效，不用重启；
2. profile 的 `cordis.patch.yml` —— 安装期默认值，晚于 bundle 自带配置。

设置页能改的都在第 1 层；只有 `dataDir` 例外，它决定这份文件本身放在哪，必须在安装期定。

在 profile 的 `cordis.patch.yml` 里覆盖（晚于 bundle 自带配置，优先级更高）：

```yaml
- id: dshx-auth-gate
  name: dshx-auth-gate
  config:
    sessionDays: 30          # 门 cookie 寿命，也是滑动窗口
    renewBeforeDays: 5       # 剩余天数低于此值时续期
    cookieSecure: auto       # auto = 本次请求是 https 就加 Secure
    trustProxy: true         # 用 X-Forwarded-For 做限速与审计，不用于鉴权
    publicUrl: https://d.xfeng.cc   # 留空 = 用宿主公布的地址（见下）
    launchUrl: ''            # 一般留空，自动从 entry-url 事件取
    pageTitle: DeepSeek Harness
    allowPaths: ['/favicon.ico']
    maxFailures: 5           # 单 IP 或 IP+账号 连续失败次数
    windowMinutes: 5
    lockMinutes: 15
    dataDir: ''              # 默认 ~/.dsh/auth-gate
    mobileAdaptation: true   # 手机/平板 UA 注入移动端样式
    mobileFontScale: 100     # 移动端字号百分比（80–160）
```

### 设置页「远程设置」

打开 DSH 设置，左栏最下面一排里找 **远程设置**（排在官方「远程连接」之后）。两个页签：

- **接入**：账号（新增/改口令/删除，第一个账号一建好登录门就即刻生效）、登录页外观、会话与防护策略、地址与放行路径；
- **在线会话**：每台已登录设备的 IP、设备指纹、最后活动、到期时间，可单条或全部踢下线（「本机」标的是当前这台的会话）。

页面本身走在 `/__gate/admin`，注册时 `auth: 'required'`：官方 token 层先放行，再挑人，
所以**只有已经能打开 app 的浏览器**才碰得到。写入还额外校验同源 `Origin`/`Referer`。

「公网地址」留空不回填，是刻意的：留空就表示「用宿主自己公布的地址」，页面会把它显示成
占位符（`--public-url` 的值，没有则监听器 origin）。取地址的顺序与宿主一致——
`ctx.get('webApp').getAdvertisedUrl()` → `ctx.webServer.getOrigin()`，两者都可能不可用
（监听器还没绑端口时 `getOrigin()` 会抛），所以一路 try/catch，读不到就当作空。

一个设计后果值得记住：**没有账号时插件完全不介入**（见下「没有账号时门是『关』的」），
但 admin 路由仍然注册——否则页面永远没办法创建第一个账号。所以「装好了但还没建账号」
的本机，任何人都能打开设置页去建那个账号；这正是它取代 `useradd` 的地方，也让
「先建账号再暴露到公网」成为唯一安全顺序。

### 移动端适配

门的中间件同时负责把手机上的页面变成移动端排版：UA 命中
`Android|iPhone|iPad|iPod|Mobile|Tablet|Windows Phone|Silk|Kindle` 时，在响应
出口把 `<style id="dshweb-mobile">`、`data-remote="mobile"`、`viewport-fit=cover`、
`theme-color`/状态栏同步与 iOS 顶部模糊哑元素注入文档。桌面 UA 的响应**字节不变**。

- 样式与注入逻辑来自 dshweb（v0.1.3 `lib/gateway/server.js`，MIT，© 2026 zwkit），
  原样搬到 `lib/vendor/mobile.js`：这套 CSS 是对着 DSH web 的真实 DOM（CSS module
  哈希、安全区、iOS 26/27 standalone PWA 顶部 blur）逐轮真机调出来的，重写等于丢掉
  那些结论。只去掉了它 POST `/api/dshweb/top-probe` 的诊断探针。
- 宿主发的 HTML 是 `Content-Encoding: gzip`/`br`，所以改写走「解压 → 注入 → 按原编码
  压回」。宿主先 `flushHeaders()` 再流式写 body，头块一旦提交就改不动了，所以
  `etag`/`last-modified`/`content-length` 的清理和 `Vary: User-Agent` 都是**能改才改**
  （direct 连接看到的是 `Transfer-Encoding: chunked`，长度本来就没写死）。任何意外
  （未知编码、超过 8 MB、没有 `<html>`、长度已写死）都**原样透传**，绝不把页面写坏。

## 命令行

```sh
G="node ~/.dsh/profiles/web/node_modules/dshx-auth-gate/bin/dshx-gate.js"
$G useradd alice         # 建账号
$G passwd alice          # 改密码（同时吊销其全部会话）
$G userdel alice         # 删账号
$G users                 # 列账号
$G sessions              # 列有效会话（含 IP、设备指纹、最后活动）
$G revoke --user alice   # 踢掉某个账号所有设备
$G revoke --all          # 全部踢掉
$G status                # 状态目录/账号数/会话数/签名密钥
```

加上 `--data-dir <path>` 可操作非默认状态目录。

## HTTP 接口

| 路径 | 方法 | 说明 |
|---|---|---|
| `/__gate/login` | GET | 登录页（自带 CSRF 双提交 cookie） |
| `/__gate/login` | POST | 校验并签发门 cookie，随后 303 到 launch URL |
| `/__gate/logout` | POST | 吊销当前会话 |
| `/__gate/sessions` | GET | 当前账号的会话列表（JSON） |
| `/__gate/sessions` | POST | `id=<会话>` 吊销指定会话 |
| `/__gate/health` | GET | `{ok, users, sessions, launch}`，`launch` 为 false 说明没抓到补票入口 |
| `/__gate/admin/state` | GET | 设置页的一次性全量状态：设置、账号、会话、运行时事实（`auth: required`） |
| `/__gate/admin/settings` | POST | 校验并落盘一份设置补丁，立刻生效（同上） |
| `/__gate/admin/user` | POST | 建账号 / 改口令；`remove: true` 删除（同上） |
| `/__gate/admin/session` | POST | `id=<会话>` 踢一条，`all: true` 全踢（同上） |

`/__gate/**` 是门自己渲染的页面，只在门启用时存在；`/__gate/admin/**` 走宿主的
`webServer.register(..., auth: 'required')`，从门关着的时候就能用——否则改不了配置、
也建不了第一个账号。

## 验证（本机实测通过）

```sh
B=https://d.xfeng.cc
curl -s -o /dev/null -w '%{http_code}\n' $B/                      # 303 → /__gate/login
curl -s -c j.txt $B/__gate/login -o l.html                        # 200
CSRF=$(grep -o 'name="csrf" value="[^"]*"' l.html | sed 's/.*value="//;s/"//')
curl -s -b j.txt -c j.txt -D - -o /dev/null -X POST $B/__gate/login \
  --data-urlencode "csrf=$CSRF" --data-urlencode 'username=alice' --data-urlencode 'password=…'
  # 303 + location: <launch url> + set-cookie: dshx_gate=…
curl -s -b j.txt -o /dev/null -w '%{http_code}\n' $B/              # 200（浏览器同款路径）
```

再删掉 jar 里的官方 cookie 重试 `/`：应得 303 到 launch URL 而不是登录页——那就是静默补票。

本地不装 DSH 也能跑逻辑自测：

```sh
node test/smoke.mjs   # 39/39
```

## 实现要点（踩过的坑）

1. **事件必须在 webServer 作用域里监听**，且 `entry-url` 的数组要在**之后**读。
   官方认证插件在同一次 emit 里往 `entries` 追加自己的 token 项，监听顺序不由我们决定；emit 时立刻读常常读到空数组。正确做法是保留数组引用，请求到来时再解析（`currentLaunchUrl`）。

2. **补票后必须让 response 失灵**。
   拦截官方 `writeHead(401)` 改成 303 后，下游仍会把准备好的 401 body 写出去，触发 `ERR_STREAM_WRITE_AFTER_END`——实测直接杀掉整个 DSH 进程。所以发完 303 要立刻用真实方法 `end()`，然后把 `write/end/writeHead/setHeader/removeHeader` 换成空操作。

3. **不读、不伪造官方 cookie**。
   官方 cookie 名是 `<prefix>+base64url(sha256(authority))`，为此写死格式等于自绑版本。我们只信「361 重定向到官方 launch URL」这一条公开契约。

4. **凭据只从 cookie 来；`Secure` 只看这次连接**。
   `X-Forwarded-For` 只用于限速和审计，永不参与鉴权。
   `secure` 属性**跟着当前请求的协议走**：`x-forwarded-proto`（`trustProxy` 时）→
   `req.socket.encrypted` → 监听器协议，都没有请求上下文时才回落到生效地址。
   早先版本按「生效地址是 https」判断，于是 `publicUrl: https://…` 会让 csrf cookie
   也带上 `Secure`；浏览器从 `http://<局域网IP>:3280` 打开登录页时**直接丢弃**这条
   cookie，表单提交回来读不到 → 一律退化成「请求无效，请重试」（`e=request`，
   `audit.log` 里是 `reason:"csrf"`）。同一条门同时被公网 https 和局域网 http 访问，
   这个判断就不能基于「我们对外宣称的地址」。

5. **跳转要用请求自己的 origin**。
   launch URL 是给手机/公网用的（`--public-url`），桌面 App 却是个停在
   `127.0.0.1:<port>` 的 WKWebView。登录成功后直接 303 到公网地址，壳会把它
   当外链抛给系统浏览器，窗口原地不动——用户看到的就是「点了登录没反应」。
   `originLaunchUrl` 把 launch URL 的 authority 换成本次请求的 authority（path
   与 token 不变，token 只跟监听器有关）。authority 已相同则**原样返回**：frp
   转发是纯 HTTP、不带 `x-forwarded-proto`，自己推断协议会把 HTTPS 降级成 HTTP。

6. **状态目录损坏不能锁死自己**。
   `store.js` 遇到坏 JSON 会改名 `.corrupt-<ts>` 后重建；签名密钥读不到时插件**主动不装门**并报错，而不是把所有请求挡在外面。

7. **CSRF cookie 与 `Secure` 的耦合会让 http 入口登不进去**。见第 4 条。排查口诀：
   登录页能出、点了提交只回到「请求无效」→ 先看 `audit.log` 里是不是 `reason:"csrf"`。

8. **别用 `window.confirm` / `alert` / `prompt`**。
   桌面壳（wry 0.58 的 `WryWebViewUIDelegate`）只实现了文件选择、媒体权限、新建窗口
   三个回调，没有 `runJavaScriptConfirmPanelWithMessage:...`。未实现的回调等于「取消」，
   所以 `window.confirm()` 恒返回 `false` —— 按钮点下去既不弹窗也不执行，看起来像坏了。
   设置页的二次确认因此是页面内的一个条（`.dxg-confirm` +「取消 / 确认」）。

## 安全边界（诚实说明）

- 门只保护「能不能进这个 web 界面」。进了之后，DSH 自身的能力（文件、终端、CUA）仍然全开——这是 DS H 的设计，不是门的缺陷。
- 明文 HTTP 上，官方 cookie 不会带 `Secure`（由监听器协议决定）。把 3280/3080 绑在回环、前面挂 TLS 反代，是唯一正确姿势。
- `scrypt` 参数固定，单次校验约 60–100 ms，本身就是限速的一部分；连续失败还会触发 IP/账号级锁。
- 账号表为空 = 门自动关闭（见上）。这是为了不在装好但没配置的阶段锁死自己，代价是「装了但没建账号」并不等于被保护。
- 会话表存在本机文件里，没有集中撤销；多实例就是多份独立账号体系（Mac 和 VPS 各自 `useradd`）。

## 目录

```
lib/index.js       门：请求分流、登录、补票、升级鉴权
lib/settings.js    两层设置的默认值、归一、白名单校验与原子落盘
lib/admin.js       /__gate/admin JSON API（设置页的宿主侧）
lib/client.js      设置页「远程设置」分区（浏览器侧，只 require("react")）
lib/store.js       users/sessions/secret/audit 的原子文件存储
lib/crypto.js      scrypt、HMAC seal/unseal、设备指纹
lib/cookies.js     Cookie 解析与序列化
lib/login-page.js  登录页（中/英）
lib/remote.js      手机端文档注入（样式来自 dshweb，见 NOTICE）
bin/dshx-gate.js   运维 CLI
test/smoke.mjs     无宿主端到端测试
scripts/install-into-profile.sh
```
