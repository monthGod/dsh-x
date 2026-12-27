//! 与 dsh 进程相关的一切：定位可执行文件、挑端口、认证探测、拉起进程、健康巡检、
//! 内置插件投递。
//!
//! 依赖方向：`host` 只向下依赖 `support`，不认识窗口（`app`）也不认识原生能力
//! （`platform`）。状态推进在 `supervisor.rs`，其余是纯函数与小工具。

pub mod auth;
pub mod bin;
pub mod bridge;
pub mod config;
pub mod embed;
pub mod port;
pub mod remote;
pub mod spawn;
pub mod supervisor;
