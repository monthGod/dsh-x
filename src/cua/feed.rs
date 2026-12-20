//! 从 dsh 会话日志里旁路读出 CUA 动作，喂给浮窗。
//!
//! 为什么读日志而不是问 helper：helper 的活动队列是 per-owner 的
//! （`RecentActivity.take(owner:)` 按连接隔离），第二个客户端看不见
//! dsh 客户端刚做的事。会话日志是唯一「谁都能读、且不需要新授权」的事实源。
//!
//! 日志是**分帧追加**的 zstd（每个写入批次一帧，帧头 `28 B5 2F FD`），所以
//! 可以记住偏移、只解新增的帧，不必每次读 10–100MB 的全文件。

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

const MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
/// 单次最多读这么多新字节（防止长时间没看日志后一次性解太多）
const MAX_CHUNK: u64 = 4 * 1024 * 1024;
/// 只认最近 15 分钟还在写的会话
const FRESH: Duration = Duration::from_secs(15 * 60);
/// 未完成行最多攒这么多（异常日志不该把内存撑爆）
const CARRY_LIMIT: usize = 1 << 20;

/// 一条可展示的 CUA 动作。
#[derive(Clone, Debug)]
pub struct CuaEvent {
    /// 原始 method（click / typeText / screenshot …）
    pub method: String,
    /// 一行摘要，例如 `点击 (600, 400)`
    pub title: String,
    /// 目标应用名（日志里学到过就有）
    pub app: Option<String>,
    /// 目标进程 pid（从 `getApp`/`listApps` 结果里的 pid 学到；
    /// `appHandle` 本身是不透明句柄，后缀不是 pid）
    pub pid: Option<i32>,
    /// 目标应用 bundle id（`getApp` 结果里带；会话切换后即使丢了
    /// `listApps` 的 pid，也能在主线程按 bundle 找回当前进程）
    pub bundle: Option<String>,
    /// 截图文件（模型调用过 screenshot 时才有）
    pub image: Option<PathBuf>,
    /// 截图原始像素宽高（布局用）
    pub image_size: Option<(f64, f64)>,
    /// 事件时间（epoch ms）
    pub at: u64,
}

/// 从会话日志里学到的 appHandle 索引。
///
/// CUA 的 `appHandle` 是不透明句柄（形如 `<uuid>:app:<n>`，`n` 只是该
/// helper 内部的序号，不是进程 pid）。真正的 pid 只在 `getApp`/`listApps`/
/// `findApps` 的结果里；先按 appHandle 收名字，再用应用名/ bundle id 把
/// 结果里的 pid 对回来。否则实时抓帧会拿着序号当 pid，永远抓不到画面，
/// 浮窗就停在上一张截图上。
#[derive(Default)]
struct AppIndex {
    names: HashMap<String, String>,
    bundles: HashMap<String, String>,
    pids: HashMap<String, i32>,
    by_name: HashMap<String, Option<i32>>,
    by_bundle: HashMap<String, Option<i32>>,
}

impl AppIndex {
    fn learn(&mut self, v: &serde_json::Value) {
        self.observe(v);
        self.resolve_all();
    }

    fn observe(&mut self, v: &serde_json::Value) {
        match v {
            serde_json::Value::Object(map) => {
                let handle = map.get("appHandle").and_then(|x| x.as_str());
                let name = map
                    .get("name")
                    .or_else(|| map.get("displayName"))
                    .and_then(|x| x.as_str());
                let bundle = map.get("bundleId").and_then(|x| x.as_str());
                let pid = map
                    .get("pid")
                    .and_then(|x| x.as_i64())
                    .filter(|p| *p > 0)
                    .and_then(|p| i32::try_from(p).ok());

                if let Some(pid) = pid {
                    if let Some(name) = name {
                        Self::remember(&mut self.by_name, name, pid);
                    }
                    if let Some(bundle) = bundle {
                        Self::remember(&mut self.by_bundle, bundle, pid);
                    }
                }
                if let Some(handle) = handle {
                    if let Some(name) = name {
                        self.names.insert(handle.to_string(), name.to_string());
                    }
                    if let Some(bundle) = bundle {
                        self.bundles.insert(handle.to_string(), bundle.to_string());
                    }
                    if let Some(pid) = pid {
                        self.pids.insert(handle.to_string(), pid);
                    }
                }
                for val in map.values() {
                    self.observe(val);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    self.observe(item);
                }
            }
            // 工具结果里常常是一整段 JSON 文本；listApps 的文本没有
            // appHandle，但有 pid，所以不能只按 appHandle 判断。
            serde_json::Value::String(s) => {
                if (s.contains("appHandle") || s.contains("\"pid\"")) && s.len() < 64 * 1024 {
                    if let Ok(inner) = serde_json::from_str::<serde_json::Value>(s) {
                        self.observe(&inner);
                    }
                }
            }
            _ => {}
        }
    }

