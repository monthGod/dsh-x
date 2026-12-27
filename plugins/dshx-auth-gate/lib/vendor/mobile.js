/**
 * Vendored mobile-web CSS / injection helpers.
 *
 * Extracted verbatim from dshweb v0.1.3, `lib/gateway/server.js`
 * (source line ranges: 1972-2319, 2320-2341, 2478-2581 and 2586-2608),
 * MIT licensed — https://github.com/zwkit/dshweb — Copyright (c) 2026 zwkit.
 *
 * Why it was copied instead of re-derived: dshweb's mobile CSS is tuned against
 * the live DSH web DOM (CSS-module class hashes, safe-area handling, iOS
 * status-bar behaviour and the iOS 26/27 standalone-PWA top-edge progressive
 * blur). The long Chinese comments below record fixes that took many
 * device-tested rounds; re-deriving the styles from the current DOM would
 * silently lose those fixes, so the reasoning is kept verbatim.
 *
 * Deliberate differences from the original file:
 *  - `buildMobileProbe` (which POSTs to dshweb's own probe endpoint) is
 *    dropped, together with its call site in `injectMobileHead`; this plugin
 *    has no such endpoint.
 *  - `export function` declarations became plain `function` plus one export
 *    block at the end of this file.
 *  - The injected style id is the named constant `DSHWEB_STYLE_ID`.
 */

/** id of the injected <style> element (unchanged from the original markup). */
const DSHWEB_STYLE_ID = "dshweb-mobile";

/** The html attribute pair dshweb's gateway stamps for mobile sessions. */
const MOBILE_ATTR = 'data-remote="mobile"';

/**
 * 移动端定制 CSS。
 *
 * 为什么内联在 server.ts：/api/dshweb/reload 只击穿 server.js 的 ESM 缓存，
 * import 进来的 styles 模块仍是旧实例，改样式不重启不生效。
 *
 * 只覆盖三处真实痛点（对应需求 2/3/4）+ 一处 PWA 顶部/底部 Bug 修复，
 * 不改官方布局骨架：
 * 1. 输入卡圆角 28px → 14px（--dsw-radius-panel 是面板级圆角，手机屏太圆）；
 * 2. 输入区底部留白收紧为 max(8px, env(safe-area-inset-bottom))，
 *    去掉层层叠加的「固定 px + 安全区 × 系数」造成的底部大片空白；
 * 3. 控制行禁止换行 —— 官方 observeControlRow 一旦测到溢出会走 data-model-compact
 *    （隐藏模型名、只留图标）；flex-wrap:wrap 抢先换行反而把左侧按钮顶到上一行，
 *    把输入卡撑高；
 * 4. PWA standalone 顶部：根因是 injectMobileHead 曾注入
 *    apple-mobile-web-app-status-bar-style=black-translucent，iOS 会把状态栏
 *    毛玻璃画在网页内容「之上」，加 padding / 关 Safari 着色都挡不住（结论来自
 *    dsh-mobile-console 项目）。现改为 default，系统自己占住不透明状态栏、
 *    网页从它下方开始；#root 仅保留 env(...) 兜底，兼容旧图标缓存。
 * 5. iOS 26/27 standalone PWA 的「系统级」顶部 progressive blur（第 9 轮真因）：
 *    这条毛玻璃不是网页元素，而是 WebKit 在视口顶部叠加的 top-edge effect。
 *    用一个 background-clip:text 的隐形 position:fixed 哑元素骗过 WebKit 的
 *    「顶部是否有固定头部」判定，见下方 .dshweb-ios-blur-fix 长注释。
 * 6. 顶部净空微调（用户 m02443「将顶部上移 20px」）：--dshweb-top-shift
 *    从 #root 的 padding-top 里减掉，把整个顶栏往上挪。用 max(0px, calc(...))
 *    兜底，净空不足 20px 时最多减到 0，绝不会出现负 padding 把顶栏推进
 *    状态栏区域（那会重新导致「顶栏被盖 / 侧边栏开关不可触控」）。
 * 7. 顶部三个控件高度对齐（用户 m02509）：侧边栏顶部图标 / 侧边栏折叠按钮 /
 *    会话窗折叠按钮，三者中心落到同一水平线。见下方 long comment 的实测几何。
 */
