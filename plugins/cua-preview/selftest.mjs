// `client.js` 的自测：用假的 window/ctx 驱动一遍，锁住四件事——
//   1. 只订阅「正在跑」的会话，跑完 2 秒后收掉
//   2. 只转发 cua 的事件，别的工具一概不发
//   3. 图片块原样保留，超长文本截到 8KB
//   4. 流断了会退避重连（只要会话还在跑）
//
// 跑法（不需要 dsh，也不需要浏览器）：
//   node --test plugins/cua-preview/selftest.mjs
import assert from 'node:assert/strict'
import test from 'node:test'

/** 装一个最小页面环境，返回记账本。 */
function harness({ running = [] } = {}) {
  const ipc = []
  const listeners = new Set()
  const streams = []
  const snapshot = new Map(running.map((id) => [id, { running: true }]))

  const status = {
    getSnapshot: () => snapshot,
    subscribe: (fn) => {
      listeners.add(fn)
      return () => listeners.delete(fn)
    },
  }

  const cleanups = []
  const ctx = {
    get: (name) => {
      if (name === 'uiSession') return { sessionStatus: status }
      if (name === 'remote') {
        return {
          session: {
            observeEvent: (request, signal) => {
              const queue = []
              const waiters = []
              const stream = {
                request,
                signal,
                queue,
                push: (frame) => {
                  const w = waiters.shift()
                  if (w) w({ value: frame, done: false })
                  else queue.push(frame)
                },
                end: () => {
                  const w = waiters.shift()
                  if (w) w({ done: true })
                  else queue.push(null)
                },
                aborted: false,
              }
              signal?.addEventListener?.('abort', () => {
                stream.aborted = true
                stream.end()
              })
              streams.push(stream)
              return {
                [Symbol.asyncIterator]: () => ({
                  next: () =>
                    queue.length > 0
                      ? Promise.resolve(
                          queue[0] === null
                            ? (queue.shift(), { done: true })
                            : { value: queue.shift(), done: false },
                        )
                      : new Promise((resolve) => waiters.push(resolve)),
                }),
              }
            },
          },
          $stream: undefined,
        }
      }
      return undefined
    },
    effect: (fn) => {
      const dispose = fn()
      if (typeof dispose === `function`) cleanups.push(dispose)
    },
  }

  // 模拟 dsh 的模块加载器：装插件时只求值 factory 拿到 exports，
  // 真正跑 apply 是 dsh 解析完 inject 之后的事。
  let exports
  globalThis.window = {
    ipc: { postMessage: (line) => ipc.push(String(line)) },
    __ModuleLoader__: {
      load: ({ factory }) => {
        exports = factory(() => undefined)
        return exports
      },
    },
  }

  const boot = () => exports?.apply?.(ctx)
  const dispose = () => {
    for (const d of cleanups.splice(0)) d()
  }
  return { ipc, status, ctx, streams, snapshot, listeners, boot, dispose }
}

/** 让出几轮事件循环，等插件的 async 生成器跑到 await 上。 */
const settle = () => new Promise((r) => setTimeout(r, 20))

const dispatch = (method, params, extra = {}) =>
  JSON.stringify({
    type: 'tool/ptc-dispatch',
    seq: 1,
    time: 1797588493744,
    data: {
      name: 'cua',
      arguments: { method, params },
      content: [],
      ...extra,
    },
  })

let loaded = 0
let active = null
/** 装页面环境 → 求值 client.js → 模拟 dsh 启动插件（解析完 inject 后调 apply）。 */
async function loadPlugin(h) {
  // 上一个用例的插件要收掉：否则它的订阅还在往（新的）window 里发。
  active?.dispose()
  active = h
  // 每次 import 都要重新求值：改 query 绕开 ESM 缓存
  const url = new URL(`./client.js?t=${loaded++}`, import.meta.url)
  await import(url.href)
  h.boot()
}

test('只订阅正在跑的会话，跑完 2 秒后收掉', async () => {
  const h = harness({ running: ['s-1'] })
  await loadPlugin(h)
  await settle()

  // 插件在 apply 里读过一次快照 → 已经开始订阅 s-1
  assert.equal(h.streams.length, 1)
  assert.deepEqual(h.streams[0].request, { address: { kind: 'session', sessionId: 's-1' } })

  // 会话结束：立刻不该再订阅新流，但 2 秒内保持（等尾巴事件）
  h.snapshot.set('s-1', { running: false })
  for (const fn of h.listeners) fn()
  await settle()
  assert.equal(h.streams.length, 1, '刚跑完不该马上重开')
  assert.equal(h.streams[0].aborted, false, '留 2 秒尾巴')

  await new Promise((r) => setTimeout(r, 2100))
  assert.equal(h.streams[0].aborted, true, '2 秒后关掉订阅')

  // 再有新会话开始跑，要能再订阅上
  h.snapshot.set('s-2', { running: true })
  for (const fn of h.listeners) fn()
  await settle()
  assert.equal(h.streams.length, 2)
  assert.deepEqual(h.streams[1].request, { address: { kind: 'session', sessionId: 's-2' } })
})

