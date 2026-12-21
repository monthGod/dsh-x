// DSH X 壳自带插件的宿主半：什么都不做。
//
// 真正干活的是客户端半（./client.js）。宿主这一条 entry 存在的唯一理由，
// 是让插件树里出现这个包，客户端构建期才会按 export "./client" 服务它；
// 壳用 `dsh --patch <生成的 yml>` 以 `insert:` 把它挂进本次启动的插件树。

export const name = 'dshx-workspace-drop'

export function apply() {}
