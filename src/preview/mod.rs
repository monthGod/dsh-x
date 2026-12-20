//! CUA 操作预览：贴在 DSH X 主窗口左上角的一块「画面」。
//!
//! 关键取舍——**用子视图，不用第二个窗口**。实测在主窗口上再开一个 360×240 的
//! NSPanel（无论是否带毛玻璃、是否半透明、是否 join all spaces、轮询快慢），
//! 进程 RSS 都会从 ~100MB 涨到 ~170MB；只创建不显示则是 0 增长。所以这里把
//! 浮窗做成主窗口 `contentView` 里的一个子视图：不新增窗口，WindowServer 不用
//! 额外合成缓冲，内存几乎为零。代价是不能拖出主窗口范围（拖拽会夹在窗口内）。
//!
//! 交互全部靠 AppKit 事件（`mouseDown/Dragged/Up` + tracking area），**没有任何
//! 定时器**：不操作时不唤醒 CPU，也不做无谓重绘。

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{define_class, msg_send, AnyThread, MainThreadOnly, MainThreadMarker};
use objc2_app_kit::{
    NSAccessibility, NSBezierPath, NSColor, NSCompositingOperation, NSDeviceRGBColorSpace, NSEvent,
    NSGraphicsContext, NSFont, NSImage, NSShadow, NSTextField, NSImageView, NSBitmapImageRep, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindow, NSWindowOrderingMode,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use crate::cua::feed::CuaEvent;

/// 预览框尺寸（16:10，够看清 agent 点了哪）。
pub const W: f64 = 360.0;
pub const H: f64 = 240.0;
/// 距主窗口左上角的内缩。
const INSET_X: f64 = 12.0;
/// 顶部要避开红绿灯。
const INSET_TOP: f64 = 56.0;
/// 关闭按钮边长与内缩。
const CLOSE: f64 = 20.0;
const CLOSE_PAD: f64 = 8.0;
/// 位图按 2x 落位，Retina 上仍然清晰。
const IMG_SCALE: f64 = 2.0;

/// 视图状态放 thread_local：AppKit 回调拿不到 Rust 的 `&mut Preview`，
/// 而这些都是主线程上的一次性状态。
#[derive(Default)]
struct BoxState {
    start_mouse: (f64, f64),
    start_origin: (f64, f64),
    dragging: bool,
    /// 用户点过 ×：本次运行不再自动弹
    closed: bool,
    /// 关掉浮窗时正在看的 pid：同一个应用不再自动弹，换应用才重新出现
    closed_pid: Option<i32>,
    /// 当前在抓的 pid（BoxState 里也留一份，鼠标回调里拿得到）
    live_pid: Option<i32>,
    /// 最近一次收到 CUA 事件的时间：隔了很久又有事件 = 新的一次操作
    last_seen: Option<std::time::Instant>,
    /// 用户拖过之后的左上角；`None` 表示还没拖过，用默认贴角
    pos: Option<(f64, f64)>,
    /// 鼠标是否在浮窗上（× 与它的底只在 hover 时画）
    hovered: bool,
    /// 正在看的应用名（底部条上显示）
    target: Option<String>,
    /// 上一帧的框尺寸：尺寸变了按「中心不动」挪，别让浮窗往左上跑
    last_size: Option<(f64, f64)>,
    close_view: Option<Retained<NSImageView>>,
    /// 底部名字胶囊上的字（hover 时和 × 一起显隐）
    label_view: Option<Retained<NSTextField>>,
    box_view: Option<Retained<PreviewBox>>,
    /// 当前要画的帧；由 `Preview` 写、`drawRect:` 读
    image: Option<Retained<NSImage>>,
}

thread_local! {
    static STATE: RefCell<BoxState> = RefCell::new(BoxState::default());
}

define_class!(
    // SAFETY: NSView 没有子类化约束；本类不实现 Drop。
    //
    // 父类用 NSView 而不是 NSBox：NSBox 会按 contentView + 边距自己排版，子视图
    // 被塞进偏移的小区域（画面缩在左下角就是这么来的）。自己画圆角底更可控。
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DshxPreviewBox"]
    struct PreviewBox;

    unsafe impl NSObjectProtocol for PreviewBox {}

    impl PreviewBox {
        /// 圆角深色底 + 画面 + 底部名字胶囊：全自己画，一层搞定。
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, 18.0, 18.0);

            // 先裁到圆角里再画：不然画面是方的，四个角会把圆角盖掉。
            if let Some(ctx) = NSGraphicsContext::currentContext() {
                ctx.saveGraphicsState();
            }
            path.addClip();
            NSColor::colorWithSRGBRed_green_blue_alpha(0.09, 0.09, 0.11, 0.92).setFill();
            path.fill();

            // 画面也自己画：只有这一层在做缩放，不受 NSImageView 的缩放/对齐
            // 策略影响（之前那张图缩在左下角就是它干的）。
            let img = STATE.with(|s| s.borrow().image.clone());
            if let Some(img) = img {
                let sz = img.size();
                if sz.width > 0.0 && sz.height > 0.0 {
                    img.drawInRect_fromRect_operation_fraction(
                        b,
                        NSRect::new(NSPoint::new(0.0, 0.0), sz),
                        NSCompositingOperation::Copy,
                        1.0,
                    );
                }
            }
            // 名字胶囊：左下角一小颗，压在画面上，只占它自己那么大。
            // 画在裁剪区里，圆角会把它的边修掉，不会探出轮廓。
            let name_len = STATE.with(|s| {
                s.borrow().target.as_ref().map_or(0, |t| t.chars().count())
            });
            if name_len > 0 && STATE.with(|s| s.borrow().hovered) {
                let r = Preview::pill_rect(b.size.width, name_len);
                if r.size.width > 1.0 {
                    NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.42).setFill();
                    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                        r,
                        r.size.height / 2.0,
                        r.size.height / 2.0,
                    )
                    .fill();
                }
            }

            if let Some(ctx) = NSGraphicsContext::currentContext() {
                ctx.restoreGraphicsState();
            }

            // 极轻描边：1px 白 12%，沿同一圆角路径描一半像素内缩，把画面和
            // 底层内容分开 —— 比投影更有效，又不压暗画面。
            path.setLineWidth(1.0);
            NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.12).setStroke();
            path.stroke();

            // × 只在 hover 时露：画面平时完全不遮挡；底色是 26pt 半透明圆。
            if STATE.with(|s| s.borrow().hovered) {
                let d = CLOSE + 6.0;
                let r = NSRect::new(
                    NSPoint::new(
                        b.size.width - CLOSE - CLOSE_PAD - 3.0,
                        b.size.height - CLOSE - CLOSE_PAD - 3.0,
                    ),
                    NSSize::new(d, d),
                );
                NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.55).setFill();
                NSBezierPath::bezierPathWithOvalInRect(r).fill();
            }
        }

        /// 按下：落在 × 上就关掉，否则开始拖。
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            let on_close = STATE.with(|s| {
                let st = s.borrow();
                st.close_view
                    .as_ref()
                    .is_some_and(|cv| {
                        let f = cv.frame();
                        !cv.isHidden()
                            && p.x >= f.origin.x
                            && p.x <= f.origin.x + f.size.width
                            && p.y >= f.origin.y
                            && p.y <= f.origin.y + f.size.height
                    })
            });
            if on_close {
                // 只关「这一次操作」：同一个 pid 后续帧不再弹，换应用就重新出现。
                STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.closed = true;
                    st.closed_pid = st.live_pid;
                });
                self.setHidden(true);
                return;
            }
            let m = NSEvent::mouseLocation();
            let o = self.frame().origin;
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.start_mouse = (m.x, m.y);
                st.start_origin = (o.x, o.y);
                st.dragging = true;
            });
        }

        /// 拖动：按鼠标位移移动自己，并夹在父视图范围内。
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {
            let Some((sx, sy, ox, oy)) = STATE.with(|s| {
                let st = s.borrow();
                st.dragging
                    .then_some((st.start_mouse.0, st.start_mouse.1, st.start_origin.0, st.start_origin.1))
            }) else {
                return;
            };
            let m = NSEvent::mouseLocation();
            let mut x = ox + (m.x - sx);
            let mut y = oy + (m.y - sy);
            if let Some(sv) = unsafe { self.superview() } {
                let b = sv.bounds();
                let f = self.frame();
                let max_x = (b.size.width - f.size.width).max(b.origin.x);
                let max_y = (b.size.height - f.size.height).max(b.origin.y);
                x = x.clamp(b.origin.x, max_x);
                y = y.clamp(b.origin.y, max_y);
            }
            self.setFrameOrigin(NSPoint::new(x, y));
            STATE.with(|s| s.borrow_mut().pos = Some((x, y)));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            STATE.with(|s| s.borrow_mut().dragging = false);
        }

        /// × 常显，这两个事件只保留追踪区语义（原来靠它们显隐）。
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.set_hover(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.set_hover(false);
        }

        /// 窗口没激活时点预览框也别让第一次点击被吞掉。
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }
    }
);