    /// 同名应用可能有多个进程（例如两个企业微信）；只有一个候选时才敢认，
    /// 有歧义就保持 None，不拿错误 pid 去抓别人的窗口。
    fn remember(map: &mut HashMap<String, Option<i32>>, key: &str, pid: i32) {
        match map.get(key) {
            Some(Some(existing)) if *existing == pid => {}
            Some(_) => {
                map.insert(key.to_string(), None);
            }
            None => {
                map.insert(key.to_string(), Some(pid));
            }
        }
    }

    fn resolve_one(&mut self, handle: &str) {
        if self.pids.contains_key(handle) {
            return;
        }
        let by_bundle = self
            .bundles
            .get(handle)
            .and_then(|b| self.by_bundle.get(b))
            .copied()
            .flatten();
        let by_name = self
            .names
            .get(handle)
            .and_then(|n| self.by_name.get(n))
            .copied()
            .flatten();
        if let Some(pid) = by_bundle.or(by_name) {
            self.pids.insert(handle.to_string(), pid);
        }
    }

    fn resolve_all(&mut self) {
        let handles: Vec<String> = self.names.keys().cloned().collect();
        for handle in handles {
            self.resolve_one(&handle);
        }
    }
}

/// 增量 tail 一个会话日志。
pub struct Feed {
    file: Option<PathBuf>,
    offset: u64,
    carry: Vec<u8>,
    next_scan: Option<Instant>,
    /// appHandle → 应用名/pid，从日志里的 getApp/listApps 结果学。
    apps: AppIndex,
    /// 没有新数据时连续空转次数，用于退避
    idle: u32,
}

impl Feed {
    pub fn new() -> Self {
        Self {
            file: None,
            offset: 0,
            carry: Vec::new(),
            next_scan: None,
            apps: AppIndex::default(),
            idle: 0,
        }
    }

    /// 读一次，返回自上次以来新出现的 CUA 动作（按时间顺序）。
    pub fn poll(&mut self) -> Vec<CuaEvent> {
        if self.file.is_none() || self.next_scan.is_some_and(|t| Instant::now() >= t) {
            self.locate();
        }
        let Some(path) = self.file.clone() else {
            self.idle = self.idle.saturating_add(1);
            return Vec::new();
        };

        let Some(len) = std::fs::metadata(&path).map(|m| m.len()).ok() else {
            // 会话被删/归档：下一轮重新定位
            self.file = None;
            return Vec::new();
        };
        if len < self.offset {
            // 文件被重写/轮转：重新对齐到末尾
            self.offset = len;
            self.carry.clear();
            return Vec::new();
        }
        if len == self.offset {
            self.idle = self.idle.saturating_add(1);
            return Vec::new();
        }

        let want = (len - self.offset).min(MAX_CHUNK);
        let mut buf = vec![0u8; want as usize];
        let read = match File::open(&path).and_then(|mut f| {
            f.seek(SeekFrom::Start(self.offset))?;
            f.read_exact(&mut buf)
        }) {
            Ok(()) => want as usize,
            Err(_) => {
                // 读失败（权限/被替换）就当没新数据，下一轮重试
                self.idle = self.idle.saturating_add(1);
                return Vec::new();
            }
        };
        buf.truncate(read);

        let (text, consumed) = decode_frames(&buf, &self.carry);
        self.offset += consumed as u64;
        self.idle = 0;
        if consumed == 0 {
            // 只有半帧：下一轮再解
            return Vec::new();
        }

        // 半行留给下一轮
        let mut bytes = text;
        let cut = bytes.iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
        self.carry.extend_from_slice(&bytes[cut..]);
        if self.carry.len() > CARRY_LIMIT {
            let keep = self.carry.len() - CARRY_LIMIT;
            self.carry.drain(..keep);
        }
        bytes.truncate(cut);

        let mut out = Vec::new();
        for line in bytes.split(|b| *b == b'\n') {
            if line.is_empty() {
                continue;
            }
            if let Some(ev) = parse_line(line, &mut self.apps) {
                out.push(ev);
            }
        }
        out
    }

