//! `Platform` 实现 + 事件循环。
//!
//! Forma 没有独立的事件源：所有输入/窗口事件都从 `svc:ui` 的 port 来，
//! 定时器和后台任务走 `PlatformDispatcher` 的队列。主循环 =
//! 队列任务 → 端口消息（1ms 超时）→ 请求一帧 → 睡 2ms。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use objectui_core as gpui;
use gpui::{
    Action, AnyWindowHandle, BackgroundExecutor, ClipboardItem, CursorStyle, DisplayId,
    ForegroundExecutor, Keymap, Menu, MenuItem, OwnedMenu, PathPromptOptions, Platform,
    PlatformDisplay, PlatformInputHandler, PlatformKeyboardLayout, PlatformKeyboardMapper,
    PlatformTextSystem, PlatformWindow, Priority, RequestFrameOptions, RunnableVariant, Task,
    ThermalState, WindowAppearance, WindowButtonLayout, WindowParams, point, px, size,
};
use libwire::Channel;
use libwire::proto::clip as wclip;
use libwire::proto::output as woutput;
use libwire::proto::window as wproto;
use libwire::proto::seat as wseat;
use libwire::proto::system as wsystem;
use parking_lot::Mutex;

/// 本进程最近写进剪贴板的那份副本：`write_to_clipboard` 时记下，
/// `read_from_clipboard` 在回包还没到之前用它兜住"复制完立刻粘贴"。
static CLIPBOARD_TEXT: Mutex<Option<String>> = Mutex::new(None);

use crate::atlas::FormaAtlas;
use crate::display::{FormaDisplay, OUTPUT_H, OUTPUT_W};
use crate::keyboard;
use crate::text::FormaTextSystem;
use crate::window::{FormaWindow, Rect};

/// 输出缩放（千分数，§4.1）。合成器 `output::INFO` / `EV_CHANGED` 报什么，
/// 这里就是什么：窗口的**像素**尺寸仍由合成器给定（物理），而 gpui 的排版
/// 坐标是"逻辑 = 物理 / scale"，于是同一扇窗在 150% 下字号、标题栏、指针
/// 都放大，窗口本身不变大。
pub static SCALE_MILLI: AtomicU32 = AtomicU32::new(1000);

/// 当前缩放系数（1.0 / 1.25 / 1.5 …）。任何 `Pixels → 物理像素` 的换算
/// 都必须过它。
pub fn scale() -> f32 {
    SCALE_MILLI.load(Ordering::Relaxed).max(250) as f32 / 1000.0
}

/// 主线程任务队列（PlatformDispatcher::dispatch → 主循环执行）。
pub struct MainQueue {
    queue: Mutex<VecDeque<RunnableVariant>>,
    wake: AtomicBool,
}

impl MainQueue {
    fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            wake: AtomicBool::new(false),
        }
    }
    fn push(&self, runnable: RunnableVariant) {
        self.queue.lock().push_back(runnable);
        self.wake.store(true, Ordering::Relaxed);
    }
    fn pop(&self) -> Option<RunnableVariant> {
        self.queue.lock().pop_front()
    }
}

pub struct FormaDispatcher {
    queue: Arc<MainQueue>,
    main_thread: ThreadId,
}

impl gpui::PlatformDispatcher for FormaDispatcher {
    fn is_main_thread(&self) -> bool {
        std::thread::current().id() == self.main_thread
    }

    fn dispatch(&self, runnable: RunnableVariant, _priority: Priority) {
        self.queue.push(runnable);
    }

    fn dispatch_on_main_thread(&self, runnable: RunnableVariant, _priority: Priority) {
        self.queue.push(runnable);
    }

    fn dispatch_after(&self, duration: Duration, runnable: RunnableVariant) {
        let queue = self.queue.clone();
        std::thread::spawn(move || {
            std::thread::sleep(duration);
            queue.push(runnable);
        });
    }

    fn spawn_realtime(&self, f: Box<dyn FnOnce() + Send>) {
        std::thread::spawn(f);
    }

    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct Inner {
    ch: Rc<RefCell<Channel>>,
    windows: RefCell<Vec<Weak<FormaWindow>>>,
    /// `EV_WINDOW_LIST` 的解析结果：外壳（dock）据此画槽位、发 ACTIVATE。
    win_list: RefCell<Vec<WinInfo>>,
    /// 列表变了 → 下一轮强制重排一次外壳（否则 dock 等不到重画时机）。
    win_list_dirty: Cell<bool>,
    display: Rc<FormaDisplay>,
    text: Arc<dyn PlatformTextSystem>,
    atlas: Arc<FormaAtlas>,
    dispatcher: Arc<FormaDispatcher>,
    queue: Arc<MainQueue>,
    fg: ForegroundExecutor,
    bg: BackgroundExecutor,
    quit: Cell<bool>,
    seen_first_window: Cell<bool>,
    prealloc: RefCell<Option<(i64, *mut u32, u32, u32)>>,
}

pub struct FormaPlatform {
    inner: Rc<Inner>,
}

/// 修饰键快照（`Cell` 里要 `Copy`，`gpui::Modifiers` 不保证，于是自己存一份）。
#[derive(Clone, Copy, Default, Debug)]
pub struct ModsSnapshot {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    pub platform: bool,
}

/// `/Apps/system/greetd` 的请求种类（`svc:greet`）。外壳（dockd 的控制中心）
/// 不自己碰锁位，只发这三种请求之一。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GreetOp {
    /// 立即锁定（幂等）
    Lock,
    /// 注销当前会话，回登录页
    Logout,
    /// 查状态（回 `EV_STATE`）
    Query,
}

/// 登录管理器当前所处的阶段（`greet::EV_STATE.phase`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GreetPhase {
    /// 登录页（没有人登录）
    Login,
    /// 会话中（锁位为 0）
    Session,
    /// 会话中且已锁屏
    Lock,
}

/// `greet::EV_STATE` 的解析结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GreetState {
    /// 内核锁位（`SYS_SESSION_LOCK` 的当前值）。
    pub locked: bool,
    pub phase: GreetPhase,
    /// 会话里的账户名（登录页时为 `None`）。
    pub user: Option<String>,
}

impl GreetState {
    /// `{locked:u32, phase:u32, user_len:u32}` + user 的 UTF-8（与
    /// `greetd/src/greet.rs::state_body` 同布局）。长度对不上就整条丢。
    fn decode(p: &[u8]) -> Option<Self> {
        if p.len() < 12 {
            return None;
        }
        let locked = u32::from_le_bytes(p[0..4].try_into().ok()?) != 0;
        let phase = match u32::from_le_bytes(p[4..8].try_into().ok()?) {
            0 => GreetPhase::Login,
            2 => GreetPhase::Lock,
            _ => GreetPhase::Session,
        };
        let n = u32::from_le_bytes(p[8..12].try_into().ok()?) as usize;
        let user = if n > 0 && p.len() >= 12 + n {
            String::from_utf8(p[12..12 + n].to_vec()).ok()
        } else {
            None
        };
        Some(Self { locked, phase, user })
    }
}

