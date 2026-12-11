//! `PlatformWindow`：一个 wire 窗口 = 一个 ShmRegion 像素缓冲 + surface。
//!
//! 生命周期：`surface::CREATE` → `surface::ATTACH` → `window::CREATE`
//! （panel 时带 role/flags/deco）→ `window::ATTACH_SURFACE` →
//! `seat::GET_POINTER/GET_KEYBOARD`。每帧 `draw(scene)`：
//! CPU 光栅 → 写像素 → `surface::COMMIT`。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

thread_local! {
    /// 终端模拟器这类"要原始字节"的窗口：装上之后键盘字节直接进 sink
    /// （pty 需要精确的大小写与 Ctrl 控制字节，不能靠 Keystroke 反推）。
    static RAW_KEY_SINK: RefCell<Option<Box<dyn FnMut(&[u8])>>> = const { RefCell::new(None) };
    /// 拖放落点：`(窗口局部 x, y, 文本)`。装上之后 `data::EV_DROP` 进这里，
    /// 应用自己决定插到哪（编辑器插到光标、终端写进 pty）。
    static DROP_SINK: RefCell<Option<Box<dyn Fn(i32, i32, &str)>>> = const { RefCell::new(None) };
    /// 拖放结束（源侧）：`true` = 落点收了。用来清"正在拖"的界面状态。
    static DRAG_END_SINK: RefCell<Option<Box<dyn Fn(bool)>>> = const { RefCell::new(None) };
}

/// 拖放悬停（落点侧）：指针当下是否正悬在这扇窗上。应用在 `render` 里
/// 读 `drag_over()` 决定要不要画落点高亮——高亮是**应用自己的 UI**
/// （ObjectUI 的边框/底色），合成器不插手像素。
///
/// 必须是进程级 `AtomicBool` 而不是 thread_local：Wire 消息在平台线程
/// 分发，`render` 跑在 UI 线程，thread_local 一写一读是两个副本
/// （实测 render 里恒读到 false，提示带永远不出现）。
static DRAG_OVER: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 安装原始键盘字节接收器（每进程一份；传 None 卸载）。
pub fn set_raw_key_sink(f: Option<Box<dyn FnMut(&[u8])>>) {
    RAW_KEY_SINK.with(|s| *s.borrow_mut() = f);
}

/// 安装拖放落点接收器（每进程一份；传 None 卸载）。
pub fn set_drop_sink(f: Option<Box<dyn Fn(i32, i32, &str)>>) {
    DROP_SINK.with(|s| *s.borrow_mut() = f);
}

/// 安装"拖放结束"通知（源侧；每进程一份）。
pub fn set_drag_end_sink(f: Option<Box<dyn Fn(bool)>>) {
    DRAG_END_SINK.with(|s| *s.borrow_mut() = f);
}

/// 指针当下是否正拖着一个东西悬在本窗口上（落点侧）。
///
/// 应用在 `render` 里读它画落点高亮：`div().border_2().border_color(...)`
/// 之类，全部走 ObjectUI 的样式与光栅。合成器只发 `EV_DRAG_OVER`，不碰像素。
pub fn drag_over() -> bool {
    DRAG_OVER.load(core::sync::atomic::Ordering::Relaxed)
}

/// 最近一次指针位置（**窗口局部**坐标，与 `.oui` 里 `left/top` 同一坐标系）。
///
/// 用途：右键菜单落点、按指针算 hover 行。`Cell<Point>` 挂在 `FormaWindow` 上，
/// 应用侧拿不到那扇窗，所以这里再存一份进程级副本（Wire 在平台线程分发，
/// 读在 UI 线程——必须是原子量，不能 thread_local）。
static POINTER_X: core::sync::atomic::AtomicI32 =
    core::sync::atomic::AtomicI32::new(i32::MIN);
static POINTER_Y: core::sync::atomic::AtomicI32 =
    core::sync::atomic::AtomicI32::new(i32::MIN);

/// 指针位置（窗口局部 `(x, y)`）；还没收到过指针事件时是 `None`。
pub fn pointer_pos() -> Option<(f32, f32)> {
    let x = POINTER_X.load(core::sync::atomic::Ordering::Relaxed);
    let y = POINTER_Y.load(core::sync::atomic::Ordering::Relaxed);
    if x == i32::MIN || y == i32::MIN {
        None
    } else {
        Some((x as f32, y as f32))
    }
}

fn store_pointer(x: i32, y: i32) {
    POINTER_X.store(x, core::sync::atomic::Ordering::Relaxed);
    POINTER_Y.store(y, core::sync::atomic::Ordering::Relaxed);
}

use anyhow::{Result, anyhow};
use objectui_core as gpui;
use gpui::{
    Bounds, Capslock, DispatchEventResult, Modifiers, MouseButton, Pixels, PlatformDisplay,
    PlatformAtlas, PlatformInput, PlatformInputHandler, PlatformWindow, Point, PromptButton, PromptLevel,
    RequestFrameOptions, ResizeEdge, Scene, Size, WindowAppearance, WindowBackgroundAppearance,
    WindowBounds, WindowControlArea, WindowControls, WindowDecorations, WindowInsets, WindowKind,
    Decorations, ExternalDragPayload, point, px, size,
};
use libwire::proto::{buffer, data, flags, seat, surface, window};
use libwire::Channel;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};

use crate::atlas::FormaAtlas;
use crate::render::Renderer;

/// 窗口在屏幕里的位置（compd 用 `window::CREATE` 的矩形摆放）。
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

pub struct FormaWindow {
    pub id: u32,
    surface_id: u32,
    /// 当前挂着的 buffer 对象 id（窗口 resize 会换一张新的，旧的销毁）。
    buffer_id: Cell<u32>,
    shm_cap: Cell<i64>,
    pixels: Cell<*mut u32>,
    /// 后备缓冲（shm）的像素尺寸。它是**权威尺寸**：光栅与回写都不许越界。
    /// 窗口 resize 时整块换新（Windows 的 redirection surface 也是随窗口
    /// 重建的），合成器那边以 buffer 尺寸当内容尺寸。
    buf_w: Cell<u32>,
    buf_h: Cell<u32>,
    /// 本地光栅器：窗口**自己的后备缓冲**（Windows 的 redirection surface /
    /// macOS 的 backing store）。跨帧保留，只重画 damage 那块。
    raster: RefCell<Option<scene::Raster>>,
    rect: Cell<Rect>,
    ch: Rc<RefCell<Channel>>,
    atlas: Arc<FormaAtlas>,
    renderer: RefCell<Renderer>,
    display: Rc<dyn PlatformDisplay>,
    is_panel: bool,
    /// 锁屏窗（role=LOCK）。它和 panel 一样**没有**服务端装饰：compd 不给
    /// 锁窗画标题栏，`EV_CONFIGURE` 里的高度就是整个输出高度。不记这一位，
    /// 下面按 SSD 扣 28px 客户区，锁窗就只画到 h-28，屏幕最底下留一条黑边。
    is_lock: bool,

    active: Cell<bool>,
    hovered: Cell<bool>,
    mouse: Cell<Point<Pixels>>,
    modifiers: Cell<Modifiers>,
    appearance: Cell<WindowAppearance>,
    fullscreen: Cell<bool>,
    maximized: Cell<bool>,
    title: RefCell<String>,

