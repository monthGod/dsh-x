// 页内半：订阅「正在跑」的会话事件流，把 cua 动作原样送去 DSH X 壳。
//
// 为什么在页面里做：dsh 的事件流是 Host → WebSocket → 页面的一条既有通道，
// 页面里已经拿得到完整的 ToolCall / PtcDispatch 事件（含截图附件引用）。
// 壳（原生进程）只要从 `window.ipc.postMessage` 收一行 JSON 就够了，
// 不用再 tail `session.v4.jsonl.zstd`、不用 zstd 解码、也不受日志格式漂移影响。
//
// 上报协议（一行一条）：
//   dshx:cua:<json>   一条会话事件，形如 {"type":"tool/ptc-dispatch","seq":…,"time":…,"data":{…}}
//                     与日志里那一行同形（壳的解析器原样复用）
//   dshx:log:<text>   排障信息，进壳的日志
//
// 只转两类事件（各一次动作一条，不重发）：
//   tool/ptc-dispatch  name === 'cua'       代码模式（PTC）里 agent 调 cua 的那次派发
//   tool/call          name 以 'cua_' 开头  老式工具面（MCP 直接暴露的 cua_* 工具）
window.__ModuleLoader__.load({
  id: `cua-preview`,
  factory: (require) => {
    const module = { exports: {} }

    const post = (line) => {
      try {
        window.ipc.postMessage(line)
      } catch (error) {
        // 没有 ipc 桥（用别的宿主打开页面）时安静退化为「不预览」。
      }
    }
    const report = (text) => post(`dshx:log:[cua-preview] ${text}`)

    // content 里的大字符串（无障碍树动辄上百 KB、完整 JSON 列表也有几 KB）
    // 只留前 8KB：壳里真正要的只有两样——图片块（对象，不截断）和
    // appHandle/pid 那种小 JSON。截断后的字符串壳解析失败即忽略，不影响。
    const CONTENT_LIMIT = 8000

    const isCuaName = (name) =>
      name === `cua` || (typeof name === `string` && name.startsWith(`cua_`))

    const relevant = (event) => {
      if (!event || typeof event !== `object`) return false
      const data = event.data
      if (!data || typeof data !== `object`) return false
      // 一次 cua 调用在流里是「dispatch-start + dispatch」两条：start 没有结果，
      // 转上去浮窗就会为同一次动作闪两遍。只转带结果的那条。
      if (event.type === `tool/ptc-dispatch`) {
        return data.name === `cua`
      }
      if (event.type === `tool/call`) {
        // 老式工具面只有 call 这条带方法名/参数（result 上不带 name，认不出来）；
        // cua_run_code 只是「用代码调 cua」的壳：真正的动作会以 ptc-dispatch
        // 单独出现，别让壳把浮窗刷两遍（壳侧解析器也做同样的丢弃）。
        return isCuaName(data.name) && data.name !== `cua_run_code`
      }
      return false
    }

    const slim = (event) => {
      const data = event.data
      if (!Array.isArray(data.content)) return event
      let touched = false
      const content = data.content.map((block) => {
        if (
          block &&
          block.type === `text` &&
          typeof block.text === `string` &&
          block.text.length > CONTENT_LIMIT
        ) {
          touched = true
          return { ...block, text: block.text.slice(0, CONTENT_LIMIT) }
        }
        return block
      })
      if (!touched) return event
      return { ...event, data: { ...data, content } }
    }

    /** 一条订阅的生命周期：会话在跑就保持，掉线自动重开（连着失败就放弃）。 */
    const watch = (remote, sessionId, onDone) => {
      const state = { abort: new AbortController(), stopped: false, retry: 0, timer: null }
      const stop = () => {
        state.stopped = true
        if (state.timer !== null) clearTimeout(state.timer)
        try {
          state.abort.abort()
        } catch (error) {}
        onDone(sessionId)
      }
      const run = async () => {
        try {
          const frames = remote.session.observeEvent(
            { address: { kind: `session`, sessionId } },
            state.abort.signal,
          )
          for await (const frame of frames) {
            if (state.stopped) break
            state.retry = 0
            if (!frame || frame.type !== `event`) continue
            const event = frame.event
            if (!relevant(event)) continue
            post(`dshx:cua:${JSON.stringify(slim(event))}`)
          }
          if (!state.stopped) scheduleRetry()
        } catch (error) {
          if (!state.stopped) scheduleRetry(error)
        }
      }
      const scheduleRetry = (error) => {
        if (state.stopped) return
        // 会话结束/宿主重开会结束流；页面这边只能「退避重连」，等状态变更来收尾。
        // 连着失败 5 次就放弃：多半是页面与宿主版本不匹配，别在后台空转。
        state.retry += 1
        if (state.retry > 5) {
          report(`会话 ${sessionId} 连续订阅失败，不再重试：${String(error)}`)
          stop()
          return
        }
        if (error && state.retry === 1) report(`会话 ${sessionId} 订阅中断：${String(error)}`)
        state.timer = setTimeout(() => {
          state.timer = null
          if (!state.stopped) void run()
        }, 500 * 2 ** (state.retry - 1))
      }
      void run()
      return { stop }
    }

    const apply = (ctx) => {
      const remote = ctx.get(`remote`)
      const sessionStatus = ctx.get(`uiSession`)?.sessionStatus
      if (!remote || !remote.session) {
        report(`remote.session 不可用：cua 预览关闭`)
        return
      }
      if (!sessionStatus || typeof sessionStatus.subscribe !== `function`) {
        report(`sessionStatus 不可用：cua 预览关闭`)
        return
      }

      /** sessionId → {stop}；只在会话 running 期间存在。 */
      const watching = new Map()
      /** sessionId → 延时关停的 timer：会话刚跑完还可能有尾巴事件。 */
      const lingering = new Map()

      const open = (sessionId) => {
        const timer = lingering.get(sessionId)
        if (timer !== undefined) {
          clearTimeout(timer)
          lingering.delete(sessionId)
        }
        if (watching.has(sessionId)) return
        watching.set(
          sessionId,
          watch(remote, sessionId, (id) => watching.delete(id)),
        )
      }
      const closeSoon = (sessionId) => {
        if (!watching.has(sessionId)) return
        if (lingering.has(sessionId)) return
        const timer = setTimeout(() => {
          lingering.delete(sessionId)
          const entry = watching.get(sessionId)
          if (entry) entry.stop()
        }, 2000)
        lingering.set(sessionId, timer)
      }
      const sync = () => {
        let snapshot
        try {
          snapshot = sessionStatus.getSnapshot()
        } catch (error) {
          return
        }
        if (!snapshot || typeof snapshot.forEach !== `function`) return
        const running = new Set()
        snapshot.forEach((value, sessionId) => {
          if (value && value.running === true) running.add(sessionId)
        })
        for (const sessionId of running) open(sessionId)
        for (const sessionId of [...watching.keys()]) {
          if (!running.has(sessionId)) closeSoon(sessionId)
        }
      }

      ctx.effect(() => {
        const stop = sessionStatus.subscribe(sync)
        sync()
        return () => {
          stop()
          for (const timer of lingering.values()) clearTimeout(timer)
          lingering.clear()
          for (const entry of watching.values()) entry.stop()
          watching.clear()
        }
      })

      // 壳的日志里要能看到「插件确实跑起来了」：浮窗收不到画面时，第一步就是确认这行在不在。
      report(`cua-preview 客户端已就绪（会话状态 ${typeof sessionStatus.subscribe === `function` ? `可用` : `不可用`}）`)

      // 壳可能要问「现在有没有在预览的会话」，用于状态栏/排障。
      globalThis.__dshxCuaPreview = {
        sessions: () => [...watching.keys()],
      }
    }

    module.exports.apply = apply
    module.exports.inject = [`remote`, `remote.session`, `uiSession`, `uiSession.sessionStatus`]
    return module.exports
  },
})