thread_local! {
    /// 上一个整秒（秒脉冲去重用）。
    static LAST_SECOND: Cell<u64> = const { Cell::new(0) };    /// 客户端到 compd 的连接（剪贴板请求要借它）。
    static CLIP_TX: RefCell<Option<Rc<RefCell<Channel>>>> = RefCell::new(None);
    /// 服务端最近一次回的剪贴板内容（已去掉载荷头的 len）。
    static CLIP_INBOX: RefCell<Option<Vec<u8>>> = RefCell::new(None);
    /// 全局热键命中队列（`system::EV_HOTKEY_FIRED` → `(mods, code, object)`）。
    /// 用 Vec 而不是 Option：按住 Alt+T 连按两次不该丢掉一次。
    static HOTKEY_HITS: RefCell<Vec<(u8, u8, u32)>> = const { RefCell::new(Vec::new()) };
    /// 全局修饰键快照。
    static MODS: Cell<ModsSnapshot> = Cell::new(ModsSnapshot {
        control: false,
        shift: false,
        alt: false,
        platform: false,
    });
    /// 下一帧强制整窗重画 + 整窗报 damage 标记。
    ///
    /// 与等比缩放的 damage 差分无关的场景：应用侧一次性改了影响全局布局的
    /// 状态（换字号、换字体、换底色、切主题），真实变化量远小于"整窗"，
    /// 但客户端后备缓冲里那些没报 damage 的像素仍是旧布局。合成器现在按
    /// 整窗采样缓冲，这些旧像素会原样上屏——用户看到的就是"新界面只出现
    /// 在面板下面一小块，其他地方还是旧的"。所以这种时候必须让缓冲整窗
    /// 作废。
    static FULL_REPAINT: Cell<bool> = Cell::new(false);
    /// 下一帧打显示列表占用图（临时排障，见 `request_op_dump`）。
    static OP_DUMP: Cell<bool> = Cell::new(false);
    /// 秒脉冲开关：外壳（dockd 的时钟/顶部状态栏）要每秒重画一次，
    /// 但终端/应用不该被带着每秒整窗重排。开启后 run loop 只在
    /// **整秒变化**时强制所有窗口重排一次（1 Hz，成本可忽略）。
    static SECOND_TICKS: Cell<bool> = Cell::new(false);
    /// 最近创建的那个窗口（指针 grab 用）。终端这类单窗口进程直接拿它：
    /// 应用的鼠标回调只拿得到 `&mut Window`（gpui 的门面类型），拿不到
    /// 平台窗口本身，所以走一层 thread-local 的弱引用。
    static GRAB_WIN: RefCell<Option<std::rc::Weak<FormaWindow>>> = const { RefCell::new(None) };
    /// 键盘 grab 的持有窗口（`seat::KEY_GRAB`）。compd 把按键投给**进程**，
    /// 进程里得决定给哪个窗口：grab 持有者优先，其余走焦点。
    static KEY_GRAB_WIN: RefCell<Option<std::rc::Weak<FormaWindow>>> = const { RefCell::new(None) };
    /// `svc:session` 票的 cap fd（`-1` = 还没领）。`window::CREATE{role=LOCK}`
    /// 必须随附它，所以放在线程局部给 `window.rs` 取。
    static SESSION_TICKET: Cell<i64> = const { Cell::new(-1) };
    /// 拿票用的那条连接：必须**保持打开**，服务端按 pid 记票主。
    static SESSION_CH: RefCell<Option<Rc<RefCell<Channel>>>> = const { RefCell::new(None) };
    /// 到 `svc:greet` 的连接（外壳请求锁定/注销）。
    static GREET_CH: RefCell<Option<Rc<RefCell<Channel>>>> = const { RefCell::new(None) };
}

/// 键盘 grab 的持有窗口（窗口侧 `EV_KEYBOARD_KEY` 分发用）。
pub(crate) fn key_grab_target() -> Option<std::rc::Rc<FormaWindow>> {
    KEY_GRAB_WIN.with(|g| g.borrow().as_ref().and_then(|w| w.upgrade()))
}

/// 上一次发给 compd 的指针形态（`seat::cursor` 的编号）。0 = 箭头 = 默认，
/// 所以"还没发过"与"箭头"是同一条路径：第一次要箭头就不用发消息。
static CURSOR_SHAPE_SENT: AtomicU32 = AtomicU32::new(0);

/// 当前工作区号（`window::EV_WORKSPACE` 刷新）。外壳的顶栏读它点亮桌面指示。
static CUR_WS: AtomicU32 = AtomicU32::new(0);

/// 跨线程"请主循环立刻出一帧"。
///
/// 主循环只在"窗口列表变了 / 整秒变了"时强制重排，其余时间是 `request_frame`
/// 空转。后台线程（`svc:greet` 的接收线程、watchdog）改不了 thread-local，
/// 也拿不到窗口句柄，但输出上必须当场反应（点"锁定"要立刻锁，不能等一秒）。
/// 于是留这一个原子位：下一轮（≤2ms）读到时强制所有窗口重排一次。
static WAKE: AtomicBool = AtomicBool::new(false);

impl FormaPlatform {
    /// 请求下一帧整窗重画（见 `FULL_REPAINT` 的注释）。
    pub fn request_full_repaint() {
        FULL_REPAINT.with(|f| f.set(true));
    }

    /// 任何线程可调：请主循环下一轮强制出一帧（见 `WAKE` 的注释）。
    /// 只是"催一帧"，不改任何窗口状态；重复调用等价于一次。
    pub fn post_wake() {
        WAKE.store(true, Ordering::Relaxed);
    }