    input_handler: RefCell<Option<PlatformInputHandler>>,
    on_input: RefCell<Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>>,
    on_frame: RefCell<Option<Box<dyn FnMut(RequestFrameOptions)>>>,
    /// 下一帧强制重画（异步平台事件把应用看不见的状态改了，见 `request_frame`）。
    force_next: Cell<bool>,
    on_resize: RefCell<Option<Box<dyn FnMut(Size<Pixels>, f32)>>>,
    on_moved: RefCell<Option<Box<dyn FnMut()>>>,
    on_should_close: RefCell<Option<Box<dyn FnMut() -> bool>>>,
    on_close: RefCell<Option<Box<dyn FnOnce()>>>,
    on_active: RefCell<Option<Box<dyn FnMut(bool)>>>,
    on_hover: RefCell<Option<Box<dyn FnMut(bool)>>>,
    on_appearance: RefCell<Option<Box<dyn FnMut()>>>,
    on_hit_test: RefCell<Option<Box<dyn FnMut() -> Option<WindowControlArea>>>>,
    click_state: Cell<(u32, u64)>,
    /// 上一帧的列表字节与 op 分片：用来算 damage（只重画真正变了的图元）。
    prev_list: RefCell<Vec<u8>>,
    prev_spans: RefCell<Vec<(u32, u32, [f32; 4])>>,
    /// damage 差分用的计数器（跨帧复用，避免每帧分配）。
    diff_acc: RefCell<std::collections::HashMap<u64, (isize, [f32; 4])>>,
}

/// 一个图元的稳定指纹：tag + 量化包围盒 + 内容哈希。
///
/// 三角网格（tag=5，gpui 的 Path 细分）只取 tag + 包围盒：它的顶点数每次
/// 重算都不同，逐字节比会把"每帧 70 个 path 都算变了"变成常态，damage 永远
/// 是整窗。视觉上那点顶点抖动不可见，忽略是唯一的正确取舍。
fn op_key(buf: &[u8], off: u32, len: u32, b: [f32; 4]) -> u64 {
    const FNV: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(0x100_0000_01b3);
    let s = buf.get(off as usize..(off as usize).saturating_add(len as usize)).unwrap_or(&[]);
    let tag = s.first().copied().unwrap_or(0) as u64;
    let mut h = mix(FNV, tag);
    for v in b {
        // 半像素量化：布局浮点抖动不该变成 damage。
        h = mix(h, (v * 2.0) as i64 as u64);
    }
    if tag != 5 {
        for &byte in s {
            h = mix(h, byte as u64);
        }
    }
    h
}

/// 两个矩形并集成包围盒 (x,y,w,h)。
fn union_rect(a: Option<[f32; 4]>, b: Option<[f32; 4]>) -> Option<[f32; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let x0 = a[0].min(b[0]);
            let y0 = a[1].min(b[1]);
            let x1 = (a[0] + a[2]).max(b[0] + b[2]);
            let y1 = (a[1] + a[3]).max(b[1] + b[3]);
            Some([x0, y0, x1 - x0, y1 - y0])
        }
        (Some(a), None) => Some(a),
        (None, b) => b,
    }
}

fn now_ms() -> u64 {
    // clock_gettime(MONOTONIC) 由 libc 垫片转发内核；失败返回 0。
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if ok == 0 {
        (ts.tv_sec as u64) * 1000 + (ts.tv_nsec as u64) / 1_000_000
    } else {
        0
    }
}