function buildMobileCss(fontScale) {
    const raw = Number(fontScale);
    const scale = Number.isFinite(raw) && raw > 0 ? Math.min(Math.max(raw / 100, 0.8), 1.6) : 1;
    return `
:root { --dshweb-font-scale: ${scale}; --dshweb-top-shift: 20px; }

/* ── 需求 4：全屏同色，去掉可见接缝 ───────────────────────────── */
/* 回退链必须跟着「首屏主题」走，不能写死白色。
   核心 boot-theme 会先把一条 body{background-color:#151517;--dsh-boot-bg:#151517}
   （深色）或 #fff（浅色）写进 <head>，而 --dsw-alias-bg-base 要等主题 CSS / React
   挂载后才定义。所以「首屏阶段」--dsw-alias-bg-base 是空的：
   这里若把回退写死 #fff（或在 html 上也写 #fff），深色 PWA 冷启动时整页与
   html 画布都会被强行刷白，而 #root 顶部的 padding-top 安全区正好把底色
   透出来 —— 屏幕上就是顶部一条白色「毛玻璃」盖（用户实测截图 IMG_2032.png：
   深色启动页上方白条 + 模糊过渡带，加载完成后自变量就绪才消失）。
   · html 一律透明：画布交给 body 的 background 传播（css 规范：html 无背景时
     body 背景上提为画布），这样「用户手动设了深色 / 系统是深色」两种情形都
     自动跟随，不用去猜 prefers-color-scheme 与 body 内联主题哪一个为准。
   · body 回退链：--dsw-alias-bg-base → --dsh-boot-bg（首屏主题给的底色）→ #fff。 */
html { background-color: transparent !important; }
body { background-color: var(--dsw-alias-bg-base, var(--dsh-boot-bg, #fff)) !important; }
[data-remote="mobile"], [data-remote="mobile"] body { overflow-x: hidden; }
[data-remote="mobile"] body {
  background-color: var(--dsw-alias-bg-base, var(--dsh-boot-bg, #fff)) !important;
  font-size: calc(14px * var(--dshweb-font-scale, 1));
  -webkit-tap-highlight-color: transparent;
}

/* ── 第 9 轮真因：iOS 26/27 standalone PWA 的系统级顶部 progressive blur ────
    前 8 轮全被打回，是因为这条毛玻璃根本不是网页元素：真机探针 14 次上报
    证明页面内 0 backdrop-filter / 0 半透明覆盖 / env(safe-area-inset-top) 恒 0px，
    改 padding、改 theme-color、改 status-bar-style、清滤镜、锁不透明底色全都无效。
    权威来源（用户 m02227 给出的 DeepSeek 分享答案指向）：
      · Qiita「iOS 27 PWAで画面上端に表示されるブラーを消す方法」
        https://qiita.com/na-trium-144/items/0add98a80ca2391e3f17 （2026-09-20）
      · Glide 社区 https://community.glideapps.com/t/ios-27-ipados-27-blur-obscuring-top-navigation-in-glide-classic-apps/87792
    WebKit 会检查「视口顶部是否存在一定高度的 position:fixed 元素」；判定为
    「内容潜入状态栏背后的滚动区域」时就强制叠加 top-edge progressive blur。
    判定基于 CSS 样式声明、不基于实际渲染像素 —— 这正是探针抓不到它、而
    「侧边栏（body 直属 portal，在 #root 之外）干净 / 对话页被盖」的原因。
    解法：放一个 height:11px（WebKit 阈值 >10px）的 position:fixed 哑元素，
    用 background-clip:text 把背景裁到「空文本」上 —— 浏览器 0 像素绘制
    （视觉全透明、pointer-events:none 不挡点击），但 CSS 上仍是「有背景色 +
    有尺寸 + fixed」的合法元素，骗过 WebKit 判定，blur 随之消失。
    · 绝不能用 opacity:0 / visibility:hidden / display:none，会被判定排除、
      blur 复活（Qiita 明确警告）；只有 background-clip:text 有效。
    · background-color 走同一条主题回退链：该色会被 iOS 拿去涂状态栏区域，
      顺带解决 m02223「状态栏灰 vs 页面白不一致」。
    · 不套 @media (display-mode: standalone)：元素本就不可见，恒存在可保证
      「刚进入时」首帧判定一定命中（用户实测点按钮后 blur 才消失），避免
      冷启动时媒体查询尚未匹配的竞态。仅 [data-remote="mobile"] 命中，桌面零影响。
    · 哑元素由 injectMobileHead 直接写进 <body> 开头（HTML 源码级，不是 JS
      后插），保证 WebKit 首次布局/绘制前就存在。 */
[data-remote="mobile"] .dshweb-ios-blur-fix {
  position: fixed !important;
  top: 0 !important;
  left: 0 !important;
  right: 0 !important;
  width: 100% !important;
  height: 11px !important;
  z-index: 2147483647 !important;
  pointer-events: none !important;
  background-color: var(--dsw-alias-bg-base, var(--dsh-boot-bg, #fff)) !important;
  -webkit-background-clip: text !important;
  background-clip: text !important;
}

/* ── Bug 修复：PWA standalone 顶部不再被系统状态栏毛玻璃遮盖 ──────
   真正的根因不是 padding 不够，而是 injectMobileHead 之前注入的
   apple-mobile-web-app-status-bar-style=black-translucent：iOS 会把状态栏
   的毛玻璃画在网页内容「之上」，加多少 padding、关 Safari「允许延伸网站
   颜色」都挡不住；而且部分外壳把 env(safe-area-inset-top) 报成 0。
   （结论来自 dsh-mobile-console 项目 web/index.html 注释 + README 档 7。）
   现改为 default：系统自己占住那条不透明状态栏，网页从它下方开始，
   inset-top 恒为 0，顶栏 / 侧边栏开关自然完整可见、可触控。
   这里仍给 #root 留 env(safe-area-inset-top) 兜底，兼容「主屏图标还缓存
   旧 black-translucent」与 Android edge-to-edge 外壳：它们 inset-top>0 时
   把整条布局下移，=0 时零影响。
   · box-sizing:border-box 必须同时设置：核心 #root 默认 content-box，
     直接加 padding 会叠加到 height:100% 上把底部输入卡挤出可视区。
   · 仅 [data-remote="mobile"] 命中，桌面直连不经网关永不应用。 */
[data-remote="mobile"] #root {
  /* 顶部上移 20px（用户 m02443）：从顶部安全区净空里减掉 --dshweb-top-shift。
     max(0px, …) 兜底：净空不足 20px 时最多减到 0，绝不出现负 padding 把顶栏
     推进状态栏区域（会重新导致「顶栏被盖 / 侧边栏开关不可触控」）。
     box-sizing:border-box + height:100% 下，padding 减少 20px = 内容盒变高 20px，
     顶栏上移 20px、消息区多 20px，吸底 composer 位置不变。 */
  padding-top: max(0px, calc(env(safe-area-inset-top, 0px) - var(--dshweb-top-shift, 0px))) !important;
  box-sizing: border-box !important;
  /* padding 让出来的那条带子是透明的，会直接透出 html/body 底色。
     首屏阶段若那里是白色，就会出现「顶部一条白色毛玻璃盖」（IMG_2032.png）。
     这里给 #root 自己也上同一条回退链，双保险：即使 body 的规则被别处覆盖，
     这条带子也跟着首屏主题走。 */
  background-color: var(--dsw-alias-bg-base, var(--dsh-boot-bg, #fff)) !important;
}
/* ── 残留遮盖（第三轮修复）：iOS 独立模式下再补一点不依赖精确值的净空 ──
   现象：meta 改成 default 后从「完全被盖」变成「还有一部分被盖」，说明系统
   报的 env(safe-area-inset-top) 比真实玻璃条矮（常见差 8~12px），#root 按它
   下移后顶栏顶部仍有一条压在玻璃下，导致侧边栏开关那一行摸不到。
   做法：只在「iOS 内核 + 独立模式」里，在系统报的值之上再加一点净空。
   · @supports (-webkit-touch-callout: none) 只有 iOS WebKit 为真，Android /
     Windows 全部不命中，不会凭空多出空白；
   · @media (display-mode: standalone/minimal-ui/fullscreen) 保证 Safari 内
     普通浏览（有地址栏，系统已让位）不受影响；
   · --dshweb-ios-top-extra 是唯一可调数字：还露一点就加到 14/16px，出现
     多余空白就减到 0。
   calc 里 env 仍带 0 回退，旧外壳/无安全区时就是这一个值。 */
@media (display-mode: standalone), (display-mode: minimal-ui), (display-mode: fullscreen) {
  @supports (-webkit-touch-callout: none) {
    [data-remote="mobile"] #root {
      /* 与基础规则一致：顶部上移也必须在 iOS 独立模式生效，否则会被这条
         更高优先级的规则覆盖回原值。max(0px, …) 保证净空不会被减成负数。 */
      padding-top: max(0px, calc(env(safe-area-inset-top, 0px) + var(--dshweb-ios-top-extra, 10px) - var(--dshweb-top-shift, 0px))) !important;
    }
  }
}
/* 标题栏下边框 + 标题横向淡出遮罩：在深色背景上会形成一条"渐变遮盖层" */
[data-remote="mobile"] .an3WzG_header {
  border-bottom: none !important;
  /* 参考项目 dsh-mobile-console 的最终定案（web/style.css 档 3/最后一档）：
     顶栏必须「不透明 + 完全无 blur」——"a blur here smears the messages
     scrolling underneath and is exactly what looked covered"。这里显式把
     对话视图与顶栏的底色/滤镜锁死：即便某个皮肤在运行期给 #root / shell
     挂了 backdrop-filter 或 filter（侧边栏 CSS 注释明确警告过这种 glass skin
     会把 backdrop-filter/filter/transform 放到 shell wrapper 或 body 上），
     对话页也不会再被那层玻璃糊住。侧边栏是 body 直属 portal、在 #root 之外，
     本来就不受这些层影响 —— 这正是「侧边栏干净 / 对话被盖」的不对称来源。
     只清 filter/backdrop-filter 与固定不透明底色，不动 transform / 布局 px，
     所以不会引入新的空白或破坏吸底 sticky 不变量（低风险、可随时回退）。 */
  background-color: var(--dsw-alias-bg-base, var(--dsh-boot-bg, #fff)) !important;
  backdrop-filter: none !important;
  -webkit-backdrop-filter: none !important;
  filter: none !important;
}
[data-remote="mobile"] .an3WzG_root {
  background-color: var(--dsw-alias-bg-base, var(--dsh-boot-bg, #fff)) !important;
  backdrop-filter: none !important;
  -webkit-backdrop-filter: none !important;
  filter: none !important;
}
[data-remote="mobile"] .an3WzG_titleCluster {
  mask-image: none !important;
  -webkit-mask-image: none !important;
}
/* 输入区吸底遮罩本身是 36px 渐变，屏幕小时看着像底部压了一层雾。
   回退色同顶部：首屏阶段 --dsw-alias-bg-base 还没定义，回退写死 #fff
   会让深色 PWA 冷启动时底部也闪一条白，故走同一条 --dsh-boot-bg 回退链。 */
[data-remote="mobile"] .an3WzG_composerSeat {
  background: var(--dsw-alias-bg-base, var(--dsh-boot-bg, #fff)) !important;
}

/* ── 需求 2：输入卡圆角改小 ───────────────────────────────────── */
[data-remote="mobile"] .GRgSLq_card {
  border-radius: 14px !important;
}
[data-remote="mobile"] .GRgSLq_card .GRgSLq_input,
[data-remote="mobile"] .GRgSLq_add,
[data-remote="mobile"] .GRgSLq_primary { border-radius: 10px !important; }
[data-remote="mobile"] .GRgSLq_primary { border-radius: 999px !important; }

/* ── 需求 2：输入区与屏幕底边的距离（底部大片空白 Bug 修复）─────
   之前的写法层层叠加：「固定 6px + 全量 inset」（浏览器）与
   standalone 里「固定 4px + inset×0.5」两套互相覆盖，再加上
   viewport-fit=cover 下 black-translucent 把 env(inset-bottom) 撑到
   ≈34px，结果底边堆出一大片空白（用户反馈「底部空白区域还是太大」）。
   照 dsh-mobile-console 档 7 的最终结论收敛成「一条规则」：
   padding-bottom: max(8px, env(safe-area-inset-bottom, 0px))。
   · normal / default 状态栏生效后 inset-bottom≈0 → 8px，输入卡紧贴底边；
   · 旧图标仍缓存 black-translucent 时 inset-bottom≈34px → 34px，
     恰好让出 home indicator，不多不少，不再额外叠加固定像素。
   同时把 dock（Token/上下文信息栏）的额外行高归零，避免再叠一层。 */
[data-remote="mobile"] .GRgSLq_root {
  padding-bottom: max(8px, env(safe-area-inset-bottom, 0px)) !important;
}
/* 用户要求（m03228/m03245）：输入框 + 上方按钮排 + Token 栏三者整体下移。
   官方 sticky 吸底布局的「seat 占位=composer 视觉位置」不变量决定：root 相对平移
   会让贴底时消息流末尾与输入卡错位 10px。正解是给 composerSeat 占位加 margin-top
   —— 占位、composer 视觉、消息流滚动范围三者同步 +10px（CDP 实测 card 699→706），
   贴合语义与官方一致。 */
[data-remote="mobile"] .an3WzG_composerSeat {
  margin-top: 10px !important;
}

/* 用户要求（m03342）：输入卡上方的按钮排（消息操作/工具状态行）距输入卡太远。
   CDP 实测真正带 padding-bottom:16px 的是消息流子元素 .V4vHZW_scroll
   （不是 .V4vHZW_root —— 只写 root 会打空）。归零后消息流末尾按钮到 seat 顶
   只剩 seat margin-top 的 10px，与卡→Token 栏、任务条→卡三段等距。 */
[data-remote="mobile"] .V4vHZW_root,
[data-remote="mobile"] .V4vHZW_scroll {
  padding-bottom: 0px !important;
}
/* 用户要求（m03398）：输入卡到「上方按钮」与到「下方 Token 栏」的间距调成一致。
   CDP 实测（390x844 贴底态）：卡 706–804、Token 栏(dock) 814–836 → 下方 10px
   （dock margin-top:10px）；紧贴卡的上一行是 composer 内任务/状态条按钮
   .DXuOLW_root（660–696），由 .an3WzG_composerStack 的 row-gap:6px 撑开 → 上方 6px。
   6≠10 即「不一致」。把 stack row-gap 统一为 10px，上下都 = 10px；
   seat 占位高度 +4px（180→184）由 ResizeObserver 写回 --dsh-composer-height，
   card/dock 的吸底绝对位置不变（CDP 双会话态验证 10/10）。 */
[data-remote="mobile"] .an3WzG_composerStack {
  row-gap: 10px !important;
}
/* dock = ContextMeter 那一行（Token/上下文信息栏）。margin-top 2px → 7px → 10px：
   用户先要求「下移 5px」「再下移 10px」（m01968/m03137），后明确
   「token 栏与输入卡间距调整为 10px」（m03245）——间距即 card 与 dock
   之间的空隙，定为 10px。margin-top 是它唯一的落点，不挤压输入卡。 */
[data-remote="mobile"] .GRgSLq_dock {
  padding-top: 0 !important;
  padding-bottom: 0 !important;
  min-height: 0 !important;
  margin-top: 10px !important;
}

/* ── 需求 3：控制行不换行，交给官方 compact 逻辑 ───────────────── */
[data-remote="mobile"] .GRgSLq_row {
  flex-wrap: nowrap !important;
  gap: 8px !important;
}
[data-remote="mobile"] .GRgSLq_tools,
[data-remote="mobile"] .GRgSLq_trailing {
  flex: none !important;
  gap: 8px !important;
}
[data-remote="mobile"] .GRgSLq_standardControls {
  min-width: 0 !important;
  overflow: hidden !important;
  gap: 6px !important;
}
/* 模型名过长时只留图标（等价于官方 data-model-compact 的观感） */
@media (max-width: 430px) {
  [data-remote="mobile"] .GRgSLq_row {
    --dsh-composer-model-text-display: none;
    --dsh-composer-model-icon-display: block;
  }
}
[data-remote="mobile"] ._9r0rkG_trigger { max-width: 42vw !important; }

/* ── PWA 桌面图标（standalone）全屏模式 ─────────────────────── */
/* 不再为 standalone 加任何「硬编码状态栏净空」：dsh-mobile-console 的
   README 档 8.0~8.3 反复验证过，写死 44/49/50px 只在一种 iOS 模式下成立
   （主屏图标缓存 black-translucent 时页面从时钟下开始，硬编码不够→被盖；
    default 生效后页面已在时钟下，硬编码又太多→「又太靠下」）。
   真正的解是 meta 改 default（系统保留不透明状态栏），配合上面 #root 的
   env(safe-area-inset-top) 兜底与 .GRgSLq_root 的单条 max(8px, inset-bottom)，
   两种模式下都对，无需媒体查询里再猜数字。 */

/* ── 反馈 #2：侧栏底部账号头像位置微调 ─────────────────────────────
   官方 .wtg9ga_root{padding:6px 8px} 完全没有 safe-area 处理（桌面窗口
   无圆弧无所谓）。用户两轮实测累计微调：先右移5/下移10，再右移5/下移10
   （m02847、m03126）→ 累计右移 10px、下移 20px。
   padding-left 12→22px；底部净空 16px → 6px → 0px：padding-bottom 归 0、
   footArea margin-bottom 改 -4px（合计净空 0，相对上轮再下移 10px，
   头像回到官方默认贴合程度，仅保留安全区叠加）。 */
[data-remote="mobile"] .wtg9ga_root {
  padding-left: 22px !important;
  padding-right: 12px !important;
  padding-bottom: env(safe-area-inset-bottom, 0px) !important;
}
/* 头像行用 -4px 负外边距把净空压到 0（再下移 10px） */
[data-remote="mobile"] .wtg9ga_footArea {
  margin-bottom: -4px !important;
}

/* ── 反馈 #4：顶部三个控件高度对齐（用户 m02509）────────────────────
   真机探针（网关的顶部探针 JSONL 日志，iPhone 402/390 宽，
   140 次上报）实测几何，三者原本不在同一水平线：
   · 会话窗折叠按钮 = frame 的 shell.leading 座位里的 [data-sidebar-opener]
     （HeaderLeadingControls → .hc2fJa_iconButton，28×28）。核心规则
     .mP3x-q_frame[data-sidebar-drawer] .mP3x-q_leadingSeat{top:11px;left:12px}
     → 按钮 y=11..39、中心 25px。同行的 .an3WzG_titleRow[20,10,354,31] 与
     .an3WzG_headerUtilities[191,11,151,28] 也以 25px 为中心 —— 25px 是会话窗
     整行控件的基准线，不能动它（动了就和标题错位）。
   · 侧边栏顶部图标（.wtg9ga_brandMark 里的 FishLogo，24px）与侧边栏折叠按钮
     （.wtg9ga_toggle = [data-sidebar-toggle]，28px）同在 .wtg9ga_logoRow：
     官方 .wtg9ga_root{padding-top:6px} + .wtg9ga_logoRow{height:60px}
     → 行 y=6..66、中心 36px（探针实测 .wtg9ga_logoRow[22,6,246,60]、
     .wtg9ga_brandName[59,24,156,24] 亦印证中心 36px）。
   两者相差 11px：抽屉滑入时侧栏这一行比会话窗按钮低一截，看着没对齐。
   做法：用一个变量 --dshweb-top-control-center 把三者钉在同一水平线：
   · 会话窗按钮显式按「中心 - 半高(14px)」定位（当前等价于核心的 11px，
     不改动观感，只是把基准显式化、可调）；
   · 侧栏 logoRow 用负 margin 整体上移 (36px - 中心)，后续 newSession /
     面板列表同步上移，行与行之间不会撕出空隙。
   仅 [data-remote="mobile"] 命中；要整体上下微调只改这一个变量即可。 */
[data-remote="mobile"] {
  --dshweb-top-control-center: 25px;
}
[data-remote="mobile"] .mP3x-q_frame[data-sidebar-drawer] .mP3x-q_leadingSeat {
  top: calc(var(--dshweb-top-control-center, 25px) - 14px) !important;
}
[data-remote="mobile"] .wtg9ga_logoRow {
  margin-top: calc(var(--dshweb-top-control-center, 25px) - 36px) !important;
}

/* ── 反馈 #3：账号弹窗（头像点开的菜单）在手机上太小 ──────────────
   primitives Menu surface = ._surface_1w4el_1（portal 到 body），列表 =
   ._list_1p5el_7{min-width:min(144px,…)}，菜单项 ._item_1p5el_105
   {min-height:34px;font-size:13px} —— 桌面鼠标尺寸，手机触控太小。
   手机端统一放大：宽 ≥250px（仍留 24px 屏幕边距），行高 ≥44px 达到
   iOS 触控目标标准，字号 14px。影响所有 primitives 弹出菜单
   （账号菜单 / 右键菜单），对触屏都是改善。 */
[data-remote="mobile"] ._surface_1w4el_1._list_1p5el_7 {
  min-width: 250px !important;
  max-width: min(360px, calc(100vw - 24px)) !important;
}
[data-remote="mobile"] ._item_1p5el_105 {
  min-height: 44px !important;
  font-size: 14px !important;
  line-height: 20px !important;
  padding-top: 8px !important;
  padding-bottom: 8px !important;
}
[data-remote="mobile"] ._item_1p5el_105 ._itemIcon_1p5el_105,
[data-remote="mobile"] ._item_1p5el_105 [aria-hidden] svg {
  width: 18px !important;
  height: 18px !important;
}
`;
}
/**
 * 读取核心写进 <head> 的「首屏主题」（boot-theme）。
 *
 * 核心在返回 HTML 时已经把一条 <style> 放在 head 最前面，内容形如：
 *   - 用户手动选了深色： `:root{color-scheme:dark}body{background-color:#151517;--dsh-boot-bg:#151517}`
 *   - 用户手动选了浅色： `:root{color-scheme:light}body{background-color:#fff;--dsh-boot-bg:#fff}`
 *   - 跟随系统：        light 段 + `@media(prefers-color-scheme:dark){...}`
 * 这是唯一「页面首屏到底会用哪个底色」的权威来源（主题偏好存在 Host 配置里，
 * 网关侧拿不到，也不能靠 localStorage 猜）。
 */