    /// `post_wake` 的定时版：`ms` 之后催一帧。
    ///
    /// 用途是最短展示 / 动画的下一帧（0013 §6.8、§6.10）：主循环只等脏标记，
    /// 没人改状态就不会自己再画一帧，中途状态（"验证中"、淡出到一半）会卡住。
    /// 一条线程一次睡眠，用完即退——登录页一辈子也用不到几次。
    pub fn post_wake_after(ms: u64) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            Self::post_wake();
        });
    }

    /// 取走并清掉跨线程唤醒（由主循环调用）。
    fn take_wake() -> bool {
        WAKE.swap(false, Ordering::Relaxed)
    }

    /// 打开 1 Hz 秒脉冲：外壳里的时钟/状态栏需要每秒更新一次。
    pub fn enable_second_ticks() {
        SECOND_TICKS.with(|f| f.set(true));
    }

    /// 取走并清掉整窗重画请求（由窗口 `present` 调用）。
    pub(crate) fn take_full_repaint() -> bool {
        FULL_REPAINT.with(|f| f.replace(false))
    }

    /// 请求下一帧把显示列表的"占用图"打到串口（排障用：判断某块区域到底
    /// 是客户端真的画了两遍，还是合成/缓冲没刷新）。
    pub fn request_op_dump() {
        OP_DUMP.with(|f| f.set(true));
    }

    /// 取走并清掉占用图请求（由窗口 `present` 调用）。
    pub(crate) fn take_op_dump() -> bool {
        OP_DUMP.with(|f| f.replace(false))
    }

    /// 指针 grab + 限制：矩形是**客户区局部坐标**，平台换成屏幕坐标发给
    /// compd（`seat::GRAB`）。拖动选区/拖滚动条时调，抬起时调
    /// `pointer_release`（compd 松键也会隐式结束）。
    pub fn pointer_grab(x0: u32, y0: u32, x1: u32, y1: u32) {
        GRAB_WIN.with(|g| {
            let w = g.borrow().as_ref().and_then(|w| w.upgrade());
            if let Some(w) = w {
                w.grab_pointer(x0, y0, x1, y1);
            }
        });
    }

    /// 开始拖放（`data::START_DRAG`）：走本进程最后创建的那个窗口通道
    /// （和 `pointer_grab` 选窗口的规则一致）。合成器负责落点与派发。
    pub fn start_drag(text: &str) {
        GRAB_WIN.with(|g| {
            let w = g.borrow().as_ref().and_then(|w| w.upgrade());
            if let Some(w) = w {
                w.start_drag(text);
            }
        });
    }

    /// 结束指针 grab（`seat::UNGRAB`）。
    pub fn pointer_release() {        GRAB_WIN.with(|g| {
            let w = g.borrow().as_ref().and_then(|w| w.upgrade());
            if let Some(w) = w {
                w.release_pointer();
            }
        });
    }

    /// 键盘 grab（`seat::KEY_GRAB`）：弹出菜单/模态框打开时用，按键不再跟着
    /// 焦点跑，全部投给本进程。`exclusive` = 连系统快捷键也让路。
    pub fn key_grab(exclusive: bool) {
        GRAB_WIN.with(|g| {
            let w = g.borrow().as_ref().and_then(|w| w.upgrade());
            if let Some(w) = w {
                KEY_GRAB_WIN.with(|k| *k.borrow_mut() = Some(std::rc::Rc::downgrade(&w)));
                w.key_grab(exclusive);
            }
        });
    }

    /// 结束键盘 grab（`seat::KEY_UNGRAB`）。
    pub fn key_ungrab() {
        KEY_GRAB_WIN.with(|k| *k.borrow_mut() = None);
        GRAB_WIN.with(|g| {
            let w = g.borrow().as_ref().and_then(|w| w.upgrade());
            if let Some(w) = w {
                w.key_ungrab();
            }
        });
    }

    /// 主动销毁"最近创建的那个窗口"（弹窗关闭按钮/Esc 用）。
    /// 也是拿 `GRAB_WIN` 顶一下——应用回调里只有 gpui 的 `Window` 门面。
    pub fn window_destroy() {
        GRAB_WIN.with(|g| {
            let w = g.borrow().as_ref().and_then(|w| w.upgrade());
            if let Some(w) = w {
                w.destroy();
            }
        });
    }

    /// 注册一条**全局快捷键**（§11.7，`system::HOTKEY_REGISTER`）。
    ///
    /// 表达的是"这个组合先给我，别投给焦点窗口"：命中时合成器不再把这次
    /// 按键下发，改为给本进程投 `EV_HOTKEY_FIRED`（应用用 `hotkey_take` 取）。
    /// `mods` 目前只有 `HK_ALT` 可用（协议注释里写了原因）；`object` 是注册
    /// 编号，回传时原样带回，一个进程注册多条时靠它区分。
    pub fn hotkey_register(mods: u8, code: u8, object: u32) {
        let tx = CLIP_TX.with(|c| c.borrow().clone());
        let Some(ch) = tx else {
            eprintln!("[forma] hotkey register: no channel yet");
            return;
        };
        let mut body = Vec::with_capacity(5);
        body.push(mods);
        body.extend_from_slice(&(code as u32).to_le_bytes());
        let mut ch = ch.borrow_mut();
        match ch.send(wsystem::HOTKEY_REGISTER, object, 0, &body, &[]) {
            Ok(n) => eprintln!(
                "[forma] hotkey register sent mods={mods} code=0x{code:02x} object={object} rc={n}"
            ),
            Err(e) => eprintln!("[forma] hotkey register failed: {e:?}"),
        }
    }

    /// 注销一条全局快捷键（`system::HOTKEY_UNREGISTER`，无应答）。
    pub fn hotkey_unregister(mods: u8, code: u8) {
        let tx = CLIP_TX.with(|c| c.borrow().clone());
        let Some(ch) = tx else { return };
        let mut body = Vec::with_capacity(5);
        body.push(mods);
        body.extend_from_slice(&(code as u32).to_le_bytes());
        let mut ch = ch.borrow_mut();
        if let Err(e) = ch.send(wsystem::HOTKEY_UNREGISTER, 0, 0, &body, &[]) {
            log::warn!("[forma] hotkey unregister failed: {e:?}");
        }
    }

    /// 取一条命中的全局快捷键：`(mods, code, object)`，没有则 None。
    /// 应用在每帧开头取干净（收到 `EV_HOTKEY_FIRED` 会强制整窗重画一次，
    /// 所以不必自己轮询）。
    pub fn hotkey_take() -> Option<(u8, u8, u32)> {
        HOTKEY_HITS.with(|q| {
            let mut q = q.borrow_mut();
            if q.is_empty() {
                None
            } else {
                Some(q.remove(0))
            }
        })
    }

    /// 给"最近创建的窗口"设图标（§11.8，同 `window_destroy` 的门面：应用回调
    /// 里只有 gpui 的 `Window`，拿不到平台窗口本身，只能走这层 thread-local）。
    /// `bytes` 是 SVG/PNG 原字节，外壳负责解码成任务栏那一格。
    pub fn window_icon_set(bytes: &[u8]) {
        GRAB_WIN.with(|g| {
            if let Some(w) = g.borrow().as_ref().and_then(|w| w.upgrade()) {
                w.icon_set(bytes);
            }
        });
    }

    /// 把最近创建的窗口挪到另一个虚拟桌面（§6.26）。桌面外壳的工作区指示器
    /// 是合成器广播的，这里不需要期望回复。
    pub fn window_move_to_workspace(ws: u32) {
        GRAB_WIN.with(|g| {
            if let Some(w) = g.borrow().as_ref().and_then(|w| w.upgrade()) {
                w.move_to_workspace(ws);
            }
        });
    }

    /// 系统剪贴板：写入文本（同 Win32 `SetClipboardData(CF_TEXT)`）。
    pub fn clipboard_set(text: &str) {
        let tx = CLIP_TX.with(|c| c.borrow().clone());
        let Some(ch) = tx else { return };
        let body = text.as_bytes();
        let mut ch = ch.borrow_mut();
        if let Err(e) = ch.send(wclip::SET, 0, 0, body, &[]) {
            log::warn!("[forma] clip SET failed: {e:?}");
        }
    }

    /// 系统剪贴板：请服务端回一份当前内容（异步，结果经 `clipboard_take` 取）。
    pub fn clipboard_request() {
        let tx = CLIP_TX.with(|c| c.borrow().clone());
        let Some(ch) = tx else { return };
        let mut ch = ch.borrow_mut();
        if let Err(e) = ch.send(wclip::GET, 0, 0, &[], &[]) {
            log::warn!("[forma] clip GET failed: {e:?}");
        }
    }

    /// 取走服务端最近一次回的剪贴板内容（没有则 None）。
    pub fn clipboard_take() -> Option<String> {
        let v = CLIP_INBOX.with(|c| c.borrow_mut().take());
        v.and_then(|bytes| String::from_utf8(bytes).ok())
    }

    // ── 会话票 / 锁位 / 问候请求 ────────────────────────────────────
    //
    // 三个都是**进程级**语义（票按 pid 记、锁位是内核全局状态），所以没有
    // `&self`：登录管理器在 `open_window` 之前就要票与锁位，那时平台对象
    // 还在 `Rc` 里没交出去。

    /// 领 `svc:session` 票，返回随附的 ShmRegion cap fd。重复调用返回同一个。
    ///
    /// 票是「谁能画锁屏」的凭据：compd 要求 `window::CREATE{role=LOCK}` 的
    /// 发送方 pid 与票主一致，且消息里带这张 cap，否则 `EPERM`。票不可伪造
    /// 也就意味着**票主进程必须活着**——这就是 greetd 常驻的理由。
    pub fn session_ticket() -> Result<i64> {
        if let Some(fd) = SESSION_TICKET.with(|c| {
            let v = c.get();
            if v >= 0 { Some(v) } else { None }
        }) {
            return Ok(fd);
        }
        let mut ch = Channel::connect(b"svc:session\0")
            .map_err(|e| anyhow!("forma: svc:session connect: {e:?}"))?;
        ch.send(
            libwire::proto::session::ACQUIRE,
            0,
            libwire::proto::flags::NEED_ACK,
            &[],
            &[],
        )
        .map_err(|e| anyhow!("forma: session ACQUIRE: {e:?}"))?;
        for _ in 0..200 {
            match ch.recv_timeout(10) {
                Ok(Some(m)) if m.hdr.op == libwire::proto::session::EV_TICKET => {
                    let cap = m.caps.first().copied().unwrap_or(0);
                    if cap == 0 {
                        return Err(anyhow!("forma: EV_TICKET without cap"));
                    }
                    SESSION_TICKET.with(|c| c.set(cap as i64));
                    SESSION_CH.with(|c| *c.borrow_mut() = Some(Rc::new(RefCell::new(ch))));
                    eprintln!("[forma] session ticket acquired cap={cap}");
                    return Ok(cap as i64);
                }
                Ok(Some(m)) if m.hdr.op == libwire::proto::session::EV_TICKET_DENIED => {
                    return Err(anyhow!("forma: session ticket denied (EBUSY)"));
                }
                Ok(_) => {}
                Err(e) => {
                    log::warn!("[forma] session ticket recv: {e:?}");
                    break;
                }
            }
        }
        Err(anyhow!("forma: session ticket timeout"))
    }

    /// 当前票的 cap fd（`-1` = 没有）。`window.rs` 建锁窗时随附它。
    pub(crate) fn session_ticket_fd() -> i64 {
        SESSION_TICKET.with(|c| c.get())
    }

    /// 置/清内核会话锁位（`SYS_SESSION_LOCK`：1 = 锁，2 = 解锁）。
    /// 这是 `role=LOCK` 窗口能存在的**前置条件**，且只有 root 能改。
    pub fn session_lock(locked: bool) -> bool {
        let op = if locked { 1u32 } else { 2u32 };
        let rc = unsafe { libsystem::api::session_lock(op) };
        if rc < 0 {
            eprintln!("[forma] session_lock({op}) failed rc={rc}");
            false
        } else {
            true
        }
    }

    /// 查锁位（`session_lock(0)`），true = 已锁。
    pub fn session_locked() -> bool {
        let rc = unsafe { libsystem::api::session_lock(0) };
        rc == 1
    }

    /// `svc:greet` 的连接：按需建立并保留（重连没有意义：greetd 常驻）。
    fn greet_channel() -> Option<Rc<RefCell<Channel>>> {
        if let Some(ch) = GREET_CH.with(|c| c.borrow().clone()) {
            return Some(ch);
        }
        let ch = match Channel::connect(b"svc:greet\0") {
            Ok(c) => c,
            Err(e) => {
                log::warn!("[forma] svc:greet connect: {e:?}");
                return None;
            }
        };
        let rc = Rc::new(RefCell::new(ch));
        GREET_CH.with(|c| *c.borrow_mut() = Some(rc.clone()));
        Some(rc)
    }

    /// 连接坏了（greetd 重启 / 端口没了）：丢掉缓存，下次调用重连。
    fn greet_drop() {
        GREET_CH.with(|c| *c.borrow_mut() = None);
    }

    /// 给外壳用：向 `svc:greet` 发锁定/注销请求，不自己碰锁位。
    pub fn greet_request(op: GreetOp) -> bool {
        let code = match op {
            GreetOp::Lock => libwire::proto::greet::LOCK,
            GreetOp::Logout => libwire::proto::greet::LOGOUT,
            GreetOp::Query => libwire::proto::greet::QUERY,
        };
        let Some(ch) = Self::greet_channel() else {
            return false;
        };
        let ok = ch.borrow_mut().send(code, 0, 0, &[], &[]).is_ok();
        if !ok {
            Self::greet_drop();
        }
        ok
    }

    /// `greet::QUERY` 的同步读：发 QUERY 后等 `EV_STATE`（200ms 上限）。
    ///
    /// 外壳要这条是为了**别把按钮画错**：锁屏期间 dockd 根本看不见（锁窗
    /// 盖住整屏），但会话里的其他程序（终端里的 `forma-greet query`、
    /// 将来的设置面板）需要知道"现在锁没锁、谁在里面"。不返回 `EV_STATE`
    /// 时给 `None`，调用方按"不知道"处理，别猜。
    pub fn greet_query() -> Option<GreetState> {
        let ch = Self::greet_channel()?;
        {
            let mut c = ch.borrow_mut();
            if c.send(libwire::proto::greet::QUERY, 0, 0, &[], &[])
                .is_err()
            {
                drop(c);
                Self::greet_drop();
                return None;
            }
        }
        for _ in 0..40 {
            let msg = { ch.borrow_mut().recv_timeout(5) };
            match msg {
                Ok(Some(m)) if m.hdr.op == libwire::proto::greet::EV_STATE => {
                    return GreetState::decode(&m.payload);
                }
                // WELCOME / EV_OK / 无关事件：跳过，继续等。
                Ok(Some(_)) | Ok(None) => {}
                Err(e) => {
                    log::warn!("[forma] svc:greet query recv: {e:?}");
                    break;
                }
            }
        }
        Self::greet_drop();
        None
    }

    /// 当前键盘修饰键（Ctrl/Shift/Alt/Super）。原始字节 sink 拿不到
    /// `Keystroke`，但 Ctrl+Shift+C / Ctrl+Shift+V 这类组合必须知道 Shift
    /// 有没有按下，于是由窗口把修饰键状态投到全局。
    pub fn current_modifiers() -> ModsSnapshot {
        MODS.with(|m| m.get())
    }

    /// 窗口收到 `EV_KEYBOARD_MODIFIERS` 时调用（保持全局快照最新）。
    pub fn set_modifiers(m: ModsSnapshot) {
        MODS.with(|c| c.set(m));
    }

    /// 剪贴板数据到达（`clip::EV_DATA`）时由事件分发调用。
    fn on_clip_data(payload: &[u8]) {
        if payload.len() < 4 {
            return;
        }
        let n = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
        let bytes = if n > 0 && payload.len() >= 4 + n {
            payload[4..4 + n].to_vec()
        } else {
            Vec::new()
        };
        CLIP_INBOX.with(|c| *c.borrow_mut() = Some(bytes));
    }

    /// 连接 `svc:ui` 并建立平台对象。窗口要等 App 调 `open_window` 才出现。
    pub fn new() -> Result<Self> {
        Self::new_sized(OUTPUT_W as u32, 40)
    }

    /// 指定首个窗口的像素尺寸（必须在 text system 初始化之前预分配 shm：
    /// 字体栈加载后物理内存会碎片化，连续大块可能已经拿不出来）。
    pub fn new_sized(width: u32, height: u32) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let ch = Channel::connect(b"svc:ui\0").map_err(|e| anyhow!("forma: svc:ui connect: {e:?}"))?;
        let t_connect = t0.elapsed().as_millis();

        // §4.1：先问输出信息（尺寸 + scale），拿到再开始排版——合成器是唯一
        // 知道物理输出的人。老服务端没有 `INFO`，超时后按 1× 继续，不阻塞启动。
        let mut ch = ch;
        let t_info = Instant::now();
        let _ = ch.send(woutput::INFO, 0, 0, &[], &[]);
        loop {
            if t_info.elapsed() > Duration::from_millis(60) {
                log::warn!("[forma] output info timeout; assuming 1.0x");
                break;
            }
            match ch.recv_timeout(4) {
                Ok(Some(m)) => {
                    if m.hdr.op == woutput::EV_CHANGED {
                        if let Some((_w, _h, s)) = woutput::parse_info(&m.payload) {
                            SCALE_MILLI.store(s, Ordering::Relaxed);
                            eprintln!("[forma] output scale={}‰", s);
                        }
                        break;
                    }
                    // 这 60ms 里到的别的消息（工作区/窗口列表）不是启动必需的，
                    // 丢掉比在这里手搓一遍 dispatch 安全。
                }
                Ok(None) => continue,
                Err(_) => break,
            }
        }

        let prealloc = {
            let cap = unsafe { libsystem::api::ipc_shm_create((width as usize) * (height as usize) * 4) };
            if cap >= 0 {
                let va = unsafe { libsystem::api::ipc_shm_map(cap) };
                if va > 0 {
                    Some((cap, va as *mut u32, width, height))
                } else {
                    log::warn!("[forma] prealloc map failed: {va}");
                    None
                }
            } else {
                log::warn!("[forma] prealloc shm failed: {cap}");
                None
            }
        };

        let text: Arc<dyn PlatformTextSystem> = match FormaTextSystem::new() {
            Ok(t) => Arc::new(t),
            Err(e) => {
                log::error!("[forma] text system init failed: {e:#}; falling back to Noop");
                Arc::new(gpui::NoopTextSystem::new())
            }
        };
        eprintln!(
            "[forma] init connect={}ms prealloc+text={}ms total={}ms",
            t_connect,
            t0.elapsed().as_millis() - t_connect,
            t0.elapsed().as_millis()
        );

        let queue = Arc::new(MainQueue::new());
        let dispatcher = Arc::new(FormaDispatcher {
            queue: queue.clone(),
            main_thread: std::thread::current().id(),
        });
        let fg = ForegroundExecutor::new(dispatcher.clone());
        let bg = BackgroundExecutor::new(dispatcher.clone());

        let platform = Self {
            inner: Rc::new(Inner {
                ch: Rc::new(RefCell::new(ch)),
                windows: RefCell::new(Vec::new()),
                win_list: RefCell::new(Vec::new()),
                win_list_dirty: Cell::new(false),
                display: Rc::new(FormaDisplay::new(1)),
                text,
                atlas: Arc::new(FormaAtlas::new()),
                dispatcher,
                queue,
                fg,
                bg,
                quit: Cell::new(false),
                seen_first_window: Cell::new(false),
                prealloc: RefCell::new(prealloc),
            }),
        };
        // 剪贴板请求要能借到这条连接（见 clipboard_set / clipboard_request）。
        let ch = platform.inner.ch.clone();
        CLIP_TX.with(|c| *c.borrow_mut() = Some(ch));
        Ok(platform)
    }

    /// 默认窗口矩形：居中 900×560（dock 由 shell 自己用 `WindowKind::PopUp`
    /// 指定 1920×40 的位置）。
    fn default_rect(params: &WindowParams) -> Rect {
        // 调用方给的是**逻辑**像素（gpui 坐标），wire 要物理像素（§4.1）。
        let k = scale();
        let b = params.bounds;
        Rect {
            x: (b.origin.x.as_f32() * k).max(0.0) as u32,
            y: (b.origin.y.as_f32() * k).max(0.0) as u32,
            w: (b.size.width.as_f32() * k).max(1.0) as u32,
            h: (b.size.height.as_f32() * k).max(1.0) as u32,
        }
    }
}