impl PreviewBox {
        /// hover 态：× 显隐 + 底重画（底色是在 drawRect 里画的，不会自己刷新）。
        fn set_hover(&self, on: bool) {
            let changed = STATE.with(|s| {
                let mut st = s.borrow_mut();
                if st.hovered == on {
                    false
                } else {
                    st.hovered = on;
                    if let Some(cv) = st.close_view.as_ref() {
                        cv.setHidden(!on);
                    }
                    if let Some(lbl) = st.label_view.as_ref() {
                        lbl.setHidden(!on);
                    }
                    true
                }
            });
            if changed {
                self.setNeedsDisplay(true);
            }
        }

    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this: Retained<Self> = unsafe { msg_send![this, initWithFrame: frame] };
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                this.bounds(),
                NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveAlways
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(&this),
                None,
            )
        };
        this.addTrackingArea(&area);
        // 浮在页面上要有层次：往下偏一点的柔和投影，靠 NSShadow 交给窗口服务器画
        let shadow = NSShadow::new();
        shadow.setShadowOffset(NSSize::new(0.0, -4.0));
        shadow.setShadowBlurRadius(20.0);
        shadow.setShadowColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
            0.0, 0.0, 0.0, 0.28,
        )));
        this.setShadow(Some(&shadow));
        this
    }
}