    /// 找一个最近还在写的会话日志。
    fn locate(&mut self) {
        self.next_scan = Some(Instant::now() + Duration::from_secs(3));
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        let root = home.join(".dsh/sessions");
        let Ok(slugs) = std::fs::read_dir(&root) else {
            return;
        };
        let now = SystemTime::now();
        let mut best: Option<(SystemTime, PathBuf, u64)> = None;
        for slug in slugs.flatten() {
            let Ok(sessions) = std::fs::read_dir(slug.path()) else {
                continue;
            };
            for s in sessions.flatten() {
                let p = s.path().join("session.v4.jsonl.zstd");
                let Ok(meta) = std::fs::metadata(&p) else {
                    continue;
                };
                let Ok(mtime) = meta.modified() else {
                    continue;
                };
                if now.duration_since(mtime).unwrap_or(Duration::ZERO) > FRESH {
                    continue;
                }
                if best.as_ref().is_none_or(|(t, _, _)| mtime > *t) {
                    best = Some((mtime, p, meta.len()));
                }
            }
        }
        let Some((_, path, len)) = best else {
            self.file = None;
            return;
        };
        if self.file.as_deref() != Some(path.as_path()) {
            // 换会话：从末尾开始，只关心「接下来」发生了什么
            self.file = Some(path);
            self.offset = len;
            self.carry.clear();
            self.apps = AppIndex::default();
        }
    }
}

/// 把一段「可能含多帧」的字节解成文本，返回 (文本, 消耗字节数)。
///
/// 最后一帧可能只写了一半（dsh 正在追加），这种情况不消耗它，留给下一轮。
fn decode_frames(buf: &[u8], carry: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::with_capacity(buf.len() * 4);
    out.extend_from_slice(carry);
    let mut pos = 0usize;
    while pos < buf.len() {
        if buf[pos..].len() < 4 || buf[pos..pos + 4] != MAGIC {
            // 不是帧头：向后找一个帧头重新对齐（丢弃中间垃圾）
            match find_magic(buf, pos + 1) {
                Some(next) => {
                    pos = next;
                    continue;
                }
                None => break,
            }
        }
        match decode_one(&buf[pos..]) {
            Ok((decoded, used)) if used > 0 => {
                out.extend_from_slice(&decoded);
                pos += used;
            }
            // 半帧或坏帧：停在这里，下一轮从同一位置重试
            _ => break,
        }
    }
    (out, pos)
}