impl Platform for FormaPlatform {
    fn background_executor(&self) -> BackgroundExecutor {
        self.inner.bg.clone()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.inner.fg.clone()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.inner.text.clone()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        on_finish_launching();
        loop {
            if self.inner.quit.get() {
                break;
            }
            // 1) 主线程队列
            while let Some(r) = self.inner.queue.pop() {
                r.run();
            }
            // 2) 端口事件（1ms 超时；有事件就连着取干）
            let mut got_event = false;
            loop {
                let msg = {
                    let mut ch = self.inner.ch.borrow_mut();
                    ch.recv_timeout(if got_event { 0 } else { 1 })
                };
                match msg {
                    Ok(Some(m)) => {
                        got_event = true;
                        self.dispatch_message(m);
                    }
                    Ok(None) => break,
                    Err(e) => {
                        log::error!("[forma] wire gone: {e:?}");
                        self.inner.quit.set(true);
                        break;
                    }
                }
            }
            // 3) 请求一帧（GPUI 的 render 任务由 on_request_frame 排进队列）
            let windows: Vec<_> = self.inner.windows.borrow().iter().filter_map(|w| w.upgrade()).collect();
            {
                use std::sync::atomic::{AtomicU64, Ordering};
                static TICKS: AtomicU64 = AtomicU64::new(0);
                let n = TICKS.fetch_add(1, Ordering::Relaxed);
                if n % 5000 == 0 {
                    eprintln!("[forma] loop tick={} windows={} quit={}", n, windows.len(), self.inner.quit.get());
                }
            }
            // 每个窗口都要驱动：一个进程可以有多窗口（dockd 的 dock + 顶部
            // panel），只推 first 会让后开的窗口永远不出第一帧。
            // request_frame 在未变脏时是空转，成本可忽略。
            let ticks = SECOND_TICKS.with(|f| f.get());
            let sec_now = if ticks {
                Some(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                )
            } else {
                None
            };
            let second_changed = match sec_now {
                Some(s) => LAST_SECOND.with(|l| l.replace(s)) != s,
                None => false,
            };
            // 后台线程的"立刻出一帧"请求（`FormaPlatform::post_wake`）。
            let woken = Self::take_wake();
            let force = self.inner.win_list_dirty.replace(false) || second_changed || woken;
            for w in &windows {
                if force {
                    w.request_frame_force();
                } else {
                    w.request_frame();
                }
            }
            // 关闭框被点：客户端已经发过 window::DESTROY，这里让进程退出
            // （单窗口应用 = 关窗即退出）。判据是进程级标志：gpui 的关闭
            // 回调可能已经把窗口对象摘掉了，按窗口查不到。
            if crate::window::take_quit() {
                self.inner.quit.set(true);
            }
            drop(windows);
            // 4) 空闲让出 CPU（合成器是另一个进程）
            std::thread::sleep(Duration::from_millis(2));
        }
        // 断连前发 GOODBYE 已经在 Drop 里做。
    }

