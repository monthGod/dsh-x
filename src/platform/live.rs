//! B 方案：抓「DSH X 正在操作的那个应用」的窗口画面。
//!
//! 依据：`CuaEvent.pid` 从 CUA 的 `getApp`/`listApps` 结果里学到。`appHandle`
//! 是不透明句柄（`<uuid>:app:<序号>`，序号不是 pid），不能拿后缀当 pid。
//! 这里按真实 pid 找出该应用最上层的普通窗口，用 CoreGraphics 同步抓一帧。
//!
//! 只用 CoreGraphics 的 C 接口（`CGWindowListCopyWindowInfo` /
//! `CGWindowListCreateImage`），不引入新依赖、不起进程；抓完立刻缩到 720×480，
//! 2x 屏上一帧 15MB 的大图只在这段里活着，下一帧前就释放，稳态不常驻。
//!
//! 两者都标了 deprecated，但仍是系统里唯一「同步、一次一帧、不建会话」的取帧
//! 方式；ScreenCaptureKit 要跑异步会话（且 macOS 14 的 `SCScreenshotManager`
//! 才能按目标尺寸取帧）。等这里稳定后再换，`capture` 签名不变。

use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSBitmapImageRep, NSImage};
use objc2_foundation::NSSize;

/// 输出上限（px）。预览框 360×240 点、2x 屏，正好 720×480。
const MAX_W: f64 = 720.0;
const MAX_H: f64 = 480.0;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

type CFTypeRef = *const std::ffi::c_void;
type CFArrayRef = *const std::ffi::c_void;
type CFDictionaryRef = *const std::ffi::c_void;
type CFNumberRef = *const std::ffi::c_void;
type CGImageRef = *mut std::ffi::c_void;

const K_CF_NUMBER_SINT64: i32 = 4;
// kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements
const OPT_WINDOW_LIST: u32 = (1 << 0) | (1 << 4);
// kCGWindowListOptionIncludingWindow
const OPT_INCLUDING_WINDOW: u32 = 1 << 3;
// kCGWindowImageBoundsIgnoreFraming | kCGWindowImageBestResolution
const IMG_OPTIONS: u32 = (1 << 0) | (1 << 3);

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGContextSaveGState(c: *mut std::ffi::c_void);
    fn CGContextRestoreGState(c: *mut std::ffi::c_void);
    fn CGContextDrawImage(c: *mut std::ffi::c_void, rect: CGRect, image: CGImageRef);
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative: u32) -> CFArrayRef;
    fn CGWindowListCreateImage(
        screen_bounds: CGRect,
        list_option: u32,
        window_id: u32,
        image_option: u32,
    ) -> CGImageRef;
    fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, out: *mut CGRect) -> bool;
    fn CGImageGetWidth(image: CGImageRef) -> usize;
    fn CGImageGetHeight(image: CGImageRef) -> usize;
    fn CGImageRelease(image: CGImageRef);
    static kCGWindowOwnerPID: CFTypeRef;
    static kCGWindowNumber: CFTypeRef;
    static kCGWindowLayer: CFTypeRef;
    static kCGWindowAlpha: CFTypeRef;
    static kCGWindowBounds: CFTypeRef;
    static kCGWindowIsOnscreen: CFTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: isize) -> CFTypeRef;
    fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    fn CFNumberGetValue(num: CFNumberRef, ty: i32, out: *mut std::ffi::c_void) -> bool;
    fn CFBooleanGetValue(b: CFTypeRef) -> bool;
    fn CFRelease(cf: CFTypeRef);
}

fn num(d: CFDictionaryRef, key: CFTypeRef) -> Option<f64> {
    unsafe {
        let v = CFDictionaryGetValue(d, key);
        if v.is_null() {
            return None;
        }
        let mut out: i64 = 0;
        if CFNumberGetValue(v, K_CF_NUMBER_SINT64, (&raw mut out).cast()) {
            Some(out as f64)
        } else {
            None
        }
    }
}

fn flag(d: CFDictionaryRef, key: CFTypeRef) -> bool {
    unsafe {
        let v = CFDictionaryGetValue(d, key);
        !v.is_null() && CFBooleanGetValue(v)
    }
}

fn is_normal_window(d: CFDictionaryRef, pid: i32) -> Option<u32> {
    if num(d, unsafe { kCGWindowOwnerPID })? != pid as f64 {
        return None;
    }
    if num(d, unsafe { kCGWindowLayer })? != 0.0 {
        return None;
    }
    if !flag(d, unsafe { kCGWindowIsOnscreen }) {
        return None;
    }
    if num(d, unsafe { kCGWindowAlpha })? <= 0.0 {
        return None;
    }
    // 太小的多半是小浮层/提示，不像主窗口
    let mut b = CGRect::default();
    let v = unsafe { CFDictionaryGetValue(d, kCGWindowBounds) };
    if v.is_null() || !unsafe { CGRectMakeWithDictionaryRepresentation(v.cast(), &raw mut b) } {
        return None;
    }
    if b.size.width < 200.0 || b.size.height < 150.0 {
        return None;
    }
    num(d, unsafe { kCGWindowNumber }).map(|n| n as u32)
}

/// 按 pid 找它最上层的普通窗口。列表是「前到后」，第一个命中的即是。
fn window_for_pid(pid: i32) -> Option<u32> {
    unsafe {
        let list = CGWindowListCopyWindowInfo(OPT_WINDOW_LIST, 0);
        if list.is_null() {
            return None;
        }
        let n = CFArrayGetCount(list);
        let mut found = None;
        for i in 0..n {
            let d = CFArrayGetValueAtIndex(list, i);
            if d.is_null() {
                continue;
            }
            if let Some(wid) = is_normal_window(d.cast(), pid) {
                found = Some(wid);
                break;
            }
        }
        CFRelease(list.cast());
        found
    }
}

