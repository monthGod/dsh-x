// 客户端半：盯着会话状态，把「需要你」的时刻告诉壳。
//
// 数据源是 `uiSession.sessionStatus`（HostObservable）：跟侧栏未读红点同一份
// 状态，所以规则天然一致——前台正开着的那个会话，又一次完成不算未读。
//
// 上报协议（window.ipc.postMessage 一行一条）：
//   dshx:attention:<json>  新出现的「需要你」事件
//                          {kind:'done'|'approval'|'question', session, title, failed}
//   dshx:unread:<n>        当前待你处理的会话数（完成未读 + 等你回答），壳拿它做角标
//   dshx:busy:<n>          当前正在跑的会话数，壳拿它推迟休眠
//   dshx:bridge-ready      页面已装好，壳可以回放「唤醒后要打开哪个会话」
//
// 暴露的接口（壳唤醒页面之后调用）：
//   globalThis.__dshxNotify.openSession(sessionId) -> Promise<boolean>
// 用独立全局名而不是 __dshxShell：那个被拖拽插件 Object.freeze 了，加不上属性。

window.__ModuleLoader__.load({
  id: `dshx-notify`,
  factory: (require) => {
    var module = { exports: {} }
    var exports = module.exports
    Object.defineProperty(exports, Symbol.toStringTag, { value: `Module` })

    function post(message) {
      try {
        window.ipc.postMessage(message)
      } catch (error) {
        // 通道不可用就静默：这是通知，不是业务
      }
    }

    function report(message) {
      post(`dshx:log:${message}`)
    }

    let ctxRef = null

    /**
     * 会话标题：会话列表行上的 `displayTitle`（持久标题 → 项目目录名 → id）。
     * 列表还没到就返回空，壳会用会话 id 兜底。
     */
    function titleOf(sessionId) {
      try {
        const sessions = ctxRef && ctxRef.get(`sessions`)
        const list = sessions && sessions.list && sessions.list.getSnapshot ? sessions.list.getSnapshot() : null
        const row = list && list.byId ? list.byId[sessionId] : null
        const title = row && row.displayTitle
        return typeof title === `string` ? title : ``
      } catch (error) {
        return ``
      }
    }

    function apply(ctx) {
      ctxRef = ctx
      const uiSession = ctx.get(`uiSession`)
      const status = uiSession && uiSession.sessionStatus ? uiSession.sessionStatus : null
      if (!status || typeof status.getSnapshot !== `function` || typeof status.subscribe !== `function`) {
        report(`sessionStatus 不可用：消息提醒关闭`)
        return
      }

      /** 上一轮看到的状态，用来做「从无到有」的差分。 */
      let previous = { unread: new Set(), pending: new Map(), busy: -1, badge: -1 }
      // 第一次读到的是**基线**，不是新事件：启动时已经攒着的未读不该再弹一轮横幅。
      // 但角标要报，否则界面上的红点和 Dock 角标对不上。
      let primed = false

      const sync = () => {
        let snapshot
        try {
          snapshot = status.getSnapshot()
        } catch (error) {
          return
        }
        if (!snapshot || typeof snapshot.forEach !== `function`) return

        const unread = new Set()
        const pending = new Map()
        let busy = 0
        snapshot.forEach((value, sessionId) => {
          if (!value) return
          if (value.running === true) busy += 1
          if (value.completionUnread === true) {
            unread.add(sessionId)
            if (primed && !previous.unread.has(sessionId)) {
              post(
                `dshx:attention:${JSON.stringify({
                  kind: `done`,
                  session: sessionId,
                  title: titleOf(sessionId),
                  failed: value.completionFailed === true,
                })}`,
              )
            }
          }
          const interaction = value.pendingInteraction
          if (interaction && typeof interaction === `object`) {
            pending.set(sessionId, interaction.key)
            if (primed && previous.pending.get(sessionId) !== interaction.key) {
              post(
                `dshx:attention:${JSON.stringify({
                  kind: interaction.kind || `interaction`,
                  session: sessionId,
                  title: titleOf(sessionId),
                  failed: false,
                })}`,
              )
            }
          }
        })

        const badge = unread.size + pending.size
        if (badge !== previous.badge) {
          previous.badge = badge
          post(`dshx:unread:${badge}`)
        }
        if (busy !== previous.busy) {
          previous.busy = busy
          post(`dshx:busy:${busy}`)
        }
        previous = { unread, pending, busy, badge }
        primed = true
      }

      // 订阅之后的首次 sync 在 effect 里跑：此时数据源已就绪
      ctx.effect(() => {
        const off = status.subscribe(sync)
        sync()
        return () => {
          if (typeof off === `function`) off()
        }
      })

      const bridge = Object.freeze({
        async openSession(sessionId) {
          if (typeof sessionId !== `string` || sessionId.length === 0) return false
          const workspace = ctx.get(`uiWorkspace`)
          if (!workspace || typeof workspace.openSession !== `function`) return false
          try {
            await workspace.openSession(sessionId)
            return true
          } catch (error) {
            report(`openSession 失败 ${error && error.message ? error.message : error}`)
            return false
          }
        },
      })
      globalThis.__dshxNotify = bridge

      post(`dshx:bridge-ready`)
      report(`notify 客户端已就绪`)

      ctx.effect(() => () => {
        if (globalThis.__dshxNotify === bridge) delete globalThis.__dshxNotify
      })
    }

    exports.apply = apply
    exports.inject = [`uiSession`, `uiSession.sessionStatus`, `uiWorkspace`, `sessions`]
    return module.exports
  },
})
