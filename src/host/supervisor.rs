//! supervisor：唯一的启动状态机。
//!
//! 一次 `start()` = 一次完整的启动尝试（Probing → Spawning/Waiting → Ready）。
//! 失败 → 发 `Failed`；UI 点重试 → 再 `start()` 一次。
//! **状态只在 supervisor 线程里推进**，UI 只发命令、只渲染，天然没有竞态
//! （对应参考实现里的 bootGeneration 机制）。
//!
//! 进程组全局唯一（`PGID`），因此"退出时回收"和"深度休眠时停掉"是同一个动作。

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tao::event_loop::EventLoopProxy;

use crate::host::{auth, bin, port, spawn};
use crate::support::errors::{Code, Failure};
use crate::UserEvent;

/// 探测后到 HTTP 就绪的总预算
const READY_BUDGET: Duration = Duration::from_secs(60);
/// 拿到 token URL 前最多等这么久，之后退回不带 token 的 base
const TOKEN_GRACE: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const KILL_GRACE: Duration = Duration::from_millis(1500);

static PGID: AtomicI32 = AtomicI32::new(0);
static QUITTING: AtomicBool = AtomicBool::new(false);

/// 一次启动尝试是否正在跑。`wake`（点 Dock / 托盘）和健康检查都会调
/// `start()`；没有这道闸时，发现 dsh 还没监听就连着 spawn 第二个，两个抢
/// 同一个端口 → `EADDRINUSE` → `webserver`（required）激活失败 → 两个都挂。
/// 2026-12-20 的 `startup failed: 2 required plugins did not activate` 就是它。
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// 现在有启动尝试在跑吗？（给 `wake` 用：只显示加载态，别再拉一次）
pub fn busy() -> bool {
    IN_FLIGHT.load(Ordering::SeqCst)
}

/// 进得去才拿到闸；`Drop` 保证任何返回路径（含 panic 栈展开）都会放开。
struct InFlight;