function parseBootTheme(html) {
    const style = html.match(/<style[^>]*>([\s\S]*?)<\/style>/i);
    const css = style ? style[1] : "";
    // 跟随系统：同一份 CSS 里带 prefers-color-scheme 媒体查询 → 保留两条 media meta。
    if (/@media[^{]*prefers-color-scheme/i.test(css)) {
        return { preference: null, background: "#151517" };
    }
    const dark = /color-scheme:\s*dark/i.test(css);
    const bg = css.match(/--dsh-boot-bg:\s*([^;}\s]+)/i);
    const fallback = dark ? "#151517" : "#ffffff";
    return { preference: dark ? "dark" : "light", background: (bg ? bg[1] : fallback).trim() };
}
/**
 * iOS 状态栏同色脚本（真机探针 + IMG_2047/2048 定性后的定点修复）。
 *
 * 真机实证（顶部探针 JSONL 14 次上报）：页面内 0 blur / 0 backdrop-filter /
 * 0 半透明覆盖层；header 纯白、env(safe-area-inset-top) 全程 0px。用户看到的
 * 「进入时顶部灰带 / 毛玻璃，点按钮后消失，状态栏灰 vs 页面白」不是 DOM 元素，
 * 而是 iOS 在 status-bar-style=default 下用 theme-color 给系统状态栏条上色时，
 * head 里同时存在多条 theme-color（我们注入的 1-2 条 + 核心 ThemePresenter
 * 运行期追加的第三条 getComputedStyle(body).backgroundColor），取值在
 * boot → React 挂载之间来回跳变造成的颜色错配。
 *
 * 修法：任何时刻只保留一条不带 media 的 theme-color，且它的值恒等于
 * 当前 body 的实际底色（rgba→#rrggbb 归一）。
 * - MutationObserver 监听 head 的子节点增删与 meta content 属性变化，
 *   ThemePresenter 一写入第三条就立即归一；
 * - body 挂载前（脚本在 </head> 前、body 还不存在）computed 取不到有效色，
 *   就保留原有 meta 不动，等 load / 轮询窗口再同步；
 * - 全程 try/catch，绝不阻塞首屏。
 */