    fn quit(&self) {
        self.inner.quit.set(true);
    }

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<std::ffi::OsString>) {
        self.inner.quit.set(true);
    }

    fn activate(&self, _ignoring_other_apps: bool) {
        let w = self.inner.windows.borrow().iter().find_map(|w| w.upgrade());
        if let Some(w) = w {
            w.activate();
        }
    }

    fn hide(&self) {}
    fn hide_other_apps(&self) {}
    fn unhide_other_apps(&self) {}

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        vec![self.inner.display.clone()]
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.inner.display.clone())
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }

    fn open_window(
        &self,
        _handle: AnyWindowHandle,
        options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        let mut rect = Self::default_rect(&options);
        if matches!(options.kind, gpui::WindowKind::PopUp) {
            // PopUp 在本后端指 panel。默认是贴底 dock（1920×40）；调用方显式
            // 给了 window_bounds 就用它——顶部状态栏/控制中心这类面板贴在别的
            // 位置，靠的就是这条。
            let bounds = options.bounds;
            let w = f32::from(bounds.size.width) as u32;
            let h = f32::from(bounds.size.height) as u32;
            rect = if w != 0 && h != 0 {
                Rect {
                    x: f32::from(bounds.origin.x) as u32,
                    y: f32::from(bounds.origin.y) as u32,
                    w,
                    h,
                }
            } else {
                Rect {
                    x: 0,
                    y: OUTPUT_H as u32 - 40,
                    w: OUTPUT_W as u32,
                    h: 40,
                }
            };
        }
        let win = FormaWindow::create(            self.inner.ch.clone(),
            self.inner.atlas.clone(),
            self.inner.display.clone(),
            rect,
            options.kind,
            self.inner.prealloc.borrow_mut().take(),
        )?;
        log::info!(
            "[forma] window created id={} {}x{} at ({},{})",
            win.id,
            rect.w,
            rect.h,
            rect.x,
            rect.y
        );
        self.inner.seen_first_window.set(true);
        let win = Rc::new(win);
        self.inner.windows.borrow_mut().push(Rc::downgrade(&win));
        // 指针 grab 的入口（`FormaPlatform::pointer_grab` 要用它）
        GRAB_WIN.with(|g| *g.borrow_mut() = Some(Rc::downgrade(&win)));
        Ok(Box::new(WindowHandleWrapper(win)))
    }

    fn window_appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }

    fn open_url(&self, _url: &str) {}
    fn on_open_urls(&self, _callback: Box<dyn FnMut(Vec<String>)>) {}

    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("forma: url schemes unsupported")))
    }

    fn prompt_for_paths(
        &self,
        _options: PathPromptOptions,
    ) -> futures::channel::oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }

    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> futures::channel::oneshot::Receiver<Result<Option<PathBuf>>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }

    fn reveal_path(&self, _path: &Path) {}
    fn open_with_system(&self, _path: &Path) {}

    fn on_quit(&self, _callback: Box<dyn FnMut()>) {}
    fn on_reopen(&self, _callback: Box<dyn FnMut()>) {}
    fn on_system_wake(&self, _callback: Box<dyn FnMut()>) {}

    fn set_menus(&self, _menus: Vec<Menu>, _keymap: &Keymap) {}
    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {}

    fn on_app_menu_action(&self, _callback: Box<dyn FnMut(&dyn Action)>) {}
    fn on_will_open_app_menu(&self, _callback: Box<dyn FnMut()>) {}
    fn on_validate_app_menu_command(&self, _callback: Box<dyn FnMut(&dyn Action) -> bool>) {}

    fn thermal_state(&self) -> ThermalState {
        ThermalState::Nominal
    }

    fn on_thermal_state_change(&self, _callback: Box<dyn FnMut()>) {}

    fn app_path(&self) -> Result<PathBuf> {
        bail!("forma: app_path unsupported")
    }

    fn path_for_auxiliary_executable(&self, _name: &str) -> Result<PathBuf> {
        bail!("forma: auxiliary executables unsupported")
    }

    fn set_cursor_style(&self, style: CursorStyle) {
        // 指针形态走 `seat::SET_CURSOR`（逐进程声明，compd 命中本进程窗口时
        // 用它）。模型与 Windows 的 `SetCursor` / Wayland 的
        // `wl_pointer.set_cursor` 一致：应用说"我现在要 I 形"，合成器换纹理。
        let shape: u32 = match style {
            CursorStyle::IBeam => wseat::cursor::TEXT,
            CursorStyle::IBeamCursorForVerticalLayout => wseat::cursor::VERTICAL_TEXT,
            CursorStyle::Crosshair => wseat::cursor::CROSSHAIR,
            CursorStyle::PointingHand | CursorStyle::DragLink => wseat::cursor::POINTING_HAND,
            CursorStyle::OpenHand => wseat::cursor::OPEN_HAND,
            CursorStyle::ClosedHand => wseat::cursor::GRABBING_HAND,
            CursorStyle::OperationNotAllowed => wseat::cursor::NOT_ALLOWED,
            // 单向 resize 没有"只朝一边"的指针素材，统一用对应的双向箭头：
            // 观感与 macOS 的 `NSCursor.resizeLeftRight` 一致，且不会给出
            // "只能往一边拖"的错误暗示。
            CursorStyle::ResizeLeft
            | CursorStyle::ResizeRight
            | CursorStyle::ResizeLeftRight
            | CursorStyle::ResizeColumn => wseat::cursor::RESIZE_H,
            CursorStyle::ResizeUp
            | CursorStyle::ResizeDown
            | CursorStyle::ResizeUpDown
            | CursorStyle::ResizeRow => wseat::cursor::RESIZE_V,
            // CSS 的 `nesw-resize` 是"左下↔右上"，即 `/`；`nwse-resize` 是 `\`。
            CursorStyle::ResizeUpLeftDownRight => wseat::cursor::RESIZE_NESW,
            CursorStyle::ResizeUpRightDownLeft => wseat::cursor::RESIZE_NWSE,
            CursorStyle::DragCopy => wseat::cursor::COPY,
            CursorStyle::ContextualMenu => wseat::cursor::CONTEXT_MENU,
            _ => wseat::cursor::ARROW,
        };
        // 去重：gpui 每次鼠标移动都会重算一遍 hover 光标并调进来，
        // 不变就不发——否则指针一动就是一串 wire 消息。
        if CURSOR_SHAPE_SENT.load(Ordering::Relaxed) == shape {
            return;
        }
        CURSOR_SHAPE_SENT.store(shape, Ordering::Relaxed);
        let _ = self
            .inner
            .ch
            .borrow_mut()
            .send(wseat::SET_CURSOR, 0, 0, &shape.to_le_bytes(), &[]);
    }

    fn hide_cursor_until_mouse_moves(&self) {}

    fn is_cursor_visible(&self) -> bool {
        true
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        false
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        // 协议本身是异步的（`clip::GET` → `clip::EV_DATA` 落进 `CLIP_INBOX`），
        // 而 gpui 这个钩子是同步的：先取已到的那份，没有就发一次 GET，同时
        // 退回"本进程刚写进去的副本"——自己复制完立刻粘贴不会拿到空。
        if let Some(t) = Self::clipboard_take() {
            return Some(ClipboardItem::new_string(t));
        }
        Self::clipboard_request();
        let t = CLIPBOARD_TEXT.lock().clone()?;
        Some(ClipboardItem::new_string(t))
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        let Some(text) = item.text() else { return };
        // 本地记一份（自己粘贴不用等回包），传输走既有的 `clip::SET`。
        *CLIPBOARD_TEXT.lock() = Some(text.clone());
        Self::clipboard_set(&text);
    }

    fn write_credentials(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("forma: keyring unsupported")))
    }

    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }

    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("forma: keyring unsupported")))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(keyboard::FormaKeyboardLayout)
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        keyboard::mapper()
    }

    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}