impl InFlight {
    fn enter() -> Option<Self> {
        IN_FLIGHT
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| InFlight)
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

/// 当前 dsh 进程组 id（0 = 没有我们拉起的 dsh）
pub fn pgid() -> i32 {
    PGID.load(Ordering::SeqCst)
}

/// 启动一次尝试（异步，不阻塞 UI）
pub fn start(
    port: u16,
    base: String,
    bin: Option<String>,
    host: Option<String>,
    remote: crate::host::remote::Remote,
    proxy: EventLoopProxy<UserEvent>,
) {
    // `stop()` 把 QUITTING 置成了 true；不重置的话，run() 的等待循环第一轮就会
    // 判定「正在退出」并把刚拉起的 dsh 杀掉——菜单「重新加载远程配置」重启后
    // App 从此起不来（日志里只有 spawned + stopping 反复出现）。
    QUITTING.store(false, Ordering::SeqCst);
    std::thread::Builder::new()
        .name("supervisor".into())
        .spawn(move || {
            if let Err(f) = run(port, &base, bin.as_deref(), host.as_deref(), &remote, &proxy) {
                if !QUITTING.load(Ordering::SeqCst) {
                    // 重试循环每几秒就会再失败一次。同一条错误不重复渲染，
                    // 否则错误页会一直闪。
                    let key = format!("{}|{}", f.code.as_str(), f.detail);
                    let dup = {
                        let mut c = LAST_ERROR.lock().unwrap();
                        if c.as_deref() == Some(key.as_str()) {
                            true
                        } else {
                            *c = Some(key);
                            false
                        }
                    };
                    if !dup {
                        let _ = proxy.send_event(UserEvent::Failed(f));
                    }
                }
            }
        })
        .expect("spawn supervisor thread");
}

/// 上一次已渲染的错误（code|detail）。每次重试都会新起一个线程，
/// 所以必须用全局变量而不是 thread_local。
static LAST_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn run(
    port: u16,
    base: &str,
    bin: Option<&str>,
    host: Option<&str>,
    remote: &crate::host::remote::Remote,
    proxy: &EventLoopProxy<UserEvent>,
) -> Result<(), Failure> {
    // 同一时刻只允许一次启动尝试：并发的第二个发现端口还没通，会去 spawn
    // 第二个 dsh，两个抢同一个端口。
    let _inflight = match InFlight::enter() {
        Some(g) => g,
        None => {
            eprintln!("[DSH X] 已有一次启动在跑，跳过这次重复的 start()");
            return Ok(());
        }
    };
    // 1. 探测端口
    let first = auth::probe(base);
    status(proxy, format!("probe {base} -> {first:?}"));

    match first {
        auth::Probe::Refused => {}
        auth::Probe::NonHttp => {
            return Err(port_busy(port, remote, "非 HTTP 服务"));
        }
        auth::Probe::Http => {
            // 端口上已经有 HTTP 服务。如果它是别人启动的 dsh，token 只在它启动时
            // 打到 stdout、不落盘，我们拿不到，页面会停在 "Connect to this Host"。
            // 与其把 401 页塞给用户，不如直接说清楚怎么办。
            if auth::needs_auth(base) {
                // 先看是不是上次我们拉起的 dsh 遗留（崩溃/强杀后 setsid 的进程还在）。
                // 是的话认回来杀掉重拉，否则用户会卡在一个永远拿不到 token 的死局里。
                // 「是不是我们的」只看 dsh.pid/dsh.port 记录，不再猜命令行：正常
                // `dsh web` 的 argv 里没有可依赖的标记。
                if !port::reclaim_our_port(port) {
                    return Err(port_busy(port, remote, "另一个 dsh 在跑，token 拿不到"));
                }
            } else {
                // 决策 3：优先复用，不 spawn、不杀进程。靠持久 cookie 免认证。
                status(proxy, "reuse: 端口已有 HTTP 服务，直接复用".into());
                let _ = proxy.send_event(UserEvent::Reusing);
                let _ = proxy.send_event(UserEvent::Navigate(base.to_string()));
                return Ok(());
            }
            status(proxy, "遗留的 dsh 已回收，重新拉起".into());
        }
    }

    // 2. 找 dsh
    let bin: PathBuf = bin::resolve_dsh(bin).ok_or_else(|| {
        Failure::new(Code::NotFound, "PATH / nvm / DSH_X_BIN 都没有可执行的 dsh")
    })?;
    status(proxy, format!("dsh bin: {}", bin.display()));

    // 3. 拉起（独立进程组）
    let mut child: Child = spawn::spawn_dsh(&bin, port, host, remote)
        .map_err(|e| Failure::new(Code::SpawnFailed, format!("{}: {e}", bin.display())))?;
    let pid = child.id() as i32;
    PGID.store(pid, Ordering::SeqCst);
    port::record_owner(pid, port);
    status(proxy, format!("spawned dsh pid={pid} pgid={pid}"));
    let _ = proxy.send_event(UserEvent::Spawning);

    // 4. 接管 stdout（抓 token URL）与 stderr（转发，避免管道满把子进程卡死）
    let (url_tx, url_rx) = mpsc::channel::<String>();
    if let Some(out) = child.stdout.take() {
        std::thread::Builder::new()
            .name("dsh-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(out);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let t = line.trim_end();
                            if !t.is_empty() {
                                eprintln!("[dsh] {t}");
                            }
                            if let Some(url) = auth::extract_token_url(t) {
                                let _ = url_tx.send(url);
                            }
                        }
                    }
                }
            })
            .ok();
    }
    if let Some(err) = child.stderr.take() {
        std::thread::Builder::new()
            .name("dsh-stderr".into())
            .spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    eprintln!("[dsh:err] {line}");
                }
            })
            .ok();
    }

    // 5. 并行等：token URL 优先，其次 HTTP 就绪后宽限 5s 再退回 base
    let started = Instant::now();
    let mut http_ready: Option<Instant> = None;
    loop {
        if QUITTING.load(Ordering::SeqCst) {
            stop();
            return Ok(());
        }
        if let Ok(url) = url_rx.recv_timeout(Duration::from_millis(50)) {
            status(proxy, format!("token url: {}", auth::redact(&url)));
            // 远程访问要用完整 token 链接：落到文件里，菜单「复制远程访问链接」读它。
            // 这条是 dsh 广播的地址，配了 --public-url 时是公网地址——正是手机要的。
            auth::save_url(&url);
            // 窗口本身始终走本机：公网域名在这台机器上可能压根解析不过去
            // （分域解析/家里没绕回来），而 token 对地址无关，换 authority 无害。
            let _ = proxy.send_event(UserEvent::Navigate(auth::localize(&url, base)));
            return Ok(());
        }
        if http_ready.is_none() && auth::probe(base) == auth::Probe::Http {
            http_ready = Some(Instant::now());
            let _ = proxy.send_event(UserEvent::Waiting);
        }
        if let Some(t) = http_ready {
            if t.elapsed() >= TOKEN_GRACE {
                status(proxy, "5s 内没抓到 token URL，退回不带 token 的 base".into());
                let _ = proxy.send_event(UserEvent::Navigate(base.to_string()));
                return Ok(());
            }
        }
        if started.elapsed() > READY_BUDGET {
            stop();
            return Err(Failure::new(Code::Timeout, "60s 内 dsh 未就绪"));
        }
        // 子进程自己死了？
        if let Ok(Some(st)) = child.try_wait() {
            PGID.store(0, Ordering::SeqCst);
            return Err(Failure::new(Code::DshExited, format!("dsh 退出：{st}")));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// 健康巡检：Ready 之后定期探端口，连续 3 次失败才判死（避免抖动误报）
///
/// `base` 必须是实际访问的地址（`Config::base()`），不能写死回环：
/// 远程模式（`DSH_X_HOST=<网卡 IP>`）下 dsh 只绑那张网卡，探 127.0.0.1
/// 必然连不上，45s 后就会误报 unreachable 错误页。
pub fn start_health(base: String, interval: Duration, proxy: EventLoopProxy<UserEvent>) {
    if interval.is_zero() {
        return;
    }
    std::thread::Builder::new()
        .name("health".into())
        .spawn(move || {
            let mut misses = 0;
            loop {
                std::thread::sleep(interval);
                if QUITTING.load(Ordering::SeqCst) {
                    return;
                }
                if auth::probe(&base) == auth::Probe::Http {
                    misses = 0;
                    continue;
                }
                misses += 1;
                if misses >= 3 {
                    let _ = proxy.send_event(UserEvent::Failed(Failure::new(
                        Code::Unreachable,
                        format!("连续 {misses} 次探测失败"),
                    )));
                    return;
                }
            }
        })
        .ok();
}

fn status(proxy: &EventLoopProxy<UserEvent>, s: String) {
    let _ = proxy.send_event(UserEvent::Status(s));
}

/// 端口被占且不能回收：**不换端口**，直接把「谁占着、为什么不能绕开」摆到
/// 错误页上。
///
/// 换端口曾经是默认行为，后果是壳悄悄跑到 3081 而 frpc 仍对着 3080——公网
/// 一直 503，用户完全看不出发生了什么（2026-12-27）。隧道/反代是这个 App 的
/// 主要用法，端口必须是一个确定的数，所以这里只报错。
fn port_busy(port: u16, remote: &crate::host::remote::Remote, what: &str) -> Failure {
    let public = remote
        .public_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty());
    eprintln!(
        "[DSH X] 端口 {port} 被占用（{what}），拒绝换端口：{}",
        public.unwrap_or("未配置公网地址")
    );
    Failure::new(Code::PortBusy, port::busy_detail(port, public))
        .with_title(format!("端口 {port} 被占用，DSH X 不会自己换端口。"))
}

/// 退出时回收：置 QUITTING、杀进程组，**确认组真的没了**才清 pid/端口记录。
///
/// 记录是下次启动唯一的「这是我上次拉起的 dsh」凭证：dsh 优雅退出要几秒，
/// SIGTERM 之后立刻清记录，一旦它没退干净就再也认不回来（下次启动只能顺延
/// 端口，孤儿继续占着，2026-12-27 的 3380/3180 就是这样被占住的）。所以
/// 没确认退出时保留记录，交给下次启动的 `reclaim_our_port`。
pub fn stop() {
    QUITTING.store(true, Ordering::SeqCst);
    if kill_group() {
        port::clear_record();
    } else {
        eprintln!("[DSH X] dsh 进程组未确认退出，保留 pid/端口记录，下次启动回收");
    }
}

/// 只杀进程组，不置 QUITTING——深度休眠用，之后还能再 start。
/// 返回组是否确认消失（SIGKILL 之后还要再等一轮，仍不消失才算失败）。
pub fn kill_group() -> bool {
    let pgid = PGID.swap(0, Ordering::SeqCst);
    if pgid <= 0 {
        return true;
    }
    eprintln!("[DSH X] stopping dsh pgid={pgid}");
    unsafe {
        libc::kill(-pgid, libc::SIGTERM);
    }
    if wait_group_gone(pgid) {
        return true;
    }
    eprintln!("[DSH X] SIGTERM 超时，SIGKILL pgid={pgid}");
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
    wait_group_gone(pgid)
}

/// 等到进程组里没有活进程，或超过 KILL_GRACE。
///
/// 不能只看 `kill(-pgid, 0)`：已经退出但还没被父进程收尸的僵尸也是「存在」，
/// 会让这里永远等不到；用 `ps -g` 列出组内成员，全都成了 `Z` 就算退出。
fn wait_group_gone(pgid: i32) -> bool {
    let deadline = Instant::now() + KILL_GRACE;
    loop {
        if group_gone(pgid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn group_gone(pgid: i32) -> bool {
    let Ok(out) = std::process::Command::new("ps")
        .args(["-o", "stat=", "-g", &pgid.to_string()])
        .output()
    else {
        // ps 不可用时退回只看信号：至少不能把「还活着」误判成「已退出」
        return unsafe { libc::kill(-pgid, 0) } != 0;
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .all(|stat| stat.starts_with('Z'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    /// 「确认退出」的判定：活着的组不能判死；杀掉后即使还没收尸（僵尸）也要判死，
    /// 否则 `stop()` 会永久保留记录、`reclaim_our_port` 永远等不到端口释放。
    #[test]
    fn group_gone_distinguishes_live_from_zombie() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .expect("sleep");
        let pgid = child.id() as i32;
        assert!(!group_gone(pgid), "活着的进程组不能判为已退出");
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
        assert!(wait_group_gone(pgid), "SIGKILL 后应判为已退出");
        let _ = child.wait();
    }
}
