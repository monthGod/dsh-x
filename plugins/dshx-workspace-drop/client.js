// 客户端半：把「添加工作区」挂成页面里的一个入口，供壳（Rust 侧）调用。
//
// 手写 __ModuleLoader__ 格式而不是构建产物：这个包只有十几行，走一遍
// 构建链的收益为负（壳在 dev 下直接从源码树加载它）。
//
// 暴露的接口只有一个方法，参数是文件夹的绝对路径：
//   globalThis.__dshxShell.addWorkspace(path) -> Promise<workspaceId>
// 语义与界面上的「添加工作区」一致：先 workspaces.create({path})，
// 再 uiWorkspace.openWorkspace(workspaceId) 把它切过去。

window.__ModuleLoader__.load({
  id: `dshx-workspace-drop`,
  factory: (require) => {
    var module = { exports: {} }
    var exports = module.exports
    Object.defineProperty(exports, Symbol.toStringTag, { value: `Module` })

    /** 往壳日志里留一行（console 在发布版里看不见）。 */
    function report(message) {
      try {
        window.ipc.postMessage(`dshx:log:${message}`)
      } catch (error) {
        // 日志通道本身不可用就算了
      }
    }

    /** 这次拖拽里有没有文件夹（DataTransferItem 只有 dragover/drop 时能问）。 */
    function hasDirectory(dataTransfer) {
      if (!dataTransfer || !dataTransfer.items) return false
      for (const item of Array.from(dataTransfer.items)) {
        if (item.kind !== `file`) continue
        const entry = item.webkitGetAsEntry ? item.webkitGetAsEntry() : null
        if (entry && entry.isDirectory === true) return true
      }
      return false
    }

    /**
     * 从拖拽数据里摸出 file:// 路径。
     *
     * Finder 的拖拽同时提供 `public.file-url`，映射到页面里就是
     * `text/uri-list`（`text/plain` 偶尔也带）。这条比壳去读系统 pasteboard
     * 可靠：页面就在拖拽会话里，数据是 WebKit 直接给的。
     */
    function pathsFromDrag(dataTransfer) {
      const paths = []
      if (!dataTransfer) return paths
      for (const type of [`text/uri-list`, `text/plain`]) {
        let data = ``
        try {
          data = dataTransfer.getData(type) || ``
        } catch (error) {
          continue
        }
        for (const line of data.split(/\r?\n/)) {
          const text = line.trim()
          if (!text.startsWith(`file://`)) continue
          try {
            const url = new URL(text)
            const path = decodeURIComponent(url.pathname)
            if (path && !paths.includes(path)) paths.push(path)
          } catch (error) {
            // 不是合法 URL 就当没看见
          }
        }
      }
      return paths
    }

    /**
     * 把页面自己的拖拽浮层收回去。
     *
     * 页面（dsh-client-ui-attachment 的 `installDocumentDropEvents`）靠
     * document 上的 dragenter/dragleave/drop 计数维护「正在拖」的状态，
     * window 上的 `dragend` 无条件清零。我们吞掉了 `drop`，它那套状态
     * 就再也回不到零——浮层会一直挂着。所以接管之后补发一个 `dragend`：
     * 它的处理函数不看事件内容，只做 reset。
     */
    function resetPageDragState() {
      try {
        window.dispatchEvent(new Event(`dragend`))
      } catch (error) {
        console.error(`[dshx-workspace-drop] 回收浮层失败`, error)
      }
    }

    /**
     * 拖文件夹进窗口 = 添加工作区。
     *
     * 只接管「有文件夹」的拖拽：图片、普通文件、文本一概不碰，页面自己的
     * 上传/粘贴逻辑原样保留。路径优先从拖拽数据里取（`text/uri-list`），
     * 取不到再让壳用原生拦截记下的那份兜底。
     */
    function installDrop() {
      const onDrop = (event) => {
        const dataTransfer = event.dataTransfer
        const isFolder = hasDirectory(dataTransfer)
        const paths = isFolder ? pathsFromDrag(dataTransfer) : []
        const types = dataTransfer ? Array.from(dataTransfer.types || []) : []
        window.ipc.postMessage(
          `dshx:log:drop types=${types.join(`,`) || `(空)`} folder=${isFolder} paths=${paths.join(`|`) || `(无)`}`,
        )
        if (!isFolder) return
        event.preventDefault()
        event.stopImmediatePropagation()
        // 无论下面走哪条路，页面浮层都要收回去
        resetPageDragState()
        if (paths.length > 0) {
          for (const path of paths) {
            globalThis.__dshxShell.addWorkspace(path).then(
              (workspaceId) => report(`add-result ok ${workspaceId}`),
              (error) => report(`add-result error ${error && error.message ? error.message : error}`),
            )
          }
          return
        }
        try {
          window.ipc.postMessage(`dshx:dropfolder`)
        } catch (error) {
          console.error(`[dshx-workspace-drop] 通知壳失败`, error)
        }
      }
      window.addEventListener(`drop`, onDrop, true)
      return () => {
        window.removeEventListener(`drop`, onDrop, true)
      }
    }

    function apply(ctx) {
      const bridge = Object.freeze({
        async addWorkspace(path) {
          if (typeof path !== `string` || path.length === 0) {
            throw new TypeError(`addWorkspace(path) 需要一个非空字符串路径`)
          }
          const workspace = await ctx.get(`workspaces`).create({ path })
          report(`create ok ${workspace.workspaceId}`)
          // 打开失败不影响「已经加进来」这件事：壳只关心工作区别丢
          try {
            await ctx.get(`uiWorkspace`).openWorkspace(workspace.workspaceId)
            report(`open ok ${workspace.workspaceId}`)
          } catch (error) {
            report(`open error ${error && error.message ? error.message : error}`)
          }
          return workspace.workspaceId
        },
      })

      globalThis.__dshxShell = bridge
      ctx.effect(installDrop)
      // 装机自证：这条能出现在壳日志里，说明客户端半确实被加载了
      try {
        window.ipc.postMessage(`dshx:log:workspace-drop 客户端已就绪`)
      } catch (error) {
        console.error(`[dshx-workspace-drop] 上报就绪失败`, error)
      }
      ctx.effect(() => () => {
        if (globalThis.__dshxShell === bridge) delete globalThis.__dshxShell
      })
    }

    exports.apply = apply
    exports.inject = [`workspaces`, `uiWorkspace`]
    return module.exports
  },
})