/// 抓 pid 对应应用的一帧，缩到 ≤720×480，画进复用位图。
///
/// 双缓冲：连续两帧用不同的 `NSImage` 实例，`NSImageView` 才能识别成「换了画面」
/// 而不是「同一个对象」，否则不会重绘；而两张图创建一次就一直复用。
pub fn capture(pid: i32, _mtm: MainThreadMarker) -> Option<Retained<NSImage>> {
    let wid = window_for_pid(pid)?;
    unsafe {
        let cg = CGWindowListCreateImage(
            CGRect::default(), // CGRectNull：配 IncludingWindow 用，不表示「抓全屏」
            OPT_INCLUDING_WINDOW,
            wid,
            IMG_OPTIONS,
        );
        if cg.is_null() {
            return None;
        }
        let out = objc2::rc::autoreleasepool(|_pool| {
            let pw = CGImageGetWidth(cg) as f64;
            let ph = CGImageGetHeight(cg) as f64;
            if pw < 1.0 || ph < 1.0 {
                return None;
            }
            let k = (MAX_W / pw).min(MAX_H / ph).min(1.0);
            let (tw, th) = ((pw * k).round().max(1.0), (ph * k).round().max(1.0));
            draw_into_slot(cg, tw, th)
        });
        CGImageRelease(cg);
        out
    }
}

thread_local! {
    /// 复用位图：`[rep, image]` 各两块，交替使用。
    static SLOTS: std::cell::RefCell<Vec<(Retained<NSBitmapImageRep>, Retained<NSImage>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static FLIP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// 按需抓帧：内容与上一帧相同时返回 `None`（调用方就不重绘）。
thread_local! {
    // 上一帧位图的采样摘要：一样就说明窗口内容没变，这一帧不画、不重绘
    static LAST_DIGEST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// 每 4KB 取一个字节算摘要。整帧 12MB 全比太贵，采样已足够分辨「内容变了」
/// （文字/光标/切页都会动到采样点）。
fn digest_of(rep: &NSBitmapImageRep) -> Option<u64> {
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    let len = (rep.bytesPerRow() * rep.pixelsHigh()) as usize;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0usize;
    while i < len {
        let b = unsafe { *data.add(i) } as u64;
        h ^= b;
        h = h.wrapping_mul(0x100_0000_01b3);
        i += 4096;
    }
    Some(h)
}

fn draw_into_slot(cg: CGImageRef, w: f64, h: f64) -> Option<Retained<NSImage>> {
    use objc2_app_kit::{
        NSBitmapImageRep, NSDeviceRGBColorSpace, NSGraphicsContext,
    };
    // 位图按 2x 像素存，Retina 上不糊（与截图流的 IMG_SCALE 一致）
    let (px, py) = ((w * 2.0) as isize, (h * 2.0) as isize);

    SLOTS.with(|slots| {
        let mut slots = slots.borrow_mut();
        // 尺寸变了（换了窗口）就重建；否则只换像素
        let need_rebuild = match slots.first() {
            Some((rep, _)) => rep.pixelsWide() != px || rep.pixelsHigh() != py,
            None => true,
        };
        if need_rebuild {
            slots.clear();
            for _ in 0..2 {
                let rep = unsafe {
                    NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                        NSBitmapImageRep::alloc(),
                        std::ptr::null_mut(),
                        px,
                        py,
                        8,
                        4,
                        true,
                        false,
                        NSDeviceRGBColorSpace,
                        0,
                        0,
                    )
                }?;
                let out = NSImage::initWithSize(NSImage::alloc(), NSSize::new(w, h));
                out.addRepresentation(&rep);
                let img = out;
                slots.push((rep, img));
            }
        }

        let idx = FLIP.with(|f| {
            let i = f.get();
            f.set(1 - i);
            i
        });
        let (rep, img) = &slots[idx];

        // 直接画 CGImage：不造中间 NSImage，也就没有那一份大图拷贝
        let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(rep)?;
        let prev = NSGraphicsContext::currentContext();
        NSGraphicsContext::setCurrentContext(Some(&ctx));
        unsafe {
            let cgctx_owned = NSGraphicsContext::CGContext(&ctx);
            let cgctx = Retained::as_ptr(&cgctx_owned) as *mut std::ffi::c_void;
            if !cgctx.is_null() {
                CGContextSaveGState(cgctx);
                // 位图上下文的用户坐标就是**像素**（不是点）：2x 位图宽高各是
                // 点数的两倍。这里若用点数平移/绘制，图只会画进下半块、缩成一半，
                // 剩下全是没画过的透明像素（「画面里一大片透明」就是这么来的）。
                let (pw, ph) = (px as f64, py as f64);
                // 位图上下文的原点已在左下、y 朝上：CGImage 直接画就是正的，
                // 再翻一次会变成倒的（之前「图片反了」就是多翻了这一下）。
                let _ = ph;
                CGContextDrawImage(
                    cgctx,
                    CGRect {
                        origin: CGPoint::default(),
                        size: CGSize {
                            width: pw,
                            height: ph,
                        },
                    },
                    cg,
                );
                CGContextRestoreGState(cgctx);
            }
        }
        NSGraphicsContext::setCurrentContext(prev.as_deref());

        // 按需：像素没变就不返回，调用方也就不会重绘（省一次整帧合成）
        let digest = digest_of(rep);
        let unchanged = digest.is_some_and(|d| LAST_DIGEST.with(|l| l.get()) == d);
        if let Some(d) = digest {
            LAST_DIGEST.with(|l| l.set(d));
        }
        if unchanged {
            None
        } else {
            Some(img.clone())
        }
    })
}
