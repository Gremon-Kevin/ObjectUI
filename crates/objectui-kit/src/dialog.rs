//! Dialog widget — modal overlay（v2：窗口级浮层，无淡入动画）。
//!
//! `Dialog::new()` builder：`.open(bool)` 控制显隐，`.on_close(Fn(&mut App))`
//! 点击遮罩（外部）时回调，`.child(...)` 注入居中卡片内容。
//!
//! **实现（v2，窗口级浮层）**：返回 [`gpui::WindowOverlay`] 提交器——树内零
//! 尺寸占位，prepaint 时把 overlay（absolute 全屏遮罩 + flex 居中卡片）注册
//! 到 `Window` 浮层槽，由 draw_roots 以**窗口根坐标** prepaint + 最后 paint。
//! 这修复了 v0 在滚动容器（ScrollView）内 absolute 定位的坐标错位：
//! taffy 把 absolute 的 containing block 解析为滚动内容坐标系 → 遮罩高度
//! = 内容高度、卡片跑到视口外（呼出失败）、滚动条越过遮罩。v2 浮层始终
//! 覆盖整个视口且盖住滚动条。
//!
//! **淡入动画已移除**：v0 的 200ms fade（with_animation）在浮层提升到窗口
//! 级后，综合测试日志（动画状态在 overlay 跨帧 GlobalElementId 偶尔不稳）
//! + 用户反馈"按钮要等几秒/hover 才显示"，去掉动画直接全 opacity 呼出
//! 以避免浮层叠加动画的视觉错觉（淡入期间按钮透明度低 → hover 背景变亮
//! 时才"明显"）。**deferred**：Esc 关闭（需 `on_key_down`）、focus trap。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use objectui_core as gpui;
use gpui::{
    AnyElement, Animation, AnimationExt, App, Div, ElementId, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, WindowOverlay, div, px,
};

/// 关闭动画状态（按元素 id key）：`open` 变 false 后记录关闭时刻，期间继续
/// 渲染浮层（播放退出动画），时长到后真正移除（empty）。thread_local 而非
/// 元素状态——into_element 消费 self 且无 cx，无法挂元素状态/定时器。
thread_local! {
    static CLOSE_AT: RefCell<HashMap<String, Instant>> = RefCell::new(HashMap::new());
    /// 打开时刻（animator 自算进度用——overlay 动画状态每帧丢，不能用
    /// with_animation 内部进度；thread_local 时刻保证动画连续不闪烁）。
    static OPEN_AT: RefCell<HashMap<String, Instant>> = RefCell::new(HashMap::new());
    /// 上一帧 open 状态：区分"刚关闭"（true→false 过渡 → 播退出动画）与
    /// "持续关闭"（一直 false → 直接 empty——否则每帧重新记录关闭时刻 →
    /// closing 周期反复触发 → 闪烁）。
    static PREV_OPEN: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
}
/// 关闭动画时长。300ms（同 Drawer）：抽屉式"推出"滑入/滑出。
const CLOSE_ANIM_DURATION: Duration = Duration::from_millis(300);
/// quint ease-out：快速启动减速停止。
fn ease_out_quint(delta: f32) -> f32 {
    1.0 - (1.0 - delta).powi(5)
}
/// ease-out-back：**超调后回弹**（"弹出来"的手感）——位置先冲过目标再回正，
/// 配合 opacity 构成弹窗弹出效果（非渐入）。
fn ease_out_back(delta: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (delta - 1.0).powi(3) + c1 * (delta - 1.0).powi(2)
}

/// Dialog builder。构造 [`Dialog::new`]，链 `.open`/`.on_close`/`.child`/`.id`/`.themed`。
pub struct Dialog {
    open: bool,
    on_close: Option<Rc<dyn Fn(&mut App) + 'static>>,
    children: Vec<AnyElement>,
    id: Option<ElementId>,
    /// 主题（None = 内置白色卡片兜底）。`.themed()` 写入。
    theme: Option<objectui_theme::Theme>,
}

impl Dialog {
    pub fn new() -> Self {
        Self {
            open: false,
            on_close: None,
            children: Vec::new(),
            id: None,
            theme: None,
        }
    }

    /// 是否展开。`false` → 空浮层提交器（树内占位，不破坏布局）。
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// 点击遮罩（Dialog 外部）时回调（点击卡片内不触发）。
    pub fn on_close(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    /// 居中卡片内容。可多次 `.child` 累积。
    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
        self
    }

    /// 元素 id（多 Dialog 同级各传唯一值，避免交互 state cache 冲突）。
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// 应用主题：卡片底色/文字色从 `theme.color` 解析（Light/Dark 跟随主题）。
    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.theme = Some(theme.clone());
        self
    }
}

impl Default for Dialog {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Dialog {
    type Element = WindowOverlay;