impl FormaPlatform {
    fn dispatch_message(&self, m: libwire::channel::Message) {
        if m.hdr.op == wclip::EV_DATA {
            Self::on_clip_data(&m.payload);
            return;
        }
        if m.hdr.op == wsystem::EV_HOTKEY_FIRED {
            // 全局快捷键命中（§11.7）：合成器吞掉了这一次按键，通知投到这里。
            // 存进队列并强制整窗重画——应用在每帧开头 `hotkey_take` 取，收到
            // 事件不当帧重画的话，按了键要等下一次自然重绘才有反应。
            let mut hit = (0u8, 0u8, m.hdr.object);
            if m.payload.len() >= 5 {
                hit.0 = m.payload[0];
                hit.1 = m.payload[1..5]
                    .try_into()
                    .map(u32::from_le_bytes)
                    .unwrap_or(0)
                    .min(0xFF) as u8;
            }
            HOTKEY_HITS.with(|q| {
                let mut q = q.borrow_mut();
                // 上限只为防"应用死循环不取"把内存吃光。
                if q.len() < 32 {
                    q.push(hit);
                }
            });
            FULL_REPAINT.with(|f| f.set(true));
            // 必须**当场**要求一帧：`FULL_REPAINT` 只是"这一帧要整窗重画"的
            // 标志，自己不触发 render。不主动请求的话，桌面上什么都没变
            // （没指针、没输入），gpui 的 invalidator 一直是干净的，应用就
            // 永远等不到下一次 render——热键按了像没反应（真机实测）。
            for w in self.inner.windows.borrow().iter().filter_map(|w| w.upgrade()) {
                w.request_frame_force();
            }
            eprintln!("[forma] hotkey fired object={} code=0x{:02x}", hit.2, hit.1);
            return;
        }
        if m.hdr.op == woutput::EV_CHANGED {
            // §4.1：输出缩放变了（换屏 / 用户改缩放）。窗口像素尺寸不变，
            // 只重排一次：清掉本帧缓存并整窗重画。
            if let Some((_w, _h, s)) = woutput::parse_info(&m.payload) {
                if SCALE_MILLI.swap(s, Ordering::Relaxed) != s {
                    for w in self.inner.windows.borrow().iter().filter_map(|w| w.upgrade()) {
                        w.notify_scale_changed();
                    }
                }
            }
            return;
        }
        if m.hdr.op == wproto::EV_WORKSPACE {
            // 工作区换了（热键或外壳点桌面指示）：记下来，面板下一帧重画高亮。
            if m.payload.len() >= 4 {
                let idx = u32::from_le_bytes(m.payload[0..4].try_into().unwrap());
                if CUR_WS.swap(idx, Ordering::Relaxed) != idx {
                    // 外壳每秒还会有一次 tick 重画，这里先整窗刷一遍把高亮点上。
                    FULL_REPAINT.with(|f| f.set(true));
                }
            }
            return;
        }
        if m.hdr.op == wproto::EV_WINDOW_LIST {
            // 外壳（panel）才有这份列表：解析成 (owner,id,title) 供 dock 画槽位。
            let mut next = parse_window_list(&m.payload);
            next.retain(|w| w.role != wproto::role::POPUP && w.role != wproto::role::PANEL);
            for w in next.iter_mut() {
                if w.title.is_empty() {
                    w.title = format!("窗口 {}", w.id);
                }
            }
            let same = *self.inner.win_list.borrow() == next;
            *self.inner.win_list.borrow_mut() = next;
            if !same {
                self.inner.win_list_dirty.set(true);
            }
            return;
        }
        // seat 事件按 surface id 分流：一个进程可以有多窗口（dockd 的 dock +
        // 顶部 panel），事件必须落到指针真正所在的那个窗口，不能永远给第一个
        // （否则状态栏上的按钮点不动、dock 只会在错误坐标上高亮）。
        if matches!(
            m.hdr.op,
            wseat::EV_POINTER_ENTER
                | wseat::EV_POINTER_LEAVE
                | wseat::EV_POINTER_MOTION
                | wseat::EV_POINTER_BUTTON
                | wseat::EV_POINTER_AXIS
        ) {
            let sid = if m.payload.len() >= 4 {
                u32::from_le_bytes(m.payload[m.payload.len() - 4..].try_into().unwrap())
            } else {
                0
            };
            let windows: Vec<_> = self
                .inner
                .windows
                .borrow()
                .iter()
                .filter_map(|w| w.upgrade())
                .collect();
            let target = windows
                .iter()
                .find(|w| w.surface_id() == sid)
                .or_else(|| windows.first());
            if let Some(w) = target {
                w.handle_message(m.hdr.op, &m.payload);
            }
            return;
        }
        if m.hdr.op == wproto::EV_CONFIGURE || m.hdr.op >= 0x8000 {
            let win_id = m.hdr.object;
            let windows: Vec<_> = self.inner.windows.borrow().iter().filter_map(|w| w.upgrade()).collect();
            // 广播类事件（`object == 0`：键盘字节、seat 焦点、工作区…）没有
            // 目标窗口号，必须落到**用户正在看的那扇窗**上。
            //
            // 曾经的写法是 `.find(|w| w.id == win_id || object == 0)`：object=0
            // 时这个条件对**第一扇**窗口恒真，于是所有按键都进了最早创建的
            // 那扇。单窗口的 app（workbench/files/terminal）永远发现不了；
            // greetd 是第一个"两扇窗"的 UI 消费者（1×1 锚窗占位 + 整屏锁窗），
            // 结果就是登录页画得出来、回车和字母全打进锚窗被丢掉。
            // 优先级：显式 id → 锁窗（它是所有者，输入就该归它）→ 活动窗 → 第一扇。
            let target = windows
                .iter()
                .find(|w| w.id == win_id)
                .or_else(|| windows.iter().find(|w| w.is_lock()))
                .or_else(|| windows.iter().find(|w| w.is_active()))
                .or_else(|| windows.first());
            if let Some(w) = target {
                w.handle_message(m.hdr.op, &m.payload);
            }
        }
    }

