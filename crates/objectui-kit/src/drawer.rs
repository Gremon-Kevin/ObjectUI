//! Drawer widget — side-slide overlay panel（v2：窗口级浮层 + 响应式）。
//!
//! `Drawer::new()` builder：`.open(bool)` / `.side(Side)` / `.on_close(Fn(&mut App))`
//! / `.child(...)`。渲染：**窗口级浮层**（[`gpui::WindowOverlay`]）——absolute
//! 全屏遮罩 + 内容贴指定边，以窗口根坐标布局（修复 v0 在滚动容器内 absolute
//! 错位：遮罩高度=内容高度、面板跑到视口外、滚动条越过遮罩）。
//!
//! **响应式（v2）**：面板尺寸跟随视口：
//! - Left/Right 抽屉：宽 = `min(400px, 40vw)`、高 = 视口高。固定 240 在窗口缩
//!   小时（小于 600px）就挤掉内容；用百分比 + 上限让最大化窗口仍看得到"抽屉
//!   内容"，小窗口也能完整显示内嵌子元素。
//! - Top/Bottom 抽屉：高 = `min(300px, 30vh)`、水平撑满。
//!
//! **淡入动画已移除**（同 Dialog 理由）。
//!
//! **deferred**：滑动动画（spring/on_next_frame）、Esc 关闭、focus trap。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use objectui_core as gpui;
use gpui::{
    AnyElement, Animation, AnimationExt, App, Div, ElementId, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, WindowOverlay, div, px, relative, rgba,
};

/// 关闭动画状态（按元素 id key）：`open` 变 false 后记录关闭时刻，期间继续
/// 渲染浮层（播放退出动画），时长到后真正移除。thread_local（UI 主线程）。
thread_local! {
    static CLOSE_AT: RefCell<HashMap<String, Instant>> = RefCell::new(HashMap::new());
    /// 打开时刻（animator 自算进度用——overlay 动画状态每帧丢，不能用
    /// with_animation 内部进度；thread_local 时刻保证动画连续不闪烁）。
    static OPEN_AT: RefCell<HashMap<String, Instant>> = RefCell::new(HashMap::new());
    /// 上一帧 open 状态：区分"刚关闭"（true→false → 播退出动画）与
    /// "持续关闭"（一直 false → 直接 empty，否则 closing 反复触发 → 闪烁）。
    static PREV_OPEN: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
}
/// 关闭动画时长。300ms：panel 滑入距离大（400/300px），需要更长时间才流畅——
/// 240ms 用户反馈"太快"。
const CLOSE_ANIM_DURATION: Duration = Duration::from_millis(300);
/// quint ease-out：快速启动减速停止。
fn ease_out_quint(delta: f32) -> f32 {
    1.0 - (1.0 - delta).powi(5)
}

/// 抽屉贴边方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn label(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Top => "top",
            Side::Bottom => "bottom",
        }
    }
}

/// Drawer builder。
pub struct Drawer {
    open: bool,
    side: Side,
    on_close: Option<Rc<dyn Fn(&mut App) + 'static>>,
    children: Vec<AnyElement>,
    id: Option<ElementId>,
    /// 主题（None = 内置白色面板兜底）。`.themed()` 写入。
    theme: Option<objectui_theme::Theme>,
}