function buildStatusBarSync() {
    const js = `(function(){
  try {
    var HEAD = document.head;
    if (!HEAD) return;
    function toHex(c) {
      if (!c) return null;
      var m = c.match(/rgba?\\(([^)]+)\\)/);
      if (m) {
        var p = m[1].split(',').map(function (s) { return parseFloat(s); });
        if (p.length >= 3) {
          if (p.length >= 4 && p[3] === 0) return null;
          function h(n) { n = Math.round(n).toString(16); return n.length < 2 ? '0' + n : n; }
          return '#' + h(p[0]) + h(p[1]) + h(p[2]);
        }
        return null;
      }
      c = c.trim();
      if (c.charAt(0) === '#' && (c.length === 7 || c.length === 4)) return c;
      return null;
    }
    function sync() {
      var el = document.body || document.documentElement;
      if (!el) return;
      var bg = toHex(getComputedStyle(el).backgroundColor);
      if (!bg) return;
      var metas = HEAD.querySelectorAll('meta[name="theme-color"]');
      var keep = null;
      for (var i = 0; i < metas.length; i++) {
        var m = metas[i];
        if (m.getAttribute('media')) { if (m.parentNode) m.parentNode.removeChild(m); continue; }
        if (!keep) { keep = m; } else if (m.parentNode) { m.parentNode.removeChild(m); }
      }
      if (!keep) {
        keep = document.createElement('meta');
        keep.setAttribute('name', 'theme-color');
        HEAD.appendChild(keep);
      }
      if (keep.getAttribute('content') !== bg) keep.setAttribute('content', bg);
    }
    sync();
    if (window.MutationObserver) {
      new MutationObserver(function () { sync(); }).observe(HEAD, {
        childList: true, attributes: true, subtree: false, attributeFilter: ['content'],
      });
    }
    var n = 0;
    var t = setInterval(function () { sync(); if (++n > 40) clearInterval(t); }, 250);
    window.addEventListener('load', sync);
  } catch (e) {}
})();`;
    return `<script id="dshweb-status-sync">${js}</script>`;
}
/** 在 </head> 前注入移动端 theme-color / viewport-fit / 定制 style。 */
function injectMobileHead(html, fontScale) {
    // theme-color 必须跟着「首屏主题」走，不能只按 prefers-color-scheme 猜。
    // 关键 Bug（用户 IMG_2032.png）：手机系统是浅色、而 App 主题是深色时，
    // 原来那条 media="(prefers-color-scheme: light)" content="#ffffff" 会命中，
    // iOS 在 status-bar-style=default 下用 theme-color 涂满它保留的状态栏条，
    // 于是深色启动页顶部被刷出一条白色「毛玻璃」盖 —— 这正是用户看到的残留遮盖。
    // 修法：首屏主题是明确的深/浅色时，只发一条不带 media 的 theme-color
    // （取首屏真实底色），让状态栏条与页面同色；只有「跟随系统」时才发两条 media。
    const boot = parseBootTheme(html);
    // 状态栏同色策略（真机探针定性后收紧）：无论 boot 是否「跟随系统」，
    // 都只发一条不带 media 的 theme-color = 首屏真实底色。
    // 跟随系统的场景由 buildStatusBarSync 脚本接管：boot CSS 的
    // @media(prefers-color-scheme) 会先把 body 底色染对，脚本随后把
    // theme-color 同步为该底色；多条 meta / ThemePresenter 追加的第三条
    // 一律被归一 —— iOS 状态栏条颜色从此恒等于页面底色（消灰带/错配）。
    // （preference===null 时的 fallback 色不影响深色系统：boot style 仍带
    //  media 查询，body 先行染深，脚本 250ms 内把 meta 改成深色。）
    const themeColor = `<meta name="theme-color" content="${boot.background}" />`;
    const head = [
        themeColor,
        // 关键 Bug 修复：必须是 default，不能是 black-translucent。
        // black-translucent 会让 iOS 把系统状态栏的「毛玻璃」画在网页内容「之上」，
        // 无论怎么加 padding、关 Safari「允许延伸网站颜色」都盖不住（参考
        // dsh-mobile-console 项目 web/index.html 注释与 README 档 7 结论）。
        // default 让系统自己占住那条不透明状态栏，网页从它下方开始，
        // env(safe-area-inset-top) 恒为 0，顶栏 / 侧边栏开关自然完整可见、可触控。
        // 注意：主屏图标会缓存旧的 status-bar-style，改完需从主屏删除后
        // 重新「添加到主屏幕」才会生效。
        '<meta name="apple-mobile-web-app-capable" content="yes" />',
        '<meta name="apple-mobile-web-app-status-bar-style" content="default" />',
        `<style id="${DSHWEB_STYLE_ID}">${buildMobileCss(fontScale)}</style>`,
        // 状态栏同色脚本：归一 theme-color（恒等于 body 底色），消「灰带/状态栏灰 vs 页白」
        buildStatusBarSync(),
    ].join("");
    // viewport 追加 viewport-fit=cover，让安全区 env() 生效
    let out = html;
    out = out.replace(/<meta([^>]*?)name=["']viewport["']([^>]*?)content=["']([^"']*)["']([^>]*)>/i, (all, pre, mid, content, post) => {
        if (/viewport-fit/i.test(content))
            return all;
        return `<meta${pre}name="viewport"${mid}content="${content}, viewport-fit=cover"${post || ""}>`;
    });
    // 第 9 轮：iOS 26/27 standalone PWA 系统级顶部 progressive blur 的隐形哑元素。
    // 直接写进 <body> 开头（HTML 源码级，非 JS 后插），保证 WebKit 首次布局/绘制
    // 前就存在，从而「刚进入时」首帧判定即命中 —— 用户实测点按钮后 blur 才消失，
    // 若靠脚本后插会错过冷启动那一次判定。样式见 buildMobileCss 的长注释。
    // 只在真正的移动端注入（本函数仅 mobile 调用），桌面零影响。
    if (!/class="dshweb-ios-blur-fix"/.test(out)) {
        out = out.replace(/(<body\b[^>]*>)/i, '$1<div class="dshweb-ios-blur-fix" aria-hidden="true"></div>');
    }
    const at = out.toLowerCase().indexOf("</head>");
    if (at < 0)
        return out + head;
    return out.slice(0, at) + head + out.slice(at);
}

export {
    DSHWEB_STYLE_ID,
    MOBILE_ATTR,
    buildMobileCss,
    injectMobileHead,
};