    /// 外壳（dock）读窗口列表：按 z 升序，已剔除非 toplevel。
    pub fn window_list(&self) -> Vec<WinInfo> {
        self.inner.win_list.borrow().clone()
    }

    /// 外壳请求激活别的客户端窗口（compd 只允许 `role=panel` 的发送者调）。
    pub fn shell_activate(&self, owner: u32, id: u32) {
        let mut body = Vec::with_capacity(8);
        body.extend_from_slice(&owner.to_le_bytes());
        body.extend_from_slice(&id.to_le_bytes());
        let mut ch = self.inner.ch.borrow_mut();
        if let Err(e) = ch.send(wproto::ACTIVATE, 0, 0, &body, &[]) {
            log::warn!("[forma] ACTIVATE failed: {e:?}");
        }
    }

    /// 当前工作区号（`EV_WORKSPACE` 更新，顶栏的桌面指示读它）。
    pub fn workspace(&self) -> u32 {
        CUR_WS.load(Ordering::Relaxed)
    }

    /// 请求切到第 `idx` 个工作区。同 `ACTIVATE`：只有外壳（panel）能发。
    pub fn shell_set_workspace(&self, idx: u32) {
        let body = idx.to_le_bytes().to_vec();
        let mut ch = self.inner.ch.borrow_mut();
        if let Err(e) = ch.send(wproto::SET_WORKSPACE, 0, 0, &body, &[]) {
            log::warn!("[forma] SET_WORKSPACE failed: {e:?}");
        }
    }
}

/// `EV_WINDOW_LIST` 里的一屏窗口（客户端视角）。
#[derive(Clone, Debug, PartialEq)]
pub struct WinInfo {
    pub owner: u32,
    pub id: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub state: u32,
    pub role: u32,
    pub title: String,
    /// 图标原字节（`window::SET_ICON` 发上来的 SVG/PNG）。空 = 没设图标，
    /// 外壳退到只画文字（§11.8）。
    pub icon: Vec<u8>,
}