    fn into_element(self) -> Self::Element {
        let Dialog {
            open,
            on_close,
            children,
            id: opt_id,
            theme,
        } = self;
        let id = opt_id.unwrap_or_else(|| "kit-dialog".into());
        let key = format!("{id:?}");
        if !open {
            // 仅"刚关闭"（open 从 true 变 false）播退出动画；持续关闭直接
            // empty（否则每帧重新记录关闭时刻 → closing 反复触发 → 闪烁）。
            let was_open = PREV_OPEN.with(|m| m.borrow().get(&key).copied()).unwrap_or(false);
            if was_open {
                CLOSE_AT.with(|m| {
                    if m.borrow().get(&key).is_none() {
                        m.borrow_mut().insert(key.clone(), Instant::now());
                    }
                });
            }
            let done = match CLOSE_AT.with(|m| m.borrow().get(&key).copied()) {
                Some(t) => t.elapsed() >= CLOSE_ANIM_DURATION,
                None => true,
            };
            if done || !was_open {
                CLOSE_AT.with(|m| m.borrow_mut().remove(&key));
                PREV_OPEN.with(|m| m.borrow_mut().insert(key.clone(), false));
                return WindowOverlay::empty(id);
            }
            PREV_OPEN.with(|m| m.borrow_mut().insert(key, false));
            return Self::render(id, on_close, children, theme, false);
        }
        // 打开：清除残留的关闭状态；记录打开时刻（animator 自算进度）。
        CLOSE_AT.with(|m| m.borrow_mut().remove(&key));
        OPEN_AT.with(|m| {
            m.borrow_mut()
                .entry(key.clone())
                .or_insert_with(Instant::now);
        });
        PREV_OPEN.with(|m| m.borrow_mut().insert(key, true));
        Self::render(id, on_close, children, theme, true)
    }
}

impl Dialog {
    /// 渲染浮层（含打开/关闭动画）。`opening=true` 正向（淡入+上移/遮罩变暗），
    /// `false` 反向（淡出+下落/遮罩变亮）。退出用独立的动画 id（"-out"），
    /// 否则 Animation 元素状态（oneshot 已完成）不会重播。
    fn render(
        id: ElementId,
        on_close: Option<Rc<dyn Fn(&mut App) + 'static>>,
        children: Vec<AnyElement>,
        theme: Option<objectui_theme::Theme>,
        opening: bool,
    ) -> WindowOverlay {
        // 卡片：消费 children（主题色圆角 padding）。
        // 卡片底色/文字色跟随主题（Light=白底黑字；Dark=深底浅字）——不再
        // 硬编码 white/black。父容器可能设 text-color=white（深色主题），
        // 卡片自身显式设 text_color 覆盖继承。
        let (card_bg, card_fg) = match &theme {
            Some(t) => (t.color.bg, t.color.fg),
            None => (gpui::white(), gpui::black()),
        };
        let card: Div = div()
            .bg(card_bg)
            .text_color(card_fg)
            .rounded(px(8.))
            .p(px(16.))
            .min_w(px(240.))
            .children(children);
        // 动画：quint ease-out。打开 0→1；关闭反向（1-t）。退出动画用独立
        // 动画 id（"-out"）——Animation 元素 oneshot 完成后不会自动重播。
        // ⚠️ **animator 自算进度（thread_local 时刻）**：overlay 浮层的元素
        // 状态每帧丢失（GlobalElementId 不参与 accessed 保留 → Animation 状态
        // fresh → with_animation 每帧重播 → 闪烁）。with_animation 只用来
        // 驱动重绘（request_animation_frame），进度由 OPEN_AT/CLOSE_AT 算。
        // 卡片先加 stop_propagation（点击卡片不关弹窗），再包动画。
        let anim = |dur| {
            Animation::new(dur).with_easing(ease_out_quint)
        };
        let key = format!("{id:?}");
        let card_key = key.clone();
        let suffix = if opening { "" } else { "-out" };
        let card = card
            .id("kit-dialog-card")
            .on_click(|_evt, _win, cx| cx.stop_propagation())
            .with_animation(
                format!("{:?}-card-anim{suffix}", id),
                anim(CLOSE_ANIM_DURATION),
                // **抽屉式"推出"**（用户要求：不要弹出动画，和抽屉一样推出）：
                // 从视口下方 800px 外滑入到中央（ease_out_quint，300ms，同
                // Drawer）——不透明滑入（无淡入），无回弹（ease_out_back 的
                // 超调曾产生"黑块"观感）。起点在视口外 → 全程无"视口内黑块"。
                // 进度自算（thread_local 时刻）——overlay 动画状态每帧丢。
                move |el, _| {
                    let k = card_key.clone();
                    let ty = if opening {
                        let since = OPEN_AT
                            .with(|m| m.borrow().get(&k).copied())
                            .unwrap_or_else(Instant::now);
                        let t = (since.elapsed().as_secs_f32() / 0.300).min(1.0);
                        let p = ease_out_quint(t);
                        (1.0 - p) * 800.0
                    } else {
                        let since = CLOSE_AT
                            .with(|m| m.borrow().get(&k).copied())
                            .unwrap_or_else(Instant::now);
                        let t = (since.elapsed().as_secs_f32() / 0.300).min(1.0);
                        let p = ease_out_quint(t);
                        p * 800.0
                    };
                    el.translate_y(px(ty))
                },
            );
        // **无遮罩**（用户要求：对话框下面不应有黑色图层）。交互层（size_full
        // + flex 居中）承载点击外部关闭 + 卡片居中；卡片自身 stop_propagation
        // 防冒泡。AnimationElement 无 id/on_click 方法 → 卡片先挂交互再包动画。
        if let Some(cb) = on_close {
            let base = div()
                .id(id.clone())
                .role(gpui::Role::Dialog)
                .aria_label("Dialog")
                .on_click(move |_evt, _win, cx| (cb)(cx))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(card);
            WindowOverlay::new(id, base)
        } else {
            let base = div()
                .id(id.clone())
                .role(gpui::Role::Dialog)
                .aria_label("Dialog")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(card);
            WindowOverlay::new(id, base)
        }
    }
}
