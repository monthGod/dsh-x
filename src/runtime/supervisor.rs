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

use crate::runtime::dsh;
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
    proxy: EventLoopProxy<UserEvent>,
) {
    std::thread::Builder::new()
        .name("supervisor".into())
        .spawn(move || {
            if let Err(f) = run(port, &base, bin.as_deref(), host.as_deref(), &proxy) {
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
    proxy: &EventLoopProxy<UserEvent>,
) -> Result<(), Failure> {
    // 同一时刻只允许一次启动尝试：并发的第二个发现端口还没通，会去 spawn
    // 第二个 dsh，两个抢同一个端口。
    let _inflight = match InFlight::enter() {
        Some(g) => g,
        None => {
            eprintln!("[dsh-x] 已有一次启动在跑，跳过这次重复的 start()");
            return Ok(());
        }
    };
    // 1. 探测端口
    let first = dsh::probe(base);
    status(proxy, format!("probe {base} -> {first:?}"));

    match first {
        dsh::Probe::Refused => {}
        dsh::Probe::NonHttp => {
            return Err(Failure::new(
                Code::PortBusyNonHttp,
                format!("{base} 被非 HTTP 服务占用"),
            ))
        }
        dsh::Probe::Http => {
            // 端口上已经有 HTTP 服务。如果它是别人启动的 dsh，token 只在它启动时
            // 打到 stdout、不落盘，我们拿不到，页面会停在 "Connect to this Host"。
            // 与其把 401 页塞给用户，不如直接说清楚怎么办。
            if dsh::needs_auth(base) {
                // 先看是不是上次我们拉起的 dsh 遗留（崩溃/强杀后 setsid 的进程还在）。
                // 是的话认回来杀掉重拉，否则用户会卡在一个永远拿不到 token 的死局里。
                // 认「端口上正在跑的是不是本 App 的 dsh」，而不是信 pidfile：
                // pidfile 在强杀 / 退出竞态里会指到早就没了的 pid，于是每次都
                // 卡成 auth_required，还把这个能认回来的 dsh 留成孤儿。
                let reclaimed = match dsh::our_dsh_on_port(port) {
                    Some(pid) => {
                        status(proxy, format!("回收本 App 遗留的 dsh pid={pid}"));
                        dsh::kill_group(pid);
                        // SIGTERM 之后等它真的放开端口；还不放就 SIGKILL
                        let deadline = Instant::now() + Duration::from_secs(10);
                        loop {
                            if dsh::probe(base) == dsh::Probe::Refused {
                                break;
                            }
                            if Instant::now() >= deadline {
                                status(proxy, format!("pid={pid} 不退，SIGKILL"));
                                unsafe {
                                    libc::kill(-pid, libc::SIGKILL);
                                }
                                std::thread::sleep(Duration::from_millis(400));
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(200));
                        }
                        dsh::remove_pidfile();
                        dsh::probe(base) == dsh::Probe::Refused
                    }
                    None => false,
                };
                if !reclaimed {
                    return Err(Failure::new(
                        Code::AuthRequired,
                        format!(
                            "{base} 上有另一个 dsh 在跑，它的访问 token 无法获取。\n\
                             请先结束它（dsh-x 要自己拉起才能拿到 token），再点重试。"
                        ),
                    ));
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
    let bin: PathBuf = dsh::resolve_dsh(bin).ok_or_else(|| {
        Failure::new(Code::NotFound, "PATH / nvm / DSH_X_BIN 都没有可执行的 dsh")
    })?;
    status(proxy, format!("dsh bin: {}", bin.display()));

    // 3. 拉起（独立进程组）
    let mut child: Child = dsh::spawn_dsh(&bin, port, host)
        .map_err(|e| Failure::new(Code::SpawnFailed, format!("{}: {e}", bin.display())))?;
    let pid = child.id() as i32;
    PGID.store(pid, Ordering::SeqCst);
    dsh::write_pidfile(pid, port);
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
                            if let Some(url) = dsh::extract_token_url(t) {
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
            status(proxy, format!("token url: {}", dsh::redact(&url)));
            // 远程访问要用完整 token 链接：落到文件里，菜单「复制远程访问链接」读它
            dsh::save_url(&url);
            let _ = proxy.send_event(UserEvent::Navigate(url));
            return Ok(());
        }
        if http_ready.is_none() && dsh::probe(base) == dsh::Probe::Http {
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
pub fn start_health(port: u16, interval: Duration, proxy: EventLoopProxy<UserEvent>) {
    if interval.is_zero() {
        return;
    }
    let base = format!("http://127.0.0.1:{port}");
    std::thread::Builder::new()
        .name("health".into())
        .spawn(move || {
            let mut misses = 0;
            loop {
                std::thread::sleep(interval);
                if QUITTING.load(Ordering::SeqCst) {
                    return;
                }
                if dsh::probe(&base) == dsh::Probe::Http {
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

/// 退出时回收：置 QUITTING 并杀掉进程组
pub fn stop() {
    QUITTING.store(true, Ordering::SeqCst);
    kill_group();
    // 正常退出就把 pidfile 清掉，免得下次启动误判成"遗留进程"
    dsh::remove_pidfile();
}

/// 只杀进程组，不置 QUITTING——深度休眠用，之后还能再 start
pub fn kill_group() {
    let pgid = PGID.swap(0, Ordering::SeqCst);
    if pgid <= 0 {
        return;
    }
    eprintln!("[dsh-x] stopping dsh pgid={pgid}");
    unsafe {
        libc::kill(-pgid, libc::SIGTERM);
    }
    let deadline = Instant::now() + KILL_GRACE;
    while Instant::now() < deadline {
        if unsafe { libc::kill(-pgid, 0) } != 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!("[dsh-x] SIGTERM 超时，SIGKILL pgid={pgid}");
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
}
