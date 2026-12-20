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
        let preferred = std::env::var("DSH_X_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3380);
        let port = pick_port(preferred);
        Self {
            port,
            preferred_port: preferred,
            host: std::env::var("DSH_X_HOST").ok().filter(|s| !s.is_empty()),
            bin: std::env::var("DSH_X_BIN").ok().filter(|s| !s.is_empty()),
            // 界面关掉 1 分钟后进入"非活跃"：页面进程结束，dsh 照跑，远程照通。
            // 设 0 = 关掉即进入；想更保守就调大。
            hibernate_secs: env_u64("DSH_X_HIBERNATE_SECS").unwrap_or(60),
            health_secs: env_u64("DSH_X_HEALTH_SECS").unwrap_or(15),
            devtools: std::env::var("DSH_X_DEVTOOLS").is_ok(),
            static_mode: std::env::var("DSH_X_STATIC").is_ok(),
            data_dir: data_dir(),
            autohide_secs: env_u64("DSH_X_AUTOHIDE_SECS"),
            autoshow_secs: env_u64("DSH_X_AUTOSHOW_SECS"),
            metrics: std::env::var("DSH_X_METRICS").is_ok(),
        }
    }

    /// 拿到单实例锁后再调：先回收本 App 遗留的 dsh（它占着首选端口、且 token
    /// 拿不回来），再重新挑端口，避免端口每次启动往上漂。
    pub fn reclaim_and_repick(&mut self) {
        crate::runtime::dsh::reclaim_our_port(self.preferred_port);
        self.port = pick_port(self.preferred_port);
    }

    pub fn base(&self) -> String {
        // 绑了具体网卡就用它访问，否则回环
        let host = self.host.clone().unwrap_or_else(|| "127.0.0.1".into());
        format!("http://{host}:{}", self.port)
    }
}

/// 找一个空闲端口：优先用期望值，被占就顺序往上找，最后退回系统分配的临时端口。
fn pick_port(preferred: u16) -> u16 {
    if is_free(preferred) {
        return preferred;
    }
    let last = preferred.saturating_add(40);
    for p in preferred.saturating_add(1)..=last {
        if is_free(p) {
            eprintln!("[dsh-x] 端口 {preferred} 已被占用，改用 {p}");
            return p;
        }
    }
    let p = ephemeral_port();
    eprintln!("[dsh-x] 端口 {preferred}~{last} 都不可用，改用临时端口 {p}");
    p
}

fn is_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn ephemeral_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(3180)
}

pub fn env_u64(k: &str) -> Option<u64> {
    std::env::var(k).ok().and_then(|v| v.parse().ok())
}

/// ~/Library/Application Support/dsh-x
fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/dsh-x")
}