/// 浮窗句柄。真正的状态在 `STATE` 里，这里只持有视图引用。
pub struct Preview {
    box_view: Retained<PreviewBox>,
    label: Retained<NSTextField>,
    mtm: MainThreadMarker,
    /// 正在实时抓取的应用 pid（来自 `CuaEvent.pid`）
    live_pid: Option<i32>,
    /// 已经挂过一帧画面（决定 navigate 之后要不要重新露面）
    has_image: bool,
    /// 实时流已抓帧数（诊断用）
    frames: u64,
    /// 当前画面的宽高比，预览框跟着它变（竖窗口不再留大片黑边）
    aspect: f64,
    /// 没有新 CUA 动作后，到这个时刻开始淡出；`None` = 不计划隐藏
    hide_at: Option<std::time::Instant>,
    /// 淡出已开始的时刻；动画期间由 `tick` 推 alpha
    fade_started: Option<std::time::Instant>,
}

/// 实时流开关：默认开，`DSH_X_PREVIEW_LIVE=0` 关掉（只留截图事件流）。
pub fn live_enabled() -> bool {
    crate::support::env::flag_or("DSH_X_PREVIEW_LIVE", true)
}

/// 实时抓帧间隔。500ms 够看清操作落点，又把 CGWindowListCreateImage 的
/// 一位图（2x 屏约 15MB 瞬态）压到每秒两次。
const LIVE_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// 操作结束后，画面继续停留多久再开始自动淡出。截图和实时流共用：
/// 实时流每帧只是「我们自己在抓」，不是新的 agent 动作，不能拿它续命，
/// 否则停在同一个画面上时浮窗永远不消失。
const HIDE_AFTER: std::time::Duration = std::time::Duration::from_secs(8);
/// 淡出总时长：慢到能看出是「收起」，又不至于让用户等。
const FADE: std::time::Duration = std::time::Duration::from_millis(800);
/// 淡出时的刷新间隔（约 60fps，够顺滑）。
const FADE_TICK: std::time::Duration = std::time::Duration::from_millis(16);