fn le32(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

/// 服务端标题栏高度（与 compd 的 `TITLEBAR_H` 必须一致）。
const TITLEBAR_H: u32 = 28;

/// 收到关闭请求：让平台循环退出进程。
/// 不能挂在 `FormaWindow` 上——gpui 的关闭回调会先把窗口从 `windows` 里摘掉，
/// 那时 Weak 已经 upgrade 不出来了，按窗口去查这个标志永远查不到。
static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn take_quit() -> bool {
    QUIT.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// 累计收到的 `buffer::EV_RELEASE` 条数（buffer 释放闭环的诊断计数）。
/// 首次收到会打一行串口，之后每 240 条打一行——足够确认通路活着，
/// 又不会把串口刷满。
pub static BUF_RELEASES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl FormaWindow {
    pub fn create(
        ch: Rc<RefCell<Channel>>,
        atlas: Arc<FormaAtlas>,
        display: Rc<dyn PlatformDisplay>,
        rect: Rect,
        kind: WindowKind,
        prealloc: Option<(i64, *mut u32, u32, u32)>,
    ) -> Result<Self> {
        let is_panel = matches!(kind, WindowKind::PopUp);
        // 锁屏窗：整屏、无装饰、不进任务栏，创建时必须随附 `svc:session`
        // 票（内核不可伪造的 cap），否则 compd 回 EPERM。
        let is_lock = matches!(kind, WindowKind::Lock);
        // 服务端装饰（SSD）：标题栏和关闭框由 compd 画，客户端只管内容区。
        // 一直发 16 字节 body 等于声明 CSD，可客户端又没画标题栏——结果就是
        // **窗口上根本没有关闭按钮**，用户只能看着它关不掉。这里把 toplevel
        // 统一改成 SSD，`TITLEBAR_H` 与 compd 的常量保持一致。
        // §4.1：标题栏是**物理**高度（compd 按自己的 scale 画那么高），
        // 逻辑 28 × scale；这里算出来的 surface 偏移必须与它一致。
        let bar = if is_panel || is_lock {
            0
        } else {
            (TITLEBAR_H as f32 * crate::platform::scale()) as u32
        };
        let w = rect.w;
        let h = rect.h;
        // The first window uses the region reserved at platform init (before
        // the text stack loads fonts): a large contiguous physical allocation
        // is much more likely to succeed up front than after shaping data grows.
        let (shm_cap, pixels) = match prealloc {
            Some((cap, ptr, pw, ph)) if pw == w && ph == h => (cap, ptr),
            _ => {
                let cap = unsafe { libsystem::api::ipc_shm_create((w * h * 4) as usize) };
                if cap < 0 {
                    return Err(anyhow!("forma: shm create failed ({cap}) size={}x{}", w, h));
                }
                let mapped = unsafe { libsystem::api::ipc_shm_map(cap) };
                if mapped <= 0 {
                    return Err(anyhow!("forma: shm map failed ({mapped})"));
                }
                (cap, mapped as *mut u32)
            }
        };
        let (buffer_id, surface_id, win_id) = {
            let mut c = ch.borrow_mut();
            (c.alloc_object(), c.alloc_object(), c.alloc_object())
        };

        // buffer::CREATE_GBUF { w, h, stride, format=1(XRGB8888) } + cap。
        // 这张 shm 就是这个窗口的后备缓冲：**我们**把像素画进去，compd 只把它
        // 当纹理采样一次。用 GBUF 而不是 SHM 是因为合成器会额外请内核把它挂成
        // 一张独立纹理（§6.28）：之后窗口更新只需要推变化矩形，不必每帧从客机
        // 内存整块搬。宿主没有纹理后端时 compd 静默降级为纯 shm，客户端无感。
        // 以前这里还额外开了 512 KiB 的显示列表 shm，把
        // "画"这件事外包给合成器——合成器于是每帧成本等于窗口面积，
        // 它一忙，指针就跟着卡。那条路已经整条删掉。
        let body = [
            le32(w),
            le32(h),
            le32(w),
            le32(1),
        ]
        .concat();
        ch.borrow_mut()
            .send(
                buffer::CREATE_GBUF,
                buffer_id,
                flags::HAS_CAP,
                &body,
                &[shm_cap as u32],
            )
            .map_err(|e| anyhow!("forma: buffer create: {e:?}"))?;

        // 内容区从标题栏下方开始；窗口整体高 = 内容 + 标题栏。
        let body = [le32(rect.x), le32(rect.y + bar), le32(w), le32(h)].concat();
        ch.borrow_mut()
            .send(surface::CREATE, surface_id, 0, &body, &[])
            .map_err(|e| anyhow!("forma: surface create: {e:?}"))?;
        ch.borrow_mut()
            .send(surface::ATTACH, surface_id, 0, &le32(buffer_id), &[])
            .map_err(|e| anyhow!("forma: surface attach: {e:?}"))?;

        // window::CREATE：32 字节带 role/flags/deco。toplevel 要 SSD（标题栏 +
        // 关闭框由 compd 画），panel 不要装饰，锁屏窗要 LOCK + NONE + 票。
        let (body, create_caps) = if is_lock {
            let body = [
                le32(rect.x),
                le32(rect.y),
                le32(w),
                le32(h),
                le32(window::role::LOCK),
                le32(0),
                le32(window::wflags::SKIP_TASKBAR),
                le32(window::deco::NONE),
            ]
            .concat();
            let ticket = crate::platform::FormaPlatform::session_ticket_fd();
            let caps: Vec<u32> = if ticket >= 0 { vec![ticket as u32] } else { Vec::new() };
            (body, caps)
        } else if is_panel {
            let body = [
                le32(rect.x),
                le32(rect.y),
                le32(w),
                le32(h),
                le32(window::role::PANEL),
                le32(0),
                le32(window::wflags::SKIP_TASKBAR | window::wflags::NO_FOCUS),
                le32(window::deco::NONE),
            ]
            .concat();
            (body, Vec::new())
        } else {
            let body = [
                le32(rect.x),
                le32(rect.y),
                le32(w),
                le32(h + bar),
                le32(window::role::TOPLEVEL),
                le32(0),
                le32(0),
                le32(window::deco::SSD),
            ]
            .concat();
            (body, Vec::new())
        };
        ch.borrow_mut()
            .send(window::CREATE, win_id, 0, &body, &create_caps)
            .map_err(|e| anyhow!("forma: window create: {e:?}"))?;
        ch.borrow_mut()
            .send(window::ATTACH_SURFACE, win_id, 0, &le32(surface_id), &[])
            .map_err(|e| anyhow!("forma: attach surface: {e:?}"))?;

        let events = ch.borrow().events_cap() as u32;
        let _ = ch.borrow_mut().send(
            seat::GET_POINTER,
            0,
            flags::HAS_CAP,
            &[],
            &[events],
        );
        let _ = ch.borrow_mut().send(
            seat::GET_KEYBOARD,
            0,
            flags::HAS_CAP,
            &[],
            &[events],
        );

        let renderer = Renderer::new(atlas.clone(), w, h)
            .ok_or_else(|| anyhow!("forma: renderer alloc failed"))?;

        Ok(Self {
            id: win_id,
            surface_id,
            buffer_id: Cell::new(buffer_id),
            shm_cap: Cell::new(shm_cap),
            pixels: Cell::new(pixels),
            buf_w: Cell::new(w),
            buf_h: Cell::new(h),
            raster: RefCell::new(None),
            rect: Cell::new(rect),
            ch,
            atlas,
            renderer: RefCell::new(renderer),
            display,
            is_panel,
            is_lock,
            active: Cell::new(!is_panel),
            hovered: Cell::new(false),
            mouse: Cell::new(point(px(0.), px(0.))),
            modifiers: Cell::new(Modifiers::default()),
            appearance: Cell::new(WindowAppearance::Dark),
            fullscreen: Cell::new(false),
            maximized: Cell::new(false),
            title: RefCell::new(String::new()),
            input_handler: RefCell::new(None),
            on_input: RefCell::new(None),
            on_frame: RefCell::new(None),
            force_next: Cell::new(false),
            on_resize: RefCell::new(None),
            on_moved: RefCell::new(None),
            on_should_close: RefCell::new(None),
            on_close: RefCell::new(None),
            on_active: RefCell::new(None),
            on_hover: RefCell::new(None),
            on_appearance: RefCell::new(None),
            on_hit_test: RefCell::new(None),
            click_state: Cell::new((0, 0)),
            prev_list: RefCell::new(Vec::new()),
            prev_spans: RefCell::new(Vec::new()),
            diff_acc: RefCell::new(std::collections::HashMap::new()),
        })
    }

    pub fn surface_id(&self) -> u32 {
        self.surface_id
    }

    /// 锁屏窗（role=LOCK）。平台分发广播类事件时要优先给它。
    pub fn is_lock(&self) -> bool {
        self.is_lock
    }

    /// 当前是否处于活动态（compd 的焦点在它身上）。
    pub fn is_active(&self) -> bool {
        self.active.get()
    }

    pub fn rect(&self) -> Rect {
        self.rect.get()
    }

    /// 换一张 `w x h` 的后备缓冲（窗口 changed 尺寸时）。
    ///
    /// 与 Windows 的 redirection surface 重建、macOS backing store 重建同一个
    /// 动作：新 shm → 新 buffer 对象 → `surface::ATTACH` 换上去 → 销毁旧
    /// buffer。合成器按 buffer 尺寸确定"内容尺寸"，于是窗口涨到多大，内容
    /// 就铺到多大。
    ///
    /// 尺寸按 64px 向上取整：拖动边框时每 1px 都重开一块 2.4MB 的 shm 会把
    /// 分配器打碎，也会让拖动一顿一顿的。
    fn realloc(&self, w: u32, h: u32) {
        let bw = (w + 63) & !63;
        let bh = (h + 63) & !63;
        let cap = unsafe { libsystem::api::ipc_shm_create((bw as usize) * (bh as usize) * 4) };
        if cap < 0 {
            eprintln!("[forma] realloc: shm create failed ({cap}) for {bw}x{bh}");
            return;
        }
        let va = unsafe { libsystem::api::ipc_shm_map(cap) };
        if va <= 0 {
            eprintln!("[forma] realloc: shm map failed ({va})");
            unsafe { libsystem::api::ipc_shm_unmap(cap) };
            return;
        }
        let new_id = self.ch.borrow_mut().alloc_object();
        {
            let mut c = self.ch.borrow_mut();
            let body = [le32(bw), le32(bh), le32(bw), le32(1)].concat();
            if c.send(
                buffer::CREATE_GBUF,
                new_id,
                flags::HAS_CAP,
                &body,
                &[cap as u32],
            )
            .is_err()
            {
                eprintln!("[forma] realloc: buffer create failed");
                unsafe { libsystem::api::ipc_shm_unmap(cap) };
                return;
            }
            let _ = c.send(surface::ATTACH, self.surface_id, 0, &le32(new_id), &[]);
        }
        // 旧 buffer 换下来之后才能销毁：compd 的请求是串行处理的，此刻它已经
        // 不会再按旧 buffer 采样。
        let old_id = self.buffer_id.get();
        let old_cap = self.shm_cap.get();
        let _ = self
            .ch
            .borrow_mut()
            .send(buffer::DESTROY, old_id, 0, &[], &[]);
        unsafe { libsystem::api::ipc_shm_unmap(old_cap) };
        self.buffer_id.set(new_id);
        self.shm_cap.set(cap);
        self.pixels.set(va as *mut u32);
        self.buf_w.set(bw);
        self.buf_h.set(bh);
        // 新缓冲是空的：光栅器与上一帧列表作废，下一帧整窗重画。
        *self.raster.borrow_mut() = None;
        self.prev_list.borrow_mut().clear();
        self.prev_spans.borrow_mut().clear();
        eprintln!("[forma] realloc buffer -> {bw}x{bh} (cap {cap})");
    }

    /// 把 Scene 画进**自己的后备缓冲**，然后 DAMAGE + COMMIT。
    ///
    /// 这是 Windows（redirection surface）与 macOS（backing store）的分工：
    /// 应用用自己那张画布把一帧画好，合成器只把它当纹理采样一次。以前这里
    /// 是"编码显示列表 → 交给 compd 光栅"，合成器每帧的成本等于窗口面积，
    /// 它一忙指针就跟着卡、点一下要等好几帧。
    fn present(&self, scene: &Scene) {
        let mut renderer = self.renderer.borrow_mut();
        let (pw, ph) = renderer.size();
        // 布局尺寸可能比后备缓冲大（窗口矩形带服务端标题栏）：缓冲是权威，
        // 超出的部分不画也不报 damage。曾经照着布局尺寸回写，越界一个页
        // 就是 ring-3 #PF，整个应用无声退出（终端"打一个字就没了"）。
        let w = pw.min(self.buf_w.get());
        let h = ph.min(self.buf_h.get());
        if w == 0 || h == 0 {
            return;
        }
        let Some(list) = renderer.encode(scene) else {
            println!("[forma] scene encode returned None");
            return;
        };
        if list.is_empty() {
            return;
        }
        // damage：跟上一帧做多重集差分，把变了的图元包围盒并起来。
        //
        // 元素树每帧重建，图元**条数**会随内容增减（终端里空白行不生成
        // run、光标遮挡一格就少一段）。按位置逐个比，第一条对不上就只好
        // 整窗重画——终端每敲一个字都要重光栅 980×620。这里把每个图元折成
        // 稳定指纹（tag + 量化包围盒 + 内容哈希），前后两帧做计数差分，
        // 与条数、顺序无关。
        let new_spans = renderer.spans().clone();
        // 排障：把本帧显示列表的"占用图"打成 24×14 网格。某块区域如果客户端
        // 只画了一遍，这里应当是稀疏的；如果"窗口里多出一块内容"，看这张图
        // 就能分清是显示列表真的画了两遍（客户端 bug），还是缓冲没刷新。
        if crate::platform::FormaPlatform::take_op_dump() {
            const GX: usize = 24;
            const GY: usize = 14;
            let mut grid = [[0u8; GX]; GY];
            for sp in new_spans.iter() {
                let r = sp.2;
                let cx = ((r[0] + r[2] * 0.5) / w.max(1) as f32 * GX as f32) as i32;
                let cy = ((r[1] + r[3] * 0.5) / h.max(1) as f32 * GY as f32) as i32;
                if cx >= 0 && (cx as usize) < GX && cy >= 0 && (cy as usize) < GY {
                    let c = &mut grid[cy as usize][cx as usize];
                    *c = c.saturating_add(1);
                }
            }
            eprintln!("[forma] opmap ops={} buf={}x{}", new_spans.len(), self.buf_w.get(), self.buf_h.get());
            // 残影排查：把右侧正文区的图元按 y 排一下，看显示列表里是否真的
            // 多了一份内容（多份 = 客户端画了两遍；没有 = 缓冲没被重画）。
            let mut greg: Vec<(f32, f32, f32, f32)> = Vec::new();
            for sp in new_spans.iter() {
                let r = sp.2;
                if r[0] + r[2] > 560.0 && r[1] + r[3] > 240.0 && r[1] < 480.0 {
                    greg.push((r[0], r[1], r[2], r[3]));
                }
            }
            greg.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(core::cmp::Ordering::Equal));
            eprintln!("[forma] gregion n={}", greg.len());
            for (i, r) in greg.iter().enumerate().take(20) {
                eprintln!("[forma] g{i} x={:.0} y={:.0} w={:.0} h={:.0}", r.0, r.1, r.2, r.3);
            }
            for row in grid.iter() {
                let mut line = String::with_capacity(GX + 8);
                line.push_str("[forma] |");
                for &c in row.iter() {
                    line.push(match c {
                        0 => '.',
                        1..=9 => char::from_digit(c as u32, 10).unwrap_or('?'),
                        _ => '#',
                    });
                }
                line.push('|');
                eprintln!("{line}");
            }
        }
        let mut dirty: Option<[f32; 4]> = None;
        {
            let mut acc = self.diff_acc.borrow_mut();
            acc.clear();
            for sp in new_spans.iter() {
                let k = op_key(&list, sp.0, sp.1, sp.2);
                let e = acc.entry(k).or_insert((0isize, sp.2));
                e.0 += 1;
            }
            {
                let prev = self.prev_list.borrow();
                let prev_spans = self.prev_spans.borrow();
                for sp in prev_spans.iter() {
                    let k = op_key(&prev, sp.0, sp.1, sp.2);
                    let e = acc.entry(k).or_insert((0isize, sp.2));
                    e.0 -= 1;
                }
            }
            for (_k, (n, rect)) in acc.iter() {
                if *n != 0 {
                    dirty = union_rect(dirty, Some(*rect));
                }
            }
        }
        *self.prev_list.borrow_mut() = list;
        *self.prev_spans.borrow_mut() = new_spans;
        // 整帧没有任何图元变化：不画、不发。
        let Some([dx, dy, dw, dh]) = dirty else {
            return;
        };
        // 光栅矩形与 DAMAGE 矩形必须是**同一个整数矩形**：光栅多写的像素
        // 合成器不知道（不呈现），下的 DAMAGE 多报的像素没人画（脏但不更新）。
        let rx = dx.max(0.0).floor().min(w as f32) as u32;
        let ry = dy.max(0.0).floor().min(h as f32) as u32;
        let rx2 = ((dx + dw).ceil() as i64).clamp(0, w as i64) as u32;
        let ry2 = ((dy + dh).ceil() as i64).clamp(0, h as i64) as u32;
        if rx2 <= rx || ry2 <= ry {
            return;
        }
        let (rx, ry, rw, rh) = (rx, ry, rx2 - rx, ry2 - ry);

        // ---- 本地光栅：只重画这块，其余像素沿用上一帧 ----
        //
        // 后备缓冲是"窗口的备份存储"（RedirectionSurface）：它必须**始终**
        // 完整有效——合成器每次按整窗采样它。所以：
        //   · 缓冲没变（同一块 pixmap）→ 只重画脏块，其余像素是上一帧留下的，
        //     仍然正确；
        //   · 缓冲重建（窗口尺寸变了 / 第一次画）→ 新 pixmap 是空的，
        //     必须**整窗重画**，否则重建后第一次提交会拿半张空缓冲上屏
        //     （用户看到的"窗口框架动了、内容半天不动"）。
        let (rx, ry, rw, rh) = {
            let mut slot = self.raster.borrow_mut();
            let stale = slot.as_ref().map_or(true, |r| r.size() != (w, h));
            if stale {
                *slot = scene::Raster::new(w, h);
            }
            // 应用侧显式要求整窗重画（换字号/字体/底色这类全局布局变更）。
            if stale || crate::platform::FormaPlatform::take_full_repaint() {
                eprintln!("[forma] full frame {w}x{h}");
                (0u32, 0u32, w, h)
            } else {
                (rx, ry, rw, rh)
            }
        };
        {
            let mut slot = self.raster.borrow_mut();
            let Some(r) = slot.as_mut() else { return };
            let Some(ops) = scene::decode(self.prev_list.borrow().as_slice()) else {
                return;
            };
            r.begin_frame(Some((rx as f32, ry as f32, rw as f32, rh as f32)));
            r.draw(&ops);
            // premultiplied RGBA → 0x00RRGGBB，只回写这一块。
            // 逐像素 a.max(1) 除法换成 256 项倒数表（同 compd 原来那段）：
            // 半透明的像素按 source-over 叠在**缓冲里已有的**像素上，
            // a==0 的像素保留原值（这块这次没画到）。
            let src = r.data();
            // 光栅器的 pixmap 尺寸是**本帧 frame 尺寸**，与后备缓冲尺寸可以
            // 不同（窗口 resize 后缓冲按 64px 取整会更大），两边的 stride 必须
            // 分开算，否则越界读。
            let (rsw, rsh) = r.size();
            let src_stride = rsw as usize;
            let stride = self.buf_w.get() as usize;
            let dst = unsafe {
                core::slice::from_raw_parts_mut(
                    self.pixels.get(),
                    stride * self.buf_h.get() as usize,
                )
            };
            let mut inv = [0u32; 256];
            for a in 1..256u32 {
                inv[a as usize] = (255u32 << 16) / a;
            }
            for y in ry..(ry + rh).min(rsh) {
                let row = y as usize * stride;
                let srow = y as usize * src_stride;
                for x in rx..(rx + rw).min(rsw) {
                    let i = row + x as usize;
                    let s4 = (srow + x as usize) * 4;
                    let a = src[s4 + 3] as u32;
                    if a == 255 {
                        dst[i] = ((src[s4] as u32) << 16) | ((src[s4 + 1] as u32) << 8) | src[s4 + 2] as u32;
                    } else if a != 0 {
                        let k = inv[a as usize];
                        let sr = ((src[s4] as u32 * k) >> 16).min(255);
                        let sg = ((src[s4 + 1] as u32 * k) >> 16).min(255);
                        let sb = ((src[s4 + 2] as u32 * k) >> 16).min(255);
                        let d = dst[i];
                        let ia = 255 - a;
                        let dr = (d >> 16) & 0xff;
                        let dg = (d >> 8) & 0xff;
                        let db = d & 0xff;
                        dst[i] = (((sr * a + dr * ia) / 255) << 16)
                            | (((sg * a + dg * ia) / 255) << 8)
                            | ((sb * a + db * ia) / 255);
                    }
                }
            }
        }
        // ---- 交付：damage 矩形 + 帧边界。像素已经在缓冲里，合成器只采样。----
        // 报的矩形与上面光栅的矩形**必须**是同一个整数矩形：光栅多写的像素
        // 合成器不知道，多报的像素没人画。
        {
            let mut p = Vec::with_capacity(16);
            for v in [rx, ry, rw, rh] {
                p.extend_from_slice(&v.to_le_bytes());
            }
            let _ = self.ch.borrow_mut().send(surface::DAMAGE, self.surface_id, 0, &p, &[]);
        }
        let _ = self
            .ch
            .borrow_mut()
            .send(surface::COMMIT, self.surface_id, flags::FRAME_BOUNDARY, &[], &[]);
    }

    /// 平台事件循环收到 wire 消息后转发到窗口。
    pub fn handle_message(&self, op: u16, payload: &[u8]) {
        match op {
            // 拖放落点（§6.13）：合成器已经把文本派过来，坐标是窗口局部。
            // 应用装 sink 就接；没装就是"这扇窗不收拖放"，事件丢掉。
            data::EV_DROP => {
                if payload.len() >= 12 {
                    let x = i32::from_le_bytes(payload[0..4].try_into().unwrap());
                    let y = i32::from_le_bytes(payload[4..8].try_into().unwrap());
                    let n = u32::from_le_bytes(payload[8..12].try_into().unwrap()) as usize;
                    if payload.len() >= 12 + n {
                        let text = String::from_utf8_lossy(&payload[12..12 + n]).to_string();
                        let sink = DROP_SINK.with(|s| s.borrow_mut().take());
                        if let Some(f) = sink {
                            f(x, y, &text);
                            DROP_SINK.with(|s| *s.borrow_mut() = Some(f));
                        }
                    }
                }
            }
            // 拖放悬停（落点侧）：高亮由本应用自己画，这里只翻标志位 + 重绘。
            data::EV_DRAG_OVER => {
                let on = payload.first().map(|b| *b != 0).unwrap_or(false);
                DRAG_OVER.store(on, core::sync::atomic::Ordering::Relaxed);
                // 视觉变化必须上屏，但**不能在这里同步重画**（重入 gpui 会
                // 卡死整段拖放）：只挂个标志，下一次 `request_frame` 用
                // `force_render` 把它画出来。
                self.force_next.set(true);
            }
            // 拖放结束（源侧）：落点收没收。
            data::EV_DRAG_END => {
                let ok = payload.first().map(|b| *b != 0).unwrap_or(false);
                let sink = DRAG_END_SINK.with(|s| s.borrow_mut().take());
                if let Some(f) = sink {
                    f(ok);
                    DRAG_END_SINK.with(|s| *s.borrow_mut() = Some(f));
                }
            }
            // 合成器点中了标题栏的关闭框：这是**请求**，客户端决定关不关。
            // 以前这里什么都不做，X 点了等于没点（用户看到"窗口关不掉"），
            // 进程退出后窗口也留在屏上。
            window::EV_CLOSE_REQUEST => {
                // 不要在这里同步调 gpui 的 `on_close`：它内部走
                // `WindowHandle::update`，而我们正处在平台事件循环里（App 的
                // 借用栈还没退出来），实测会在这里卡死——窗口既没被摘掉，
                // 后面的 DESTROY/QUIT 也永远走不到，表现就是"点了 X 什么都不
                // 发生、进程还活着"。单窗口应用的关闭语义就是"销毁窗口 + 退出
                // 进程"，直接做这两件事，Drop 里会发 GOODBYE 让 compd 回收。
                let _ = self.ch.borrow_mut().send(window::DESTROY, self.id, 0, &[], &[]);
                QUIT.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            seat::EV_POINTER_MOTION => {
                if payload.len() >= 8 {
                    let x = i32::from_le_bytes(payload[0..4].try_into().unwrap());
                    let y = i32::from_le_bytes(payload[4..8].try_into().unwrap());
                    store_pointer(x, y);
                    self.mouse.set(point(px(x as f32), px(y as f32)));
                    self.emit_input(PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: self.mouse.get(),
                        pressed_button: None,
                        modifiers: self.modifiers.get(),
                    }));
                }
            }
            seat::EV_POINTER_BUTTON => {
                if payload.len() >= 16 {
                    let button = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                    let pressed = u32::from_le_bytes(payload[4..8].try_into().unwrap()) != 0;
                    let x = i32::from_le_bytes(payload[8..12].try_into().unwrap());
                    let y = i32::from_le_bytes(payload[12..16].try_into().unwrap());
                    let pos = point(px(x as f32), px(y as f32));
                    store_pointer(x, y);
                    self.mouse.set(pos);
                    let mb = match button {
                        1 => MouseButton::Left,
                        2 => MouseButton::Right,
                        3 => MouseButton::Middle,
                        _ => MouseButton::Left,
                    };
                    let (count, last) = self.click_state.get();
                    let now = now_ms();
                    let count = if now.saturating_sub(last) < 400 { count + 1 } else { 1 };
                    self.click_state.set((count, now));
                    if pressed {
                        self.emit_input(PlatformInput::MouseDown(gpui::MouseDownEvent {
                            button: mb,
                            position: pos,
                            modifiers: self.modifiers.get(),
                            click_count: count as usize,
                            first_mouse: false,
                        }));
                    } else {
                        self.emit_input(PlatformInput::MouseUp(gpui::MouseUpEvent {
                            button: mb,
                            position: pos,
                            modifiers: self.modifiers.get(),
                            click_count: count as usize,
                        }));
                    }
                }
            }
            seat::EV_POINTER_ENTER => {
                self.hovered.set(true);
                if let Some(cb) = self.on_hover.borrow_mut().as_mut() {
                    cb(true);
                }
            }
            seat::EV_POINTER_LEAVE => {
                self.hovered.set(false);
                if let Some(cb) = self.on_hover.borrow_mut().as_mut() {
                    cb(false);
                }
                self.emit_input(PlatformInput::MouseExited(gpui::MouseExitEvent {
                    position: self.mouse.get(),
                    modifiers: self.modifiers.get(),
                    pressed_button: None,
                }));
            }
            seat::EV_POINTER_AXIS => {
                if payload.len() >= 8 {
                    let axis = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                    let delta = i32::from_le_bytes(payload[4..8].try_into().unwrap());
                    let d = if axis == 0 {
                        gpui::ScrollDelta::Lines(point(0.0, delta as f32 / 3.0))
                    } else {
                        gpui::ScrollDelta::Lines(point(delta as f32 / 3.0, 0.0))
                    };
                    self.emit_input(PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                        position: self.mouse.get(),
                        delta: d,
                        modifiers: self.modifiers.get(),
                        touch_phase: gpui::TouchPhase::Moved,
                    }));
                }
            }
            seat::EV_KEYBOARD_MODIFIERS => {
                if payload.len() >= 4 {
                    let m = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                    let mut mods = Modifiers::default();
                    mods.shift = m & 1 != 0;
                    mods.control = m & 2 != 0;
                    mods.alt = m & 4 != 0;
                    mods.platform = m & 8 != 0;
                    self.modifiers.set(mods);
                    // 原始字节 sink 拿不到 Keystroke，Ctrl+Shift+C/V 这类组合
                    // 只能靠这份全局快照判断 Shift 是否按下。
                    crate::platform::FormaPlatform::set_modifiers(crate::platform::ModsSnapshot {
                        control: mods.control,
                        shift: mods.shift,
                        alt: mods.alt,
                        platform: mods.platform,
                    });
                    self.emit_input(PlatformInput::ModifiersChanged(
                        gpui::ModifiersChangedEvent {
                            modifiers: mods,
                            capslock: Capslock::default(),
                        },
                    ));
                }
            }
            seat::EV_KEYBOARD_KEY => {
                // 载荷 {len:u32, bytes...}：compd 解码后的字节流。
                if payload.len() >= 4 {
                    let n = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
                    let bytes: Vec<u8> =
                        payload[4..(4 + n).min(payload.len())].to_vec();
                    // 键盘 grab 的持有窗口优先：grab 的意义就是"焦点飘走了按键
                    // 也回到我这儿"（`seat::KEY_GRAB`）。这条路径把字节转交给
                    // 那个窗口自己的 gpui 输入分发，不依赖它当前是否带焦点位。
                    if let Some(rc) = crate::platform::key_grab_target() {
                        if !std::ptr::eq(std::rc::Rc::as_ptr(&rc), self as *const Self) {
                            rc.deliver_keys(&bytes);
                            return;
                        }
                    }
                    self.deliver_keys(&bytes);
                }
            }
            window::EV_CONFIGURE => {
                // 位置/尺寸变化。尺寸变大时**换一张更大的后备缓冲**：窗口是
                // 容器，内容是它里面的一块，窗口长到哪内容就跟到哪（Windows
                // 的 redirection surface / macOS 的 backing store 都是随窗口
                // 重建的）。以前这里把尺寸钳到初始缓冲，于是拖大窗口只有
                // 框架动、内容永远停在原尺寸。
                if payload.len() >= 16 {
                    let x = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                    let mut y = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                    let mut w = u32::from_le_bytes(payload[8..12].try_into().unwrap());
                    let mut h = u32::from_le_bytes(payload[12..16].try_into().unwrap());
                    // compd 的 EV_CONFIGURE 给的是**整个窗口**（含 SSD 标题栏）。
                    // 客户端要的是客户区（Windows 的 WM_SIZE / macOS 的
                    // contentView.bounds 都给客户区）：不减掉标题栏，应用会按
                    // "窗口高"去排版，底边 28px 永远被窗口裁掉（终端最后几行
                    // 半个字看不见、内容按窗口高算格网却又少一行）。
                    //
                    // 全屏例外：全屏窗口**没有** SSD 标题栏（compd 的 present
                    // 对 FULLSCREEN 窗整个跳过 bar/圆点/外框），客户区就是整个
                    // 输出。不减这一下，全屏时缓冲永远比屏幕矮一条 bar，直扫
                    // 的"缓冲盖满屏幕"条件永远不成立（§4.3 就永远进不去）。
                    let mut st = 0u32;
                    if payload.len() >= 20 {
                        st = u32::from_le_bytes(payload[16..20].try_into().unwrap());
                    }
                    let is_full = st & window::state::FULLSCREEN != 0;
                    self.fullscreen.set(is_full);
                    // 全屏与**锁屏**都没有 SSD 标题栏：锁窗由 compd 强制整屏、
                    // 无装饰（`role=LOCK` → `deco=NONE`），客户区就是整个输出。
                    // 漏掉锁窗这一条，客户区永远矮 28px，屏幕底部留一条黑边，
                    // 而锁屏是整屏不透明的，黑边一眼就看得见。
                    let bar = if self.is_panel || self.is_lock || is_full { 0 } else { TITLEBAR_H };
                    if bar > 0 {
                        if h > bar {
                            h -= bar;
                        }
                        y = y.saturating_add(bar);
                    }
                    if self.is_panel {
                        w = w.min(self.buf_w.get());
                        h = h.min(self.buf_h.get());
                    }
                    if w > 0 && h > 0 && (w > self.buf_w.get() || h > self.buf_h.get()) {
                        self.realloc(w, h);
                    }
                    if w > 0 && h > 0 && (w != self.rect.get().w || h != self.rect.get().h) {
                        let mut r = self.rect.get();
                        r.w = w.min(self.buf_w.get());
                        r.h = h.min(self.buf_h.get());
                        self.rect.set(r);
                        self.renderer.borrow_mut().resize(r.w, r.h);
                        // 尺寸变了：光栅与上一帧列表作废，下一帧整窗重画。
                        *self.raster.borrow_mut() = None;
                        self.prev_list.borrow_mut().clear();
                        self.prev_spans.borrow_mut().clear();
                    }
                    if let Some(cb) = self.on_resize.borrow_mut().as_mut() {
                        cb(size(px(w as f32), px(h as f32)), 1.0);
                    }
                    if x != self.rect.get().x || y != self.rect.get().y {
                        if let Some(cb) = self.on_moved.borrow_mut().as_mut() {
                            cb();
                        }
                    }
                    // 尺寸/位置变了，立刻要一帧（§6.19）。gpui 的重绘是
                    // invalidator 驱动的：只改 rect + resize renderer，若没人
                    // notify，它会一直等到下一次真实输入才重画——观感就是
                    // "窗口大了，内容过很久才跟着变"。置 force 标志，平台
                    // tick 下一次 `request_frame()` 就带 `force_render` 真重画。
                    // 不能在消息分发里同步调 frame 回调（那是重入 gpui，§6.15）。
                    self.force_next.set(true);
                }
            }
            // buffer 释放闭环：compd 已把这帧的像素采进扫描输出，这块 shm
            // 里的内容"用完"了，可以再画或换掉。单缓冲应用现在是"提交就继续
            // 画"，收到这条只记账；将来要做多缓冲 / 限制在飞帧数，闸门就装在
            // 这里（等到 release 再复用那块 buffer）。
            buffer::EV_RELEASE => {
                let n = BUF_RELEASES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if n == 1 || n % 240 == 0 {
                    eprintln!("[forma] buffer release x{n}");
                }
            }
            _ => {}
        }
    }

    fn emit_input(&self, input: PlatformInput) {
        if let Some(cb) = self.on_input.borrow_mut().as_mut() {
            let _ = cb(input);
        }
    }
}

