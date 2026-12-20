//! dsh 运行时：配置、子进程监督、内置插件、远程 URL。
//!
//! 壳不实现任何 dsh 逻辑，只负责把它拉起来、盯住、再收掉。

pub mod config;
pub mod cua;
pub mod cua_feed;
pub mod dsh;
pub mod embed;
pub mod supervisor;