impl Preview {
    /// 把预览框挂到主窗口内容视图上。只在主线程调用。
    ///
    /// 接裸指针是为了让 `main.rs` 不必依赖 objc2-app-kit。
    pub fn new(parent: *mut objc2::runtime::AnyObject) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        if parent.is_null() {
            return None;
        }
        let window: &NSWindow = unsafe { &*(parent as *const NSWindow) };
        let content: Retained<NSView> = window.contentView()?;
        // 排障口：DSH_X_DEBUG=1 时打出窗口号，便于 screencapture -l 只截自己
        if crate::support::env::flag("DSH_X_DEBUG") {
            eprintln!("[preview] win {} bounds {:?}", window.windowNumber(), content.bounds());
        }

        let cb = content.bounds();
        let frame = NSRect::new(
            NSPoint::new(INSET_X, cb.size.height - INSET_TOP - H),
            NSSize::new(W, H),
        );

        let box_view = PreviewBox::new(mtm, frame);
        box_view.setHidden(true);
        // 浮窗对 VoiceOver 的读法：标题 + 当前在看哪个应用（名字变化时同步，
        // 见 `sync_label`）。视觉参数一律不动。
        box_view.setAccessibilityLabel(Some(&NSString::from_str("DSH X 预览")));



        let close_view = NSImageView::new(mtm);
        if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("xmark"),
            None,
        ) {
            close_view.setImage(Some(&img));
        }
        close_view.setContentTintColor(Some(&NSColor::whiteColor()));
        // hover 才显（判定范围是整个浮窗，不是只有 × 那一小块）
        close_view.setHidden(true);
        close_view.setFrame(NSRect::new(
            NSPoint::new(W - CLOSE - CLOSE_PAD, H - CLOSE - CLOSE_PAD),
            NSSize::new(CLOSE, CLOSE),
        ));

        box_view.addSubview(&close_view);

        // 底部应用名：不可编辑的 label，白字小号，压在底部条上
        let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        label.setFont(Some(&NSFont::systemFontOfSize(15.0)));
        label.setTextColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
            1.0, 1.0, 1.0, 0.85,
        )));
        label.setDrawsBackground(false);
        label.setBezeled(false);
        label.setEditable(false);
        label.setHidden(true);
        box_view.addSubview(&label);
        // 放在最上层：晚于 WKWebView 加进来，压住它。
        content.addSubview_positioned_relativeTo(&box_view, NSWindowOrderingMode::Above, None);

        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.close_view = Some(close_view);
            st.label_view = Some(label.clone());
            st.box_view = Some(box_view.clone());
        });

        Some(Self {
            box_view,
            label,
            mtm,
            live_pid: None,
            has_image: false,
            frames: 0,
            aspect: W / H,
            hide_at: None,
            fade_started: None,
        })
    }

    /// 静默够久之后的第一个事件 = 新的一次操作：把用户点 × 关掉的浮窗放回来。
    fn note_activity(&mut self) -> bool {
        let now = std::time::Instant::now();
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            let idle = st
                .last_seen
                .is_none_or(|t| now.duration_since(t).as_secs() >= 20);
            st.last_seen = Some(now);
            if st.closed && idle {
                st.closed = false;
                true
            } else {
                false
            }
        })
    }

    /// 截图流：一条 cua 事件进来，只有带图才换画面。
    pub fn on_event(&mut self, ev: &CuaEvent) {
        let reopened = self.note_activity();
        if STATE.with(|s| s.borrow().closed) {
            self.hide_at = None;
            return;
        }
        // 自动淡出之后新的动作要重新出现；用户手动点 × 的则保持关闭。
        // 淡出进行中也算“新动作”：先把 alpha 拉回 1，再重新计时，不能让
        // 上一轮淡出把这次操作也一起收掉。
        if self.has_image {
            if self.box_view.isHidden() || self.fade_started.is_some() {
                self.reveal();
            }
        } else if reopened {
            self.box_view.setHidden(false);
        }
        // 实时流接管时，截图事件不再写画面：否则两边抢同一个 image_view，比例和
        // 内容会来回跳（演示回放那张图 overwrite 实时抓到的画面就是这么来的）。
        if self.live_pid.is_some() {
            self.arm_hide();
            return;
        }
        if let Some(path) = ev.image.as_deref() {
            if let Some(img) = load_thumb(path) {
                self.set_image(&img);
            }
        }
        self.arm_hide();
    }

    /// 实时流（B）：直接把一帧挂上去。
    pub fn on_frame(&mut self, img: &NSImage) {
        if STATE.with(|s| s.borrow().closed) || self.fade_started.is_some() {
            return;
        }
        self.set_image(img);
    }

    /// 安排自动淡出。只由「agent 动作」触发，不能由实时流的帧触发：
    /// 帧是我们自己每 500ms 抓的，拿它续命的话停在同一个应用上就永不隐藏。
    fn arm_hide(&mut self) {
        // 实时流的第一帧要等 set_live 之后才到，所以“还没画面但已经有目标”
        // 也必须能排计时；否则第一段操作走实时流时永远没有 hide_at。
        if STATE.with(|s| s.borrow().closed)
            || (!self.has_image && self.live_pid.is_none())
        {
            self.hide_at = None;
            return;
        }
        if self.fade_started.is_none() {
            self.hide_at = Some(std::time::Instant::now() + HIDE_AFTER);
        }
    }

    /// 换一帧：记比例、交给 drawRect、重贴尺寸并重提层级。
    fn set_image(&mut self, img: &NSImage) {
        self.aspect = aspect_of(img);
        // 借来的引用由 STATE 自己持一份（+1 retain），调用方不必给所有权
        let owned = unsafe { Retained::retain(img as *const NSImage as *mut NSImage) }
            .expect("NSImage retain");
        STATE.with(|s| s.borrow_mut().image = Some(owned));
        self.has_image = true;
        self.reveal();
    }

    /// 记住当前在看的应用名（底部条显示用）。
    pub fn set_target_name(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let changed = STATE.with(|s| {
            let mut st = s.borrow_mut();
            let same = st.target.as_deref() == Some(name);
            if !same {
                st.target = Some(name.to_string());
            }
            !same
        });
        if changed {
            self.sync_label();
            self.box_view.setNeedsDisplay(true);
        }
    }

    /// 底部名字胶囊的位置与大小（drawRect 和 label 排版共用一套算法）。
    fn pill_rect(box_w: f64, name_len: usize) -> NSRect {
        // 字号 15pt（比右上角 × 略小一号），胶囊 28pt 高。
        let h = 28.0;
        let w = (9.0 * name_len as f64 + 24.0).clamp(0.0, (box_w - 24.0).max(0.0));
        NSRect::new(NSPoint::new(12.0, 12.0), NSSize::new(w, h))
    }

    /// 把底部名字标签的文案与位置同步到当前框。
    fn sync_label(&mut self) {
        let text = STATE.with(|s| s.borrow().target.clone());
        // 无障碍标签跟着应用名走（名字没变时 set_target_name 不会调进来）
        let ax = match text.as_deref() {
            Some(t) if !t.is_empty() => format!("DSH X 预览：{t}"),
            _ => "DSH X 预览".to_string(),
        };
        self.box_view
            .setAccessibilityLabel(Some(&NSString::from_str(&ax)));
        {
            let lbl = &self.label;
            lbl.setStringValue(&NSString::from_str(text.as_deref().unwrap_or("")));
            let b = self.box_view.bounds();
            let p = Self::pill_rect(b.size.width, text.as_deref().map_or(0, |t| t.chars().count()));
            let lh = 19.0;
            lbl.setFrame(NSRect::new(
                NSPoint::new(p.origin.x + 12.0, p.origin.y + (p.size.height - lh) / 2.0),
                NSSize::new((p.size.width - 24.0).max(1.0), lh),
            ));
        }
    }

    /// 切到「实时抓这个 pid 的应用」；`None` 停下并回到截图事件流。
    pub fn set_live(&mut self, pid: Option<i32>) {
        // 换了操作对象 = 新的一次操作：之前手动关掉的浮窗重新出现。
        if self.live_pid != pid {
            if let Some(pid) = pid {
                eprintln!("[DSH X] 预览实时跟随 pid={pid}");
            }
            self.live_pid = pid;
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.live_pid = pid;
                // 换了操作对象 = 新的一次操作：之前手动关掉的浮窗重新出现。
                if st.closed && st.closed_pid.is_some() && st.closed_pid != pid {
                    st.closed = false;
                }
            });
        }
        // 真正的 CUA 事件带 last_seen；调试用的 DSH_X_PREVIEW_PID 没有，
        // 它应该一直显示，不参与自动隐藏。
        if pid.is_some() && STATE.with(|s| s.borrow().last_seen.is_some()) {
            self.arm_hide();
        }
    }

    /// 页面导航/重载之后 WebView 会重排层级，把预览框盖住或挤掉；这里只重提
    /// 层级、不动显隐（用户点过 × 的、被 AutoHide 藏起来的保持原样）。
    pub fn reassert(&mut self) {
        if !self.has_image
            || STATE.with(|s| s.borrow().closed)
            || self.box_view.isHidden()
            || self.fade_started.is_some()
        {
            return;
        }
        self.reveal();
    }

    /// 按住画面比例算框的大小：横窗口撑满 360 宽，竖窗口撑满 240 高，
    /// 都不超过 360×240，这样画面永远填满框、不留大片空白。
    fn box_size(&self) -> (f64, f64) {
        let a = if self.aspect.is_finite() && self.aspect > 0.05 {
            self.aspect
        } else {
            W / H
        };
        let a = a.clamp(0.35, 3.0);
        if a >= W / H {
            (W, (W / a).max(60.0))
        } else {
            ((H * a).max(80.0), H)
        }
    }

    fn reveal(&mut self) {
        let (bw, bh) = self.box_size();
        if let Some(content) = unsafe { self.box_view.superview() } {
            let cb = content.bounds();
            // 位置优先用用户拖过的那个点；只有从没拖过才贴左上角。
            let (mut x, mut y) = STATE.with(|s| s.borrow().pos).unwrap_or_else(|| {
                (INSET_X, (cb.size.height - INSET_TOP - bh).max(cb.origin.y))
            });
            // 框尺寸变了（切到别的窗口、画面比例变了）按中心锚定挪一下：
            // 用户把浮窗拖到右下角后，画面变高不该把它顶回左上角。
            let prev = STATE.with(|s| s.borrow().last_size);
            if let (Some((pw, ph)), Some(_)) = (prev, STATE.with(|s| s.borrow().pos)) {
                x -= (bw - pw) / 2.0;
                y -= (bh - ph) / 2.0;
            }
            let x = x.clamp(cb.origin.x, (cb.size.width - bw).max(cb.origin.x));
            let y = y.clamp(cb.origin.y, (cb.size.height - bh).max(cb.origin.y));
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.pos = Some((x, y));
                st.last_size = Some((bw, bh));
            });
            if crate::support::env::flag("DSH_X_DEBUG") {
                eprintln!("[preview] 位置 ({x:.0},{y:.0}) 尺寸 ({bw:.0},{bh:.0})");
            }
            self.box_view
                .setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(bw, bh)));
            // 画面在 drawRect: 里直接铺满 bounds，这里只需要让框重画
            self.box_view.setNeedsDisplay(true);
            STATE.with(|s| {
                if let Some(close) = s.borrow().close_view.clone() {
                    close.setFrame(NSRect::new(
                        NSPoint::new(bw - CLOSE - CLOSE_PAD, bh - CLOSE - CLOSE_PAD),
                        NSSize::new(CLOSE, CLOSE),
                    ));
                }
            });
        }
        // WKWebView 是后加进来的层，会话切换/重载后可能被摆到前面，所以每次显示
        // 都把预览框重新提到最上层（这比等它自己被盖住再去修便宜）。
        if let Some(content) = unsafe { self.box_view.superview() } {
            content.addSubview_positioned_relativeTo(
                &self.box_view,
                NSWindowOrderingMode::Above,
                None,
            );
        }
        self.fade_started = None;
        self.box_view.setAlphaValue(1.0);
        self.box_view.setHidden(false);
    }

    pub fn hide_now(&mut self) {
        self.hide_at = None;
        self.fade_started = None;
        // 隐藏窗口后不要再抓帧：live 留着会让 next_tick 误以为还要工作。
        self.live_pid = None;
        STATE.with(|s| s.borrow_mut().live_pid = None);
        self.box_view.setAlphaValue(1.0);
        self.box_view.setHidden(true);
    }

    /// 交互全走 AppKit 事件；只有实时抓帧、淡出或等待自动隐藏时才需要唤醒，
    /// 停下/关掉/隐藏后回 `None`，事件循环回到纯等待。
    pub fn next_tick(&self) -> Option<std::time::Instant> {
        if STATE.with(|s| s.borrow().closed) {
            return None;
        }
        // 浮窗初始是 hidden 的；实时流第一帧到达前不能因为 hidden 就不排
        // 计时，否则「先 click、后抓帧」这条最常见的路径永远抓不到第一帧。
        if self.box_view.isHidden() && self.live_pid.is_none() {
            return None;
        }
        let now = std::time::Instant::now();
        let mut next = if self.fade_started.is_some() {
            Some(now + FADE_TICK)
        } else {
            self.live_pid.map(|_| now + LIVE_EVERY)
        };
        if let Some(at) = self.hide_at {
            next = Some(next.map_or(at, |t| t.min(at)));
        }
        next
    }

    pub fn tick(&mut self) {
        if STATE.with(|s| s.borrow().closed)
            || (self.box_view.isHidden() && self.live_pid.is_none())
        {
            return;
        }
        let now = std::time::Instant::now();

        // 1) 正在淡出：每 16ms 推一次 alpha，走完就真的 hidden。
        if let Some(start) = self.fade_started {
            let alpha = fade_alpha(now.duration_since(start), FADE);
            if alpha <= 0.0 {
                self.fade_started = None;
                self.hide_at = None;
                self.box_view.setAlphaValue(0.0);
                self.box_view.setHidden(true);
                eprintln!("[DSH X] 预览已自动隐藏");
            } else {
                self.box_view.setAlphaValue(alpha);
            }
            return;
        }

        // 2) 到自动隐藏时刻：正在 hover / 拖动就顺延，别把用户正看的东西收走。
        if let Some(at) = self.hide_at {
            if now >= at {
                let paused = STATE.with(|s| {
                    let st = s.borrow();
                    st.hovered || st.dragging
                });
                if paused {
                    self.hide_at = Some(now + std::time::Duration::from_secs(1));
                } else {
                    self.begin_fade(now);
                }
                return;
            }
        }

        // 3) 实时抓帧。
        let Some(pid) = self.live_pid else {
            return;
        };
        // 实时流下事件可能很稀：这里也按静默 20s 判定「新的一次操作」，把关掉的
        // 浮窗放回来（否则抓同一个应用时会永远不出现）。
        let idle = STATE.with(|s| {
            let st = s.borrow();
            st.closed
                && st
                    .last_seen
                    .is_none_or(|t| t.elapsed().as_secs() >= 20)
        });
        if idle {
            STATE.with(|s| s.borrow_mut().closed = false);
            self.reveal();
        }
        // 每帧的 CGImage/NSGraphicsContext/临时 NSImage 都会 autorelease，这里在
        // 主线程 runloop 里被反复调用（没有自己的 pool），不手动收就会一路攒到
        // 几十上百 MB —— 打包后「一开就 178MB」的大头就是它。
        objc2::rc::autoreleasepool(|_pool| {
            if let Some(img) = crate::platform::live::capture(pid, self.mtm) {
                self.frames += 1;
                self.on_frame(&img);
            }
        });
    }

    /// 操作完成：停止抓帧，alpha 1 → 0；下次有新动作时 `reveal` 会把 alpha 拉回 1。
    fn begin_fade(&mut self, now: std::time::Instant) {
        self.hide_at = None;
        self.fade_started = Some(now);
        self.live_pid = None;
        STATE.with(|s| s.borrow_mut().live_pid = None);
        // 一直没抓到画面（例如没有屏幕录制权限）：没有可淡出的内容，直接收掉，
        // 不要让 next_tick 因为 hidden 而卡在半截动画上。
        if self.box_view.isHidden() {
            self.fade_started = None;
            return;
        }
        self.box_view.setAlphaValue(1.0);
        eprintln!(
            "[DSH X] 预览操作结束，开始淡出（停留 {}s，已抓 {} 帧）",
            HIDE_AFTER.as_secs(),
            self.frames
        );
    }
}