impl Drawer {
    pub fn new() -> Self {
        Self {
            open: false,
            side: Side::Left,
            on_close: None,
            children: Vec::new(),
            id: None,
            theme: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn child(mut self, c: impl IntoElement) -> Self {
        self.children.push(c.into_any_element());
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// 应用主题：面板底色/文字色从 `theme.color` 解析（Light/Dark 跟随）。
    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.theme = Some(theme.clone());
        self
    }

    /// 把 side 应用到 panel div（贴边 + 响应式尺寸）。
    /// - Left/Right：宽 = min(400px, 40vw)，高 视口高
    /// - Top/Bottom：宽 视口宽，高 = min(300px, 30vh)
    fn panel_style(self_side: Side, panel: Div) -> Div {
        match self_side {
            Side::Left => panel.left_0().top_0().h_full().w(relative(0.4)).max_w(px(400.)),
            Side::Right => panel.right_0().top_0().h_full().w(relative(0.4)).max_w(px(400.)),
            Side::Top => panel.top_0().left_0().w_full().h(relative(0.3)).max_h(px(300.)),
            Side::Bottom => panel.bottom_0().left_0().w_full().h(relative(0.3)).max_h(px(300.)),
        }
    }
}

impl Default for Drawer {
    fn default() -> Self {
        Self::new()
    }
}

impl IntoElement for Drawer {
    type Element = WindowOverlay;

    fn into_element(self) -> Self::Element {
        let Drawer {
            open,
            on_close,
            children,
            id: opt_id,
            theme,
            side,
        } = self;
        let id = opt_id.unwrap_or_else(|| "kit-drawer".into());
        let key = format!("{id:?}");
        if !open {
            // 仅"刚关闭"（open true→false）播退出动画；持续关闭直接 empty
            //（否则每帧重新记录关闭时刻 → closing 反复触发 → 闪烁）。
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
            return Self::render(id, on_close, children, theme, side, false);
        }
        CLOSE_AT.with(|m| m.borrow_mut().remove(&key));
        OPEN_AT.with(|m| {
            m.borrow_mut()
                .entry(key.clone())
                .or_insert_with(Instant::now);
        });
        PREV_OPEN.with(|m| m.borrow_mut().insert(key, true));
        Self::render(id, on_close, children, theme, side, true)
    }
}

impl Drawer {
    /// 渲染浮层（含打开/关闭动画）。`opening=true` 正向（panel 从边缘滑入 +
    /// 遮罩变暗）；`false` 反向（panel 滑回边缘 + 遮罩变亮）。退出用独立的
    /// 动画 id（"-out"）——Animation 元素 oneshot 完成后不会自动重播。
    fn render(
        id: ElementId,
        on_close: Option<Rc<dyn Fn(&mut App) + 'static>>,
        children: Vec<AnyElement>,
        theme: Option<objectui_theme::Theme>,
        side: Side,
        opening: bool,
    ) -> WindowOverlay {
        // panel 自身承担 stop_propagation：作为 overlay 的直接 child（absolute
        // 定位），containing block = overlay 视口。若包一层普通 div 再挂
        // on_click，panel 的 absolute 会相对 0 宽包装 div → 贴边偏移错位
        // （如 right 抽屉跑到 x=-240 视口外）。
        let (panel_bg, panel_fg) = match &theme {
            Some(t) => (t.color.bg, t.color.fg),
            None => (gpui::white(), gpui::black()),
        };
        let panel: Div = Self::panel_style(
            side,
            div()
                .absolute()
                .bg(panel_bg)
                .text_color(panel_fg)
                .p(px(16.))
                .children(children),
        );
        // 打开动画：panel 从对应边缘滑入（左右 400px / 上下 300px——max 尺寸
        // 覆盖视口外起点），遮罩淡入。一次性播放，不影响后续交互。
        // ⚠️ **animator 自算进度（thread_local 时刻）**：overlay 浮层元素状态
        // 每帧丢（Animation fresh → with_animation 重播 → 闪烁）；with_animation
        // 只驱动重绘，进度由 OPEN_AT/CLOSE_AT 算。
        let anim = |dur| {
            Animation::new(dur).with_easing(ease_out_quint)
        };
        let key = format!("{id:?}");
        let panel_key = key.clone();
        let suffix = if opening { "" } else { "-out" };
        let (dx, dy) = match side {
            Side::Left => (-400.0, 0.0),
            Side::Right => (400.0, 0.0),
            Side::Top => (0.0, -300.0),
            Side::Bottom => (0.0, 300.0),
        };
        // **无遮罩**（同 Dialog——用户要求不要黑色图层）。交互层（size_full）
        // 承载点击外部关闭；panel 贴边定位（absolute 相对交互层视口）。
        // panel 先 stop_propagation 再滑入/滑出动画。
        let panel = panel
            .id("kit-drawer-panel")
            .on_click(|_evt, _win, cx| cx.stop_propagation())
            .with_animation(
                format!("{:?}-panel-anim{suffix}", id),
                anim(CLOSE_ANIM_DURATION),
                move |el, _| {
                    let k = panel_key.clone();
                    let p = if opening {
                        OPEN_AT.with(|m| {
                            let since = *m.borrow().get(&k).unwrap_or(&Instant::now());
                            ease_out_quint((since.elapsed().as_secs_f32() / 0.300).min(1.0))
                        })
                    } else {
                        let since = CLOSE_AT
                            .with(|m| m.borrow().get(&k).copied())
                            .unwrap_or_else(Instant::now);
                        let t = (since.elapsed().as_secs_f32() / 0.300).min(1.0);
                        1.0 - ease_out_quint(t)
                    };
                    el.translate_x(px(dx * (1.0 - p)))
                        .translate_y(px(dy * (1.0 - p)))
                },
            );
        if let Some(cb) = on_close {
            // 交互层（透明）：点击空白 → on_close；panel 自身 stop_propagation。
            let base = div()
                .id(id.clone())
                .role(gpui::Role::Dialog)
                .aria_label("Drawer")
                .on_click(move |_evt, _win, cx| (cb)(cx))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(panel);
            WindowOverlay::new(id, base)
        } else {
            let base = div()
                .id(id.clone())
                .role(gpui::Role::Dialog)
                .aria_label("Drawer")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(panel);
            WindowOverlay::new(id, base)
        }
    }
}

impl std::fmt::Display for Side {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.label())
    }
}