impl HasWindowHandle for FormaWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        Err(HandleError::NotSupported)
    }
}

impl HasDisplayHandle for FormaWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        Err(HandleError::NotSupported)
    }
}

impl FormaWindow {
    /// 改窗口标题：`&self` 版本。平台侧的 `set_title` 拿到的是 `&mut` 句柄，
    /// 但它只是 `Rc<FormaWindow>` 的一层包装——`Rc::get_mut` 在任何别的地方
    /// 还持有强引用时就会失败（实际就是这样），标题永远发不出去，任务栏里
    /// 只能看到"窗口 N"。
    /// 指针 grab + 限制（§1.4）：拖动选区 / 拖滚动条时用。矩形是**客户区
    /// 局部坐标**，平台换算成屏幕坐标后发给 compd（正文区那一块），此后
    /// 指针被夹在里面、motion 只投给本进程——同 Win32 的 `SetCapture` +
    /// `ClipCursor`。松开鼠标时 compd 会隐式结束，也可以主动调
    /// `release_pointer`。
    pub fn grab_pointer(&self, x0: u32, y0: u32, x1: u32, y1: u32) {
        let r = self.rect.get();
        let (sx, sy) = (r.x, r.y);
        let mut body = Vec::with_capacity(24);
        body.extend_from_slice(&1u32.to_le_bytes()); // flags: bit0 = confine
        body.extend_from_slice(&self.surface_id.to_le_bytes());
        body.extend_from_slice(&(sx + x0).to_le_bytes());
        body.extend_from_slice(&(sy + y0).to_le_bytes());
        body.extend_from_slice(&x1.saturating_sub(x0).max(1).to_le_bytes());
        body.extend_from_slice(&y1.saturating_sub(y0).max(1).to_le_bytes());
        let _ = self.ch.borrow_mut().send(seat::GRAB, 0, 0, &body, &[]);
    }