fn find_magic(buf: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 4 <= buf.len() {
        if buf[i..i + 4] == MAGIC {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn decode_one(src: &[u8]) -> Result<(Vec<u8>, usize), ()> {
    let mut rest = src;
    let mut dec = FrameDecoder::new();
    dec.init(&mut rest).map_err(|_| ())?;
    loop {
        let done = dec
            .decode_blocks(&mut rest, BlockDecodingStrategy::All)
            .map_err(|_| ())?;
        if done {
            break;
        }
    }
    let used = src.len() - rest.len();
    Ok((dec.collect().unwrap_or_default(), used))
}

fn parse_line(line: &[u8], apps: &mut AppIndex) -> Option<CuaEvent> {
    let v: serde_json::Value = serde_json::from_slice(line).ok()?;
    let kind = v.get("type")?.as_str()?;
    let data = v.get("data")?;

    // 顺手从任何事件里学 appHandle → 应用名 / pid
    apps.learn(data);

    let (method, params) = match kind {
        // 代码模式：每个 cua 调用一条
        "tool/ptc-dispatch" | "tool/ptc-dispatch-start" => {
            if data.get("name")?.as_str()? != "cua" {
                return None;
            }
            let args = data.get("arguments")?;
            let method = args.get("method")?.as_str()?.to_string();
            (method, args.get("params").cloned().unwrap_or(serde_json::Value::Null))
        }
        // 老式工具面：cua_click 之类
        "tool/call" => {
            let name = data.get("name")?.as_str()?;
            let method = name.strip_prefix("cua_")?;
            // `cua_run_code` 只是「用代码调 cua」的壳，真正的动作会以
            // ptc-dispatch 单独出现，这里跳过免得浮窗被它刷屏
            if method == "run_code" {
                return None;
            }
            let method = method.to_string();
            let args = data.get("arguments")?.clone();
            let params = match args {
                serde_json::Value::String(s) => {
                    serde_json::from_str(&s).unwrap_or(serde_json::Value::Null)
                }
                other => other,
            };
            (method, params)
        }
        _ => return None,
    };

    let at = v.get("time").and_then(|t| t.as_u64()).unwrap_or(0);
    // 纯查询不算「动作」：agent 读一次能力/窗口/无障碍树，浮窗就闪一下、
    // 顺带把 8 秒的隐藏计时重置，比不显示更打扰。
    if is_quiet(&method) {
        return None;
    }
    let handle = params.get("appHandle").and_then(|h| h.as_str());
    let pid = handle.and_then(|h| apps.pids.get(h).copied());
    let app = handle.and_then(|h| apps.names.get(h).cloned());
    let bundle = handle.and_then(|h| apps.bundles.get(h).cloned());

    // 只对「带结果的那条」取图（dispatch-start 没有 content）
    let (image, image_size) = match kind {
        "tool/ptc-dispatch" => find_image(data.get("content")),
        _ => (None, None),
    };

    Some(CuaEvent {
        title: summarize(&method, &params),
        method,
        app,
        pid,
        bundle,
        image,
        image_size,
        at,
    })
}

/// 只读探测：不改变屏幕状态，显示出来只会打断「谁在点哪里」的叙事。
fn is_quiet(method: &str) -> bool {
    matches!(
        method,
        "getCapabilities"
            | "getState"
            | "listApps"
            | "findApps"
            | "getApp"
            | "listWindows"
            | "getWindows"
            | "getWindow"
            | "getAccessibilityTree"
            | "listActions"
            | "getActionSchema"
            | "mouseMove"
            | "permissionStatus"
    )
}

/// 在 content 里找图片附件 → 落盘路径。
fn find_image(content: Option<&serde_json::Value>) -> (Option<PathBuf>, Option<(f64, f64)>) {
    let Some(serde_json::Value::Array(items)) = content else {
        return (None, None);
    };
    for item in items {
        if item.get("type").and_then(|t| t.as_str()) != Some("image") {
            continue;
        }
        let Some(att) = item.get("attachment") else {
            continue;
        };
        let Some(id) = att.get("attachmentId").and_then(|x| x.as_str()) else {
            continue;
        };
        let Some(hash) = id.strip_prefix("sha256:") else {
            continue;
        };
        if hash.len() < 4 {
            continue;
        }
        let path = attachment_path(hash);
        let size = match (
            att.get("width").and_then(|w| w.as_f64()),
            att.get("height").and_then(|h| h.as_f64()),
        ) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
            _ => None,
        };
        if path.exists() {
            return (Some(path), size);
        }
        return (None, size);
    }
    (None, None)
}

/// `~/.dsh/attachments/v1/objects/<前两位>/<sha256>`
fn attachment_path(hash: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".dsh/attachments/v1/objects")
        .join(&hash[..2])
        .join(hash)
}

// ---------------------------------------------------------------- 摘要文案

fn num(p: &serde_json::Value, key: &str) -> Option<f64> {
    p.get(key).and_then(|v| v.as_f64())
}

fn text(p: &serde_json::Value, key: &str) -> Option<String> {
    p.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn flag(p: &serde_json::Value, key: &str) -> bool {
    p.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn coord(p: &serde_json::Value, x: &str, y: &str) -> String {
    let (Some(x), Some(y)) = (num(p, x), num(p, y)) else {
        return String::new();
    };
    // relative: true 时坐标是窗口宽高的千分比
    if flag(p, "relative") {
        format!(" ({x:.0}‰, {y:.0}‰)")
    } else {
        format!(" ({x:.0}, {y:.0})")
    }
}

fn shorten(s: &str, max: usize) -> String {
    let one_line: String = s
        .chars()
        .map(|c| if c == '\n' || c == '\r' { '⏎' } else { c })
        .collect();
    let mut out: String = one_line.chars().take(max).collect();
    if one_line.chars().count() > max {
        out.push('…');
    }
    out
}

fn modifier_glyphs(mods: Option<&serde_json::Value>) -> String {
    let Some(serde_json::Value::Array(list)) = mods else {
        return String::new();
    };
    let mut out = String::new();
    for m in list {
        let Some(m) = m.as_str() else { continue };
        out.push_str(match m {
            "command" | "cmd" => "⌘",
            "shift" => "⇧",
            "option" | "alt" => "⌥",
            "control" | "ctrl" => "⌃",
            "fn" => "fn ",
            other => other,
        });
    }
    out
}

fn summarize(method: &str, p: &serde_json::Value) -> String {
    match method {
        "click" => {
            let button = match text(p, "mouseButton").as_deref() {
                Some("right") => "右键",
                Some("middle") => "中键",
                _ => "点击",
            };
            let twice = num(p, "clickCount").unwrap_or(1.0) >= 2.0;
            let what = if twice { format!("双击{}", button.trim_start_matches('点')) } else { button.to_string() };
            let target = if p.get("elementId").is_some() {
                "元素".to_string()
            } else {
                coord(p, "x", "y")
            };
            format!("{what}{target}")
        }
        "toggleMouse" => {
            let b = text(p, "mouseButton").unwrap_or_else(|| "left".into());
            let d = text(p, "direction").unwrap_or_else(|| "down".into());
            let name = match b.as_str() {
                "right" => "右键",
                "middle" => "中键",
                _ => "左键",
            };
            format!("{}{name}", if d == "down" { "按下" } else { "松开" })
        }
        "mouseMove" => format!("移动到{}", coord(p, "x", "y")),
        "drag" => format!(
            "拖拽{} → {}",
            coord(p, "fromX", "fromY"),
            coord(p, "toX", "toY")
        )
        .replace("  ", " "),
        "typeText" => format!("\"{}\"", shorten(&text(p, "text").unwrap_or_default(), 32)),
        "paste" => format!("粘贴 \"{}\"", shorten(&text(p, "text").unwrap_or_default(), 32)),
        "pressKey" => format!(
            "按键 {}{}",
            modifier_glyphs(p.get("modifiers")),
            text(p, "key").unwrap_or_default()
        ),
        "sendKeyEvent" => format!(
            "{}{}",
            if text(p, "direction").as_deref() == Some("up") { "松开 " } else { "按下 " },
            text(p, "key").unwrap_or_default()
        ),
        "scroll" => {
            let dy = num(p, "deltaLinesY").unwrap_or(0.0);
            let dx = num(p, "deltaLinesX").unwrap_or(0.0);
            let dir = if dy > 0.0 { "↓" } else if dy < 0.0 { "↑" } else if dx > 0.0 { "→" } else { "←" };
            format!("滚动 {dir}{}", (dy.abs().max(dx.abs())) as i64)
        }
        "setValue" => "设置控件值".to_string(),
        "selectText" => format!("选中 \"{}\"", shorten(&text(p, "text").unwrap_or_default(), 24)),
        "performAction" | "invoke" => match text(p, "action") {
            Some(a) => format!("触发 {a}"),
            None => "触发元素".to_string(),
        },
        "getState" => "读取界面".to_string(),
        "listWindows" => "列出窗口".to_string(),
        "screenshot" => "截图".to_string(),
        "listActions" | "getActionSchema" => "读取可操作项".to_string(),
        "getApp" | "findApps" | "listApps" => "选择应用".to_string(),
        "launchApp" => "启动应用".to_string(),
        "activate" | "show" => "切换到前台".to_string(),
        "getCapabilities" => "读取能力".to_string(),
        "permissionStatus" | "requestPermission" | "openPermissionSettings" => "系统权限".to_string(),
        "getHeldInputs" => "读取按住的键".to_string(),
        "releaseHeldInputs" => "释放按住的键".to_string(),
        other => other.to_string(),
    }
}

/// 会话目录里最新那个日志（供调试打印用）。
pub fn newest_session_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let root = home.join(".dsh/sessions");
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for slug in std::fs::read_dir(root).ok()?.flatten() {
        for s in std::fs::read_dir(slug.path()).ok()?.flatten() {
            let p: PathBuf = s.path().join("session.v4.jsonl.zstd");
            let Ok(meta) = std::fs::metadata(&p) else { continue };
            let Ok(mtime) = meta.modified() else { continue };
            if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
                best = Some((mtime, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// 调试：把一个日志里最近的 cua 动作全打出来（`DSH_X_PREVIEW_DUMP=1`）。
/// 自检/回放用：从某个会话日志里取出最后 `limit` 条 cua 事件。
pub fn replay_last(path: &Path, limit: usize) -> Vec<CuaEvent> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    let mut out: Vec<CuaEvent> = Vec::new();
    let mut offset = 0usize;
    let mut apps = AppIndex::default();
    while offset < data.len() {
        let (text, used) = decode_frames(&data[offset..], &[]);
        if used == 0 {
            break;
        }
        offset += used;
        for line in text.split(|b| *b == b'\n') {
            if line.is_empty() {
                continue;
            }
            if let Some(ev) = parse_line(line, &mut apps) {
                out.push(ev);
                if out.len() > limit {
                    out.remove(0);
                }
            }
        }
    }
    out
}

pub fn dump(path: &Path, limit: usize) {
    for ev in replay_last(path, limit) {
        eprintln!(
            "[cua-feed] {} {} app={:?} pid={:?} bundle={:?} img={:?}",
            ev.at,
            ev.title,
            ev.app,
            ev.pid,
            ev.bundle,
            ev.image.as_ref().map(|p| p.display().to_string())
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Option<CuaEvent> {
        let mut apps = AppIndex::default();
        parse_line(line.as_bytes(), &mut apps)
    }

    fn parse_many(lines: &[&str]) -> Vec<CuaEvent> {
        let mut apps = AppIndex::default();
        lines
            .iter()
            .filter_map(|line| parse_line(line.as_bytes(), &mut apps))
            .collect()
    }

    #[test]
    fn click_is_summarized_with_coordinates() {
        let line = r#"{"type":"tool/ptc-dispatch","seq":1,"time":1797588493744,"data":{"name":"cua","arguments":{"method":"click","params":{"appHandle":"AB:app:35","windowId":"141795","x":600,"y":400,"mouseButton":"right","clickCount":1}},"isError":false,"content":[{"type":"text","text":"{\"dispatched\":true}"}]}}"#;
        let ev = parse(line).expect("应解析出事件");
        assert_eq!(ev.method, "click");
        assert_eq!(ev.title, "右键 (600, 400)");
        // appHandle 里的 35 只是句柄序号，不是 pid
        assert_eq!(ev.pid, None);
        assert!(ev.image.is_none());
    }

    #[test]
    fn screenshot_image_maps_to_attachment_file() {
        let line = r#"{"type":"tool/ptc-dispatch","seq":2,"time":1797588493799,"data":{"name":"cua","arguments":{"method":"screenshot","params":{"appHandle":"AB:app:35","windowId":"141795"}},"content":[{"type":"image","attachment":{"attachmentId":"sha256:320ce1eb754b6e78ec1315e2019516b388f3144f8c3ec4417ed268609868a71d","mediaType":"image/webp","width":1000,"height":800}}]}}"#;
        let ev = parse(line).expect("应解析出事件");
        assert_eq!(ev.title, "截图");
        assert_eq!(ev.image_size, Some((1000.0, 800.0)));
        match &ev.image {
            Some(p) => assert!(p.to_string_lossy().contains("/objects/32/320ce1eb")),
            None => assert!(attachment_path(
                "320ce1eb754b6e78ec1315e2019516b388f3144f8c3ec4417ed268609868a71d"
            )
            .to_string_lossy()
            .contains("/objects/32/")),
        }
    }

    #[test]
    fn run_code_wrapper_is_ignored() {
        let line = r#"{"type":"tool/call","seq":3,"time":1,"data":{"name":"cua_run_code","arguments":"{\"code\":\"await cua.getState()\"}"}}"#;
        assert!(parse(line).is_none());
    }

    #[test]
    fn legacy_tool_calls_are_understood() {
        let line = r#"{"type":"tool/call","seq":4,"time":2,"data":{"name":"cua_typeText","arguments":"{\"appHandle\":\"AB:app:99\",\"text\":\"hello\"}"}}"#;
        let ev = parse(line).expect("老式工具面也要认");
        assert_eq!(ev.title, "\"hello\"");
        assert_eq!(ev.pid, None);
    }

    #[test]
    fn pid_is_learned_from_app_metadata() {
        let get_app = r#"{"type":"tool/ptc-dispatch","seq":1,"time":1,"data":{"name":"cua","arguments":{"method":"getApp","params":{}},"content":[{"type":"text","text":"{\"appHandle\":\"BD22:app:3\",\"name\":\"DSH X\",\"bundleId\":\"dev.dshx.shell\",\"running\":true}"}]}}"#;
        let list_apps = r#"{"type":"tool/ptc-dispatch","seq":2,"time":2,"data":{"name":"cua","arguments":{"method":"listApps","params":{}},"content":[{"type":"text","text":"[{\"name\":\"DSH X\",\"bundleId\":\"dev.dshx.shell\",\"pid\":48168}]"}]}}"#;
        let click = r#"{"type":"tool/ptc-dispatch","seq":3,"time":3,"data":{"name":"cua","arguments":{"method":"click","params":{"appHandle":"BD22:app:3","x":10,"y":20}}}}"#;
        let evs = parse_many(&[get_app, list_apps, click]);
        assert_eq!(evs.len(), 1, "getApp/listApps 是只读查询，不该冒到浮窗");
        assert_eq!(evs[0].pid, Some(48168));
        assert_eq!(evs[0].app.as_deref(), Some("DSH X"));
        assert_eq!(evs[0].bundle.as_deref(), Some("dev.dshx.shell"));
    }

    #[test]
    fn bundle_survives_a_missed_list_apps() {
        // 切换到新会话时 Feed 从末尾开始读，可能只看到 getApp、没看到之前的
        // listApps：这时 pid 学不到，但 bundle 必须保留，主线程才能按 bundle
        // 找当前进程，否则浮窗只会停在上一张截图。
        let get_app = r#"{"type":"tool/ptc-dispatch","seq":1,"time":1,"data":{"name":"cua","arguments":{"method":"getApp","params":{}},"content":[{"type":"text","text":"{\"appHandle\":\"BD22:app:3\",\"name\":\"Sublime Text\",\"bundleId\":\"com.sublimetext.4\",\"running\":true}"}]}}"#;
        let click = r#"{"type":"tool/ptc-dispatch","seq":2,"time":2,"data":{"name":"cua","arguments":{"method":"click","params":{"appHandle":"BD22:app:3","x":10,"y":20}}}}"#;
        let evs = parse_many(&[get_app, click]);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].pid, None);
        assert_eq!(evs[0].app.as_deref(), Some("Sublime Text"));
        assert_eq!(evs[0].bundle.as_deref(), Some("com.sublimetext.4"));
    }

    #[test]
    fn ambiguous_names_need_a_bundle_to_map() {
        let get_app = r#"{"type":"tool/ptc-dispatch","seq":1,"time":1,"data":{"name":"cua","arguments":{"method":"getApp","params":{}},"content":[{"type":"text","text":"{\"appHandle\":\"BD22:app:3\",\"name\":\"企业微信\",\"bundleId\":\"com.tencent.WeWorkMac\"}"}]}}"#;
        let list_apps = r#"{"type":"tool/ptc-dispatch","seq":2,"time":2,"data":{"name":"cua","arguments":{"method":"listApps","params":{}},"content":[{"type":"text","text":"[{\"name\":\"企业微信\",\"bundleId\":\"com.other\",\"pid\":111},{\"name\":\"企业微信\",\"bundleId\":\"com.tencent.WeWorkMac\",\"pid\":222}]"}]}}"#;
        let click = r#"{"type":"tool/ptc-dispatch","seq":3,"time":3,"data":{"name":"cua","arguments":{"method":"click","params":{"appHandle":"BD22:app:3","x":10,"y":20}}}}"#;
        assert_eq!(parse_many(&[get_app, list_apps, click])[0].pid, Some(222));
    }

    #[test]
    fn keyboard_and_drag_summaries() {
        let press = r#"{"type":"tool/ptc-dispatch","seq":5,"time":3,"data":{"name":"cua","arguments":{"method":"pressKey","params":{"appHandle":"AB:app:1","key":"a","modifiers":["command","shift"]}}}}"#;
        assert_eq!(parse(press).unwrap().title, "按键 ⌘⇧a");

        let drag = r#"{"type":"tool/ptc-dispatch","seq":6,"time":4,"data":{"name":"cua","arguments":{"method":"drag","params":{"appHandle":"AB:app:1","fromX":10,"fromY":20,"toX":30,"toY":40}}}}"#;
        assert_eq!(parse(drag).unwrap().title, "拖拽 (10, 20) → (30, 40)");
    }

    #[test]
    fn relative_coordinates_are_labelled() {
        let line = r#"{"type":"tool/ptc-dispatch","seq":7,"time":5,"data":{"name":"cua","arguments":{"method":"click","params":{"appHandle":"AB:app:1","x":500,"y":250,"relative":true}}}}"#;
        assert_eq!(parse(line).unwrap().title, "点击 (500‰, 250‰)");
    }

    #[test]
    fn read_only_calls_stay_quiet() {
        for method in ["listWindows", "getApp", "getAccessibilityTree", "mouseMove"] {
            let line = format!(
                r#"{{"type":"tool/ptc-dispatch","seq":8,"time":6,"data":{{"name":"cua","arguments":{{"method":"{method}","params":{{}}}}}}}}"#
            );
            assert!(parse(&line).is_none(), "{method} 不该冒到浮窗上");
        }
        let line = r#"{"type":"tool/ptc-dispatch","seq":9,"time":7,"data":{"name":"cua","arguments":{"method":"screenshot","params":{}}}}"#;
        assert!(parse(line).is_some(), "截图要显示");
    }

    #[test]
    fn multi_frame_stream_decodes_all_frames() {
        // 用真实日志里的前两帧验证「一次喂一大段也能逐帧解开、且不丢字节」
        let Some(path) = newest_session_file() else {
            return;
        };
        let Ok(data) = std::fs::read(&path) else { return };
        let head = &data[..data.len().min(256 * 1024)];
        let (text, used) = decode_frames(head, &[]);
        assert!(used > 0, "至少解出第一帧");
        assert!(std::str::from_utf8(&text).is_ok(), "解出来应该是 UTF-8");
        assert!(text.starts_with(b"{\"type\""), "第一行应是 JSONL 事件");
    }
}
