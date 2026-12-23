// 宿主半：只让这个包出现在插件树里，没有服务、没有命令。
//
// 真正干活的是客户端半（client.js）和壳（Rust 侧 src/platform/notify.rs）。

export const name = `dshx-notify`

export function apply() {}