    /// 结束指针 grab（`seat::UNGRAB`）。
    pub fn release_pointer(&self) {
        let _ = self.ch.borrow_mut().send(seat::UNGRAB, 0, 0, &[], &[]);
    }

    /// 键盘 grab（`seat::KEY_GRAB`）：此后所有按键都投给本进程，不看焦点。
    /// `exclusive` 为真时连合成器的系统快捷键（Alt+Tab、Alt+1..4）也让路，
    /// 客户端拿到的就是原始键流。弹出菜单/模态对话框/输入法式场景用。
    pub fn key_grab(&self, exclusive: bool) {
        let flags = if exclusive { 1u32 } else { 0 };
        let _ = self.ch.borrow_mut().send(seat::KEY_GRAB, 0, 0, &flags.to_le_bytes(), &[]);
    }

    /// 结束键盘 grab（`seat::KEY_UNGRAB`）。
    pub fn key_ungrab(&self) {
        let _ = self.ch.borrow_mut().send(seat::KEY_UNGRAB, 0, 0, &[], &[]);
    }

    /// 开始拖放（`data::START_DRAG`）：把一段文本当成拖拽载荷交给合成器，
    /// 之后由它负责落点高亮与松手派发。同 Wayland 的 `start_drag`。
    pub fn start_drag(&self, text: &str) {
        let mut body = Vec::with_capacity(4 + text.len());
        body.extend_from_slice(&(text.len() as u32).to_le_bytes());
        body.extend_from_slice(text.as_bytes());
        let _ = self.ch.borrow_mut().send(data::START_DRAG, 0, 0, &body, &[]);
    }