test('只转发 cua 事件，图片原样保留、超长文本截断', async () => {
  const h = harness({ running: ['s-1'] })
  await loadPlugin(h)
  await settle()
  const stream = h.streams[0]

  // 非 cua 的派发：不发
  stream.push({
    type: 'event',
    event: { type: 'tool/ptc-dispatch', seq: 1, time: 1, data: { name: 'bash', arguments: {} } },
  })
  // 只读查询：不发（壳那边也会再过滤一遍）
  stream.push({
    type: 'event',
    event: JSON.parse(dispatch('getState', {})),
  })
  // 真正的动作：发
  const big = 'x'.repeat(9000)
  stream.push({
    type: 'event',
    event: {
      type: 'tool/ptc-dispatch',
      seq: 2,
      time: 2,
      data: {
        name: 'cua',
        arguments: { method: 'click', params: { appHandle: 'AB:app:3', x: 10, y: 20 } },
        content: [
          { type: 'text', text: big },
          {
            type: 'image',
            attachment: {
              attachmentId: 'sha256:320ce1eb754b6e78ec1315e2019516b388f3144f8c3ec4417ed268609868a71d',
              mediaType: 'image/webp',
              width: 1000,
              height: 800,
            },
          },
        ],
      },
    },
  })
  await settle()

  const cua = h.ipc.filter((l) => l.startsWith('dshx:cua:'))
  // bash 丢掉；getState 虽然是「只读查询」也要转——它的 content 里带
  // appHandle/pid，壳靠它学 pid（提取完就不再显示，判断在壳里）。
  assert.equal(cua.length, 2, '只该转发 cua 的两条')
  const event = cua
    .map((line) => JSON.parse(line.slice('dshx:cua:'.length)))
    .find((e) => e.data.arguments.method === 'click')
  assert.ok(event, '点击那条必须转发')
  assert.equal(event.data.name, 'cua')
  assert.ok(event.data.arguments.params.appHandle, 'appHandle 必须留着，壳靠它学 pid')
  assert.equal(event.data.content[0].text.length, 8000, '超长文本截到 8KB')
  assert.equal(event.data.content[1].type, 'image', '图片块一点都不能动')
  assert.equal(
    event.data.content[1].attachment.attachmentId,
    'sha256:320ce1eb754b6e78ec1315e2019516b388f3144f8c3ec4417ed268609868a71d',
  )
})

test('同一次动作的 start 与 result 不重发', async () => {
  const h = harness({ running: ['s-1'] })
  await loadPlugin(h)
  await settle()
  const stream = h.streams[0]

  // 一次点击在流里是 start + dispatch 两条，只该转后一条
  const start = JSON.parse(dispatch('click', { x: 10, y: 20 }))
  start.type = 'tool/ptc-dispatch-start'
  stream.push({ type: 'event', event: start })
  stream.push({ type: 'event', event: JSON.parse(dispatch('click', { x: 10, y: 20 })) })
  // 老式工具面的 result 上没有 name，认不出方法，不该发
  stream.push({
    type: 'event',
    event: { type: 'tool/result', seq: 9, time: 9, data: { callId: 'c1', content: [] } },
  })
  await settle()

  const cua = h.ipc.filter((l) => l.startsWith('dshx:cua:'))
  assert.equal(cua.length, 1, '一次动作只转一条')
  assert.equal(JSON.parse(cua[0].slice('dshx:cua:'.length)).type, 'tool/ptc-dispatch')
})

test('老式 cua_* 工具调用也认，run_code 壳不重复发', async () => {
  const h = harness({ running: ['s-1'] })
  await loadPlugin(h)
  await settle()
  const stream = h.streams[0]

  stream.push({
    type: 'event',
    event: {
      type: 'tool/call',
      seq: 1,
      time: 1,
      data: { name: 'cua_typeText', arguments: '{"appHandle":"AB:app:3","text":"hi"}' },
    },
  })
  stream.push({
    type: 'event',
    event: {
      type: 'tool/call',
      seq: 2,
      time: 2,
      data: { name: 'cua_run_code', arguments: '{"code":"await cua.getState()"}' },
    },
  })
  await settle()
  const cua = h.ipc.filter((l) => l.startsWith('dshx:cua:'))
  assert.equal(cua.length, 1, 'cua_run_code 只是壳，真正的动作会单独出现')
  assert.equal(JSON.parse(cua[0].slice('dshx:cua:'.length)).data.name, 'cua_typeText')
})

test('流断了只要会话还在跑就退避重连', async () => {
  const h = harness({ running: ['s-1'] })
  await loadPlugin(h)
  await settle()
  assert.equal(h.streams.length, 1)
  h.streams[0].end() // 宿主重开/网络抖动
  await new Promise((r) => setTimeout(r, 1200))
  assert.equal(h.streams.length, 2, '应该自己重连上')
})

test('没有 remote.session 时安静退化', async () => {
  const h = harness({ running: ['s-1'] })
  // 拆掉 remote 再加载
  const realGet = h.ctx.get
  h.ctx.get = (name) => (name === 'remote' ? undefined : realGet(name))
  await loadPlugin(h)
  await settle()
  assert.equal(h.streams.length, 0)
  assert.ok(h.ipc.some((l) => l.startsWith('dshx:log:')), '要往日志里说一声')
})
