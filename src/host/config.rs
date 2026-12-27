//! 运行期配置：端口、休眠阈值、路径。
//!
//! 一律来自环境变量，优先级从高到低：显式 env → 默认值。
//! 不读配置文件（P1 阶段够用，且避免引入 serde/toml 的体积）。

use std::path::PathBuf;

pub struct Config {
    /// dsh web 监听端口
    pub port: u16,
    /// 期望端口（被占就往上找；回收自己的遗留 dsh 后回到它）
    pub preferred_port: u16,
    /// 绑定地址（DSH_X_HOST）：要给局域网/远程访问就填本机网卡的具体 IP。
    /// dsh 拒绝通配地址，0.0.0.0 无效，必须是 192.168.x.x 这类字面量。
    pub host: Option<String>,
    /// 远程访问配置：公网地址 + 受信 authority（见 remote.rs）
    pub remote: crate::host::remote::Remote,
    /// 显式指定的 dsh 可执行文件（DSH_X_BIN）
    pub bin: Option<String>,
    /// 隐藏后多久卸载页面（秒）
    pub hibernate_secs: u64,
    /// 健康巡检间隔（秒）；0 = 关闭
    pub health_secs: u64,
    /// 开 devtools
    pub devtools: bool,
    /// 只加载占位页，不拉 dsh（量基线用）
    pub static_mode: bool,
    /// 数据目录（锁文件、日志）
    pub data_dir: PathBuf,
    /// 仅测试用：启动 N 秒后自动隐藏
    pub autohide_secs: Option<u64>,
    /// 仅测试用：隐藏后 N 秒自动唤醒
    pub autoshow_secs: Option<u64>,
    /// 每 10s 打印一次内存（验收用）
    pub metrics: bool,
}

impl Config {
    pub fn from_env() -> Self {
        // 端口策略：默认 3380（避开 `dsh web` 常用的 3000/3080/3180，
        // 也方便固定端口做隧道转发）。被占就顺序往上找，最后退回系统临时端口。
        // DSH_X_PORT 可以强制指定。
        // 端口优先级：DSH_X_PORT > remote.json 的 port > 3380。
        // 固定端口是隧道转发的前提——frpc 那边写死了「域名 → 本机某端口」，
        // 每次启动换端口会让公网地址时通时不通。
        let remote = crate::host::remote::Remote::load();
        let preferred = crate::support::env::num::<u16>("DSH_X_PORT")
            .or(remote.port)
            .unwrap_or(3380);
        let port = crate::host::port::pick_port(preferred);
        Self {
            port,
            preferred_port: preferred,
            host: crate::support::env::opt("DSH_X_HOST"),
            remote,
            bin: crate::host::bin::explicit_bin(),
            // 界面关掉 1 分钟后进入"非活跃"：页面进程结束，dsh 照跑，远程照通。
            // 设 0 = 关掉即进入；想更保守就调大。
            hibernate_secs: crate::support::env::num("DSH_X_HIBERNATE_SECS").unwrap_or(60),
            health_secs: crate::support::env::num("DSH_X_HEALTH_SECS").unwrap_or(15),
            devtools: crate::support::env::flag("DSH_X_DEVTOOLS"),
            static_mode: crate::support::env::flag("DSH_X_STATIC"),
            data_dir: crate::support::paths::data_dir(),
            autohide_secs: crate::support::env::num("DSH_X_AUTOHIDE_SECS"),
            autoshow_secs: crate::support::env::num("DSH_X_AUTOSHOW_SECS"),
            metrics: crate::support::env::flag("DSH_X_METRICS"),
        }
    }

    /// 拿到单实例锁后再调：先回收本 App 遗留的 dsh（它占着首选端口、且 token
    /// 拿不回来），再重新挑端口，避免端口每次启动往上漂。
    pub fn reclaim_and_repick(&mut self) {
        crate::host::port::reclaim_our_port(self.preferred_port);
        self.port = crate::host::port::pick_port(self.preferred_port);
    }

    pub fn base(&self) -> String {
        // 绑了具体网卡就用它访问，否则回环
        let host = self.host.clone().unwrap_or_else(|| "127.0.0.1".into());
        format!("http://{host}:{}", self.port)
    }
}