    /// 显式销毁本窗口（`window::DESTROY`）。
    /// `Window::remove_window()` 只是 gpui 侧的标记，平台只在收到
    /// `EV_CLOSE_REQUEST`（点标题栏 ×）时代发 DESTROY；应用自己关窗
    /// （弹窗的关闭按钮、Esc）必须走这里，否则窗口会留在屏上。
    pub fn destroy(&self) {
        let _ = self.ch.borrow_mut().send(window::DESTROY, self.id, 0, &[], &[]);
    }

    /// 把 compd 送来的按键字节分发给本窗口的 gpui 输入。键盘 grab 生效时
    /// 平台会把别的窗口收到的字节转交给持有者，走的就是这条路径。
    pub(crate) fn deliver_keys(&self, bytes: &[u8]) {
        let sink = RAW_KEY_SINK.with(|s| s.borrow_mut().take());
        if let Some(mut f) = sink {
            f(bytes);
            RAW_KEY_SINK.with(|s| *s.borrow_mut() = Some(f));
            return;
        }
        let mods = self.modifiers.get();
        // 批次里可能夹着 UTF-8 多字节（德语 `ü` = C3 BC，§6.27）。以前是
        // **逐字节**喂 `byte_to_keystroke`，0xC3/0xBC 都映射不出 key，等于把
        // 非 ASCII 整段静默吞掉——布局切到 de-qwertz 后打 ü 屏上什么都不出，
        // 就是这个原因，不是字体也不是 tty。
        let mut i = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b < 0x80 {
                if let Some(keystroke) = byte_to_keystroke(b, mods) {
                    self.emit_input(PlatformInput::KeyDown(gpui::KeyDownEvent {
                        keystroke,
                        is_held: false,
                        prefer_character_input: true,
                    }));
                }
                i += 1;
                continue;
            }
            // 按首字节推前缀长度；解不出来就前进 1 字节，脏字节不能卡住整批。
            let n = match b {
                0xC0..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF7 => 4,
                _ => 1,
            };
            let end = (i + n).min(bytes.len());
            let ch = std::str::from_utf8(&bytes[i..end])
                .ok()
                .and_then(|s| s.chars().next());
            match ch {
                Some(ch) => {
                    let text = ch.to_string();
                    self.emit_input(PlatformInput::KeyDown(gpui::KeyDownEvent {
                        keystroke: gpui::Keystroke {
                            modifiers: mods,
                            key: text.clone(),
                            key_char: Some(text),
                        },
                        is_held: false,
                        prefer_character_input: true,
                    }));
                    i = end;
                }
                None => i += 1,
            }
        }
    }

    /// 设窗口图标（§11.8）：`SET_ICON` 原样发图像字节，合成器存下来转给外壳。
    /// 上限与协议一致（`window::ICON_MAX`），客户端超了这里先截。
    pub fn icon_set(&self, bytes: &[u8]) {
        let n = bytes.len().min(window::ICON_MAX);
        if n == 0 {
            return;
        }
        let _ = self
            .ch
            .borrow_mut()
            .send(window::SET_ICON, self.id, 0, &bytes[..n], &[]);
    }

    /// 把窗口挪到另一个虚拟桌面（§6.26）：只改归属，几何/状态原样。
    /// 合成器立刻重合成那块（移出当前桌面=擦掉，移进=画上），焦点的处置
    /// 由合成器决定（挪走焦点窗时交给同桌面 z 最高的那扇）。
    pub fn move_to_workspace(&self, ws: u32) {
        let _ = self
            .ch
            .borrow_mut()
            .send(window::MOVE_TO_WORKSPACE, self.id, 0, &ws.to_le_bytes(), &[]);
    }

    pub fn title_set(&self, title: &str) {
        *self.title.borrow_mut() = title.to_string();
        let _ = self
            .ch
            .borrow_mut()
            .send(window::SET_TITLE, self.id, 0, title.as_bytes(), &[]);
    }

    /// Called by the platform event loop every tick: fire the app's frame callback
    /// (GPUI schedules its render task from `on_request_frame`).
    pub fn request_frame(&self) {
        // 有一帧被"预先要求强制重画"（异步事件改了应用看不见的状态，
        // 比如拖放悬停）：这一 tick 就用 `force_render`，然后清标志。
        // **不能在消息分发里同步调 frame 回调**——那是重入 gpui，
        // 真机上表现为整段拖放期间应用与顶栏一起冻住（§6.15）。
        let force = self.force_next.replace(false);
        let mut cb = self.on_frame.borrow_mut();
        if let Some(f) = cb.as_mut() {
            // require_presentation 必须为 false：置 true 时 gpui 会在每个 tick
            // （2ms 一次）把**缓存的场景**重发一遍，编码 + 逐图元比对白跑 500 次
            // 每秒，空闲时也在烧 CPU。只有 invalidator 变脏时它才真的重画。
            f(RequestFrameOptions {
                require_presentation: false,
                force_render: force,
            });
        }
    }

    /// 平台侧有外部状态变了（窗口列表），必须重排一次，哪怕 app 自己没 notify。
    pub fn request_frame_force(&self) {
        let mut cb = self.on_frame.borrow_mut();
        if let Some(f) = cb.as_mut() {
            f(RequestFrameOptions {
                require_presentation: false,
                force_render: true,
            });
        }
    }

    /// §4.1：输出缩放变了。像素缓冲尺寸不变，但**逻辑**尺寸（物理 / 新 scale）
    /// 变了，必须让 gpui 走一遍 resize——它只认 `on_resize` 那条路，光
    /// `force_render` 会沿用缓存布局，画面不动。本地光栅缓存同时清掉。
    pub fn notify_scale_changed(&self) {
        let k = crate::platform::scale();
        let r = self.rect.get();
        // 不在这里清 `raster`：那是"后备缓冲换了"才该做的事，尺寸没变时清掉
        // 会让图集里的贴图与其缓存尺寸对不上（图标只画出半截）。缩放只要求
        // 重新排版 + 重画，缓存按新尺寸自然失效。
        if let Some(cb) = self.on_resize.borrow_mut().as_mut() {
            cb(size(px(r.w as f32 / k), px(r.h as f32 / k)), k);
        }
        self.request_frame_force();
    }
}
impl PlatformWindow for FormaWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        // §4.1：rect 是**物理**像素（合成器的坐标系），gpui 要逻辑像素。
        let k = crate::platform::scale();
        Bounds {
            origin: point(px(self.rect.get().x as f32 / k), px(self.rect.get().y as f32 / k)),
            size: size(px(self.rect.get().w as f32 / k), px(self.rect.get().h as f32 / k)),
        }
    }

    fn is_maximized(&self) -> bool {
        self.maximized.get()
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(self.bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        let k = crate::platform::scale();
        size(px(self.rect.get().w as f32 / k), px(self.rect.get().h as f32 / k))
    }

    fn resize(&mut self, new_size: Size<Pixels>) {
        // 布局主动改尺寸（逻辑像素）→ 物理像素 = 逻辑 × scale。
        let k = crate::platform::scale();
        let want_w = (new_size.width.as_f32() * k).max(1.0) as u32;
        let want_h = (new_size.height.as_f32() * k).max(1.0) as u32;
        if want_w > self.buf_w.get() || want_h > self.buf_h.get() {
            self.realloc(want_w, want_h);
        }
        let w = want_w.min(self.buf_w.get());
        let h = want_h.min(self.buf_h.get());
        if w == self.rect.get().w && h == self.rect.get().h {
            return;
        }
        let mut r = self.rect.get();
        r.w = w;
        r.h = h;
        self.rect.set(r);
        self.renderer.borrow_mut().resize(w, h);
        // 后备缓冲换了尺寸：本地光栅器与上一帧列表都作废，下一帧整窗重画。
        *self.raster.borrow_mut() = None;
        self.prev_list.borrow_mut().clear();
        self.prev_spans.borrow_mut().clear();
        // wire 侧：重建 buffer（compd 的 buffer 尺寸不可变）——这里先只发
        // window 的几何变更请求，surface/buffer 保持旧尺寸（dock 固定）。
        let body = [le32(self.rect.get().x), le32(self.rect.get().y), le32(w), le32(h)].concat();
        let _ = self
            .ch
            .borrow_mut()
            .send(window::MOVE_REQUEST, self.id, 0, &body, &[]);
        if let Some(cb) = self.on_resize.borrow_mut().as_mut() {
            cb(size(px(w as f32 / k), px(h as f32 / k)), k);
        }
    }

    fn scale_factor(&self) -> f32 {
        crate::platform::scale()
    }

    fn appearance(&self) -> WindowAppearance {
        self.appearance.get()
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.display.clone())
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.mouse.get()
    }

    fn modifiers(&self) -> Modifiers {
        self.modifiers.get()
    }

    fn capslock(&self) -> Capslock {
        Capslock::default()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        *self.input_handler.borrow_mut() = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.input_handler.borrow_mut().take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        None
    }

    fn activate(&self) {
        let _ = self
            .ch
            .borrow_mut()
            .send(window::FOCUS, self.id, 0, &[], &[]);
        self.active.set(true);
    }

    fn is_active(&self) -> bool {
        self.active.get()
    }

    fn is_hovered(&self) -> bool {
        self.hovered.get()
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn set_title(&mut self, title: &str) {
        self.title_set(title);
    }

    fn set_background_appearance(&self, _bg: WindowBackgroundAppearance) {}

    fn minimize(&self) {}

    fn zoom(&self) {}

    fn toggle_fullscreen(&self) {
        self.fullscreen.set(!self.fullscreen.get());
    }

    fn is_fullscreen(&self) -> bool {
        self.fullscreen.get()
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        *self.on_frame.borrow_mut() = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        *self.on_input.borrow_mut() = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        *self.on_active.borrow_mut() = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        *self.on_hover.borrow_mut() = Some(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        *self.on_resize.borrow_mut() = Some(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        *self.on_moved.borrow_mut() = Some(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        *self.on_should_close.borrow_mut() = Some(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        *self.on_hit_test.borrow_mut() = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        *self.on_close.borrow_mut() = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        *self.on_appearance.borrow_mut() = Some(callback);
    }

    fn draw(&self, scene: &Scene) {
        self.present(scene);
    }

    fn sprite_atlas(&self) -> std::sync::Arc<dyn PlatformAtlas> {
        self.atlas.clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn gpu_specs(&self) -> Option<gpui::GpuSpecs> {
        None
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}

    fn insets(&self) -> WindowInsets {
        WindowInsets::default()
    }

    fn window_controls(&self) -> WindowControls {
        WindowControls::default()
    }

    fn window_decorations(&self) -> Decorations {
        if self.is_panel {
            Decorations::Client { tiling: gpui::Tiling::default() }
        } else {
            Decorations::Server
        }
    }

    fn inner_window_bounds(&self) -> WindowBounds {
        self.window_bounds()
    }

    fn request_decorations(&self, _decorations: WindowDecorations) {}

    fn start_window_move(&self) {
        let _ = self
            .ch
            .borrow_mut()
            .send(window::MOVE_REQUEST, self.id, 0, &[], &[]);
    }

    fn start_window_resize(&self, _edge: ResizeEdge) {}

    fn map_window(&mut self) -> Result<()> {
        Ok(())
    }

    fn play_system_bell(&self) {}

} 

#[allow(dead_code)]
fn _use(_: ExternalDragPayload) {}

/// compd 的键盘事件是"解码后的字节流"（ASCII + 控制字节），这里把单字节
/// 还原成 gpui 的 `Keystroke`。修饰键前缀按 gpui 的解析语法拼。
fn byte_to_keystroke(b: u8, mods: Modifiers) -> Option<gpui::Keystroke> {
    let key = match b {
        b'\n' | b'\r' => "enter",
        0x08 => "backspace",
        0x1b => "escape",
        b'\t' => "tab",
        0x7f => "delete",
        b' ' => "space",
        0x20..=0x7e => {
            let ch = b as char;
            let c = ch.to_ascii_lowercase();
            let mut ks = gpui::Keystroke::parse(&format!(
                "{}{}{}{}",
                if mods.control { "ctrl-" } else { "" },
                if mods.alt { "alt-" } else { "" },
                if mods.platform { "cmd-" } else { "" },
                c
            ))
            .ok()?;
            // 可打印字符带上**原始大小写**的 `key_char`：真输入通路（窗口把
            // key_char 投给焦点输入框）靠它，否则大写字被下面这层小写化吃掉
            // （Shift+A 打出 a）。带 Ctrl/Cmd 的组合不算文本，别塞 key_char。
            if !mods.control && !mods.platform {
                ks.key_char = Some(ch.to_string());
            }
            return Some(ks);
        }
        _ => return None,
    };
    let mut s = String::new();
    if mods.control {
        s.push_str("ctrl-");
    }
    if mods.alt {
        s.push_str("alt-");
    }
    if mods.platform {
        s.push_str("cmd-");
    }
    if mods.shift {
        s.push_str("shift-");
    }
    s.push_str(key);
    gpui::Keystroke::parse(&s).ok()
}