/// 载荷 = count，然后每窗 8 个字 `(owner,id,x,y,w,h,state,role)`，
/// 末尾追加标题块：每窗 `u32 len + utf8`，再追加图标块：每窗 `u32 len + 图像字节`
/// （老客户端读不到就当多余字节忽略）。
fn parse_window_list(p: &[u8]) -> Vec<WinInfo> {
    if p.len() < 4 {
        return Vec::new();
    }
    let count = u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as usize;
    let mut out = Vec::with_capacity(count);
    let mut off = 4usize;
    for _ in 0..count {
        if off + 32 > p.len() {
            break;
        }
        let mut v = [0u32; 8];
        for (i, slot) in v.iter_mut().enumerate() {
            let b = off + i * 4;
            *slot = u32::from_le_bytes([p[b], p[b + 1], p[b + 2], p[b + 3]]);
        }
        off += 32;
        out.push(WinInfo {
            owner: v[0],
            id: v[1],
            x: v[2],
            y: v[3],
            w: v[4],
            h: v[5],
            state: v[6],
            role: v[7],
            title: String::new(),
            icon: Vec::new(),
        });
    }
    for w in out.iter_mut() {
        if off + 4 > p.len() {
            break;
        }
        let n = u32::from_le_bytes([p[off], p[off + 1], p[off + 2], p[off + 3]]) as usize;
        off += 4;
        if off + n > p.len() {
            break;
        }
        w.title = String::from_utf8_lossy(&p[off..off + n]).into_owned();
        off += n;
    }
    // 图标块：与标题块逐窗对齐；老服务端没有这一段，`off` 到头就停。
    for w in out.iter_mut() {
        if off + 4 > p.len() {
            break;
        }
        let n = u32::from_le_bytes([p[off], p[off + 1], p[off + 2], p[off + 3]]) as usize;
        off += 4;
        if off + n > p.len() {
            break;
        }
        w.icon = p[off..off + n].to_vec();
        off += n;
    }
    out
}

/// `PlatformWindow` 需要按值返回 boxed trait object；把 `Rc` 包一层，
/// 让平台仍能在事件循环里持有窗口引用。
struct WindowHandleWrapper(Rc<FormaWindow>);

impl raw_window_handle::HasWindowHandle for WindowHandleWrapper {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        raw_window_handle::HasWindowHandle::window_handle(self.0.as_ref())
    }
}

impl raw_window_handle::HasDisplayHandle for WindowHandleWrapper {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        raw_window_handle::HasDisplayHandle::display_handle(self.0.as_ref())
    }
}

impl PlatformWindow for WindowHandleWrapper {
    fn bounds(&self) -> gpui::Bounds<gpui::Pixels> {
        self.0.bounds()
    }
    fn is_maximized(&self) -> bool {
        self.0.is_maximized()
    }
    fn window_bounds(&self) -> gpui::WindowBounds {
        self.0.window_bounds()
    }
    fn content_size(&self) -> gpui::Size<gpui::Pixels> {
        self.0.content_size()
    }
    fn resize(&mut self, size: gpui::Size<gpui::Pixels>) {
        if let Some(w) = Rc::get_mut(&mut self.0) {
            w.resize(size)
        }
    }
    fn scale_factor(&self) -> f32 {
        self.0.scale_factor()
    }
    fn appearance(&self) -> gpui::WindowAppearance {
        self.0.appearance()
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.0.display()
    }
    fn mouse_position(&self) -> gpui::Point<gpui::Pixels> {
        self.0.mouse_position()
    }
    fn modifiers(&self) -> gpui::Modifiers {
        self.0.modifiers()
    }
    fn capslock(&self) -> gpui::Capslock {
        self.0.capslock()
    }
    fn set_input_handler(&mut self, h: PlatformInputHandler) {
        if let Some(w) = Rc::get_mut(&mut self.0) {
            w.set_input_handler(h)
        }
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        Rc::get_mut(&mut self.0).and_then(|w| w.take_input_handler())
    }
    fn prompt(
        &self,
        level: gpui::PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[gpui::PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        self.0.prompt(level, msg, detail, answers)
    }
    fn activate(&self) {
        self.0.activate()
    }
    fn is_active(&self) -> bool {
        self.0.is_active()
    }
    fn is_hovered(&self) -> bool {
        self.0.is_hovered()
    }
    fn background_appearance(&self) -> gpui::WindowBackgroundAppearance {
        self.0.background_appearance()
    }
    fn set_title(&mut self, title: &str) {
        // 走 &self 的路径：Rc::get_mut 在这里几乎永远拿不到独占引用。
        self.0.title_set(title);
    }
    fn set_background_appearance(&self, bg: gpui::WindowBackgroundAppearance) {
        self.0.set_background_appearance(bg)
    }
    fn minimize(&self) {
        self.0.minimize()
    }
    fn zoom(&self) {
        self.0.zoom()
    }
    fn toggle_fullscreen(&self) {
        self.0.toggle_fullscreen()
    }
    fn is_fullscreen(&self) -> bool {
        self.0.is_fullscreen()
    }
    fn on_request_frame(&self, cb: Box<dyn FnMut(RequestFrameOptions)>) {
        self.0.on_request_frame(cb)
    }
    fn on_input(&self, cb: Box<dyn FnMut(gpui::PlatformInput) -> gpui::DispatchEventResult>) {
        self.0.on_input(cb)
    }
    fn on_active_status_change(&self, cb: Box<dyn FnMut(bool)>) {
        self.0.on_active_status_change(cb)
    }
    fn on_hover_status_change(&self, cb: Box<dyn FnMut(bool)>) {
        self.0.on_hover_status_change(cb)
    }
    fn on_resize(&self, cb: Box<dyn FnMut(gpui::Size<gpui::Pixels>, f32)>) {
        self.0.on_resize(cb)
    }
    fn on_moved(&self, cb: Box<dyn FnMut()>) {
        self.0.on_moved(cb)
    }
    fn on_should_close(&self, cb: Box<dyn FnMut() -> bool>) {
        self.0.on_should_close(cb)
    }
    fn on_hit_test_window_control(&self, cb: Box<dyn FnMut() -> Option<gpui::WindowControlArea>>) {
        self.0.on_hit_test_window_control(cb)
    }
    fn on_close(&self, cb: Box<dyn FnOnce()>) {
        self.0.on_close(cb)
    }
    fn on_appearance_changed(&self, cb: Box<dyn FnMut()>) {
        self.0.on_appearance_changed(cb)
    }
    fn draw(&self, scene: &gpui::Scene) {
        self.0.draw(scene)
    }
    fn sprite_atlas(&self) -> Arc<dyn gpui::PlatformAtlas> {
        self.0.sprite_atlas()
    }
    fn is_subpixel_rendering_supported(&self) -> bool {
        self.0.is_subpixel_rendering_supported()
    }
    fn gpu_specs(&self) -> Option<gpui::GpuSpecs> {
        None
    }
    fn update_ime_position(&self, bounds: gpui::Bounds<gpui::Pixels>) {
        self.0.update_ime_position(bounds)
    }
    fn insets(&self) -> gpui::WindowInsets {
        self.0.insets()
    }
    fn window_controls(&self) -> gpui::WindowControls {
        self.0.window_controls()
    }
    fn window_decorations(&self) -> gpui::Decorations {
        self.0.window_decorations()
    }
    fn inner_window_bounds(&self) -> gpui::WindowBounds {
        self.0.inner_window_bounds()
    }
    fn request_decorations(&self, d: gpui::WindowDecorations) {
        self.0.request_decorations(d)
    }
    fn start_window_move(&self) {
        self.0.start_window_move()
    }
    fn start_window_resize(&self, edge: gpui::ResizeEdge) {
        self.0.start_window_resize(edge)
    }
    fn map_window(&mut self) -> Result<()> {
        Ok(())
    }
    fn play_system_bell(&self) {
        self.0.play_system_bell()
    }
}