/// 淡出进度对应的 alpha：0 时刻为 1，走满为 0，中间线性。
fn fade_alpha(elapsed: std::time::Duration, total: std::time::Duration) -> f64 {
    if total.is_zero() || elapsed >= total {
        return 0.0;
    }
    1.0 - elapsed.as_secs_f64() / total.as_secs_f64()
}

/// `NSImage` 的宽高比（点为单位）。
fn aspect_of(img: &NSImage) -> f64 {
    let sz = img.size();
    if sz.height > 0.0 {
        sz.width / sz.height
    } else {
        W / H
    }
}

/// 把截图缩到浮窗尺寸以内的位图（Retina 下按 2x 落位）。
fn load_thumb(path: &std::path::Path) -> Option<Retained<NSImage>> {
    let name = NSString::from_str(&path.to_string_lossy());
    let big = NSImage::initWithContentsOfFile(NSImage::alloc(), &name)?;
    let src = big.size();
    if src.width <= W && src.height <= H {
        return Some(big);
    }
    let k = (W * IMG_SCALE / src.width).min(H * IMG_SCALE / src.height);
    let w = (src.width * k).round().max(1.0) as isize;
    let h = (src.height * k).round().max(1.0) as isize;

    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w,
            h,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    let px_w = rep.pixelsWide() as f64;
    let px_h = rep.pixelsHigh() as f64;

    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    let prev = NSGraphicsContext::currentContext();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    big.drawInRect_fromRect_operation_fraction(
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(px_w, px_h)),
        NSRect::new(NSPoint::new(0.0, 0.0), src),
        NSCompositingOperation::Copy,
        1.0,
    );
    NSGraphicsContext::setCurrentContext(prev.as_deref());

    let img = NSImage::initWithSize(
        NSImage::alloc(),
        NSSize::new(px_w / IMG_SCALE, px_h / IMG_SCALE),
    );
    img.addRepresentation(&rep);
    Some(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_alpha_is_slow_and_finishes() {
        assert_eq!(fade_alpha(std::time::Duration::ZERO, FADE), 1.0);
        assert_eq!(fade_alpha(FADE, FADE), 0.0);
        let mid = fade_alpha(FADE / 2, FADE);
        assert!(mid > 0.45 && mid < 0.55, "mid alpha = {mid}");
    }
}
