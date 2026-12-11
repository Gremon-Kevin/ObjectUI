//! `TextInputState` — 可编辑文本输入实体。
//!
//! 实现 `EntityInputHandler` trait + `Render`。`on_key_down` 处理 ASCII
//! 键盘输入；`EntityInputHandler` 供平台 IME 路径（Win32 暂无完整 IME）。
//! `FocusHandle` 管理焦点；点击聚焦；on_change 回调通知值变化。

use std::ops::Range;
use std::rc::Rc;

use objectui_core as gpui;
use gpui::{
    App, Bounds, Context, ElementInputHandler, EventEmitter, FocusHandle, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, Modifiers, MouseDownEvent,
    ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, StyledText, UTF16Selection, UnderlineStyle,
    Window, canvas, div, px,
};
use gpui::{EntityInputHandler, HighlightStyle};

pub struct TextInputState {
    text: SharedString,
    cursor: usize,
    focus_handle: FocusHandle,
    on_change: Option<Rc<dyn Fn(&str, &mut App)>>,
    /// 单行输入框回车回调（`on_submit`）。
    ///
    /// 焦点在输入框上时 `enter` 不会冒泡给宿主的 `on_key_down`，宿主想"回车
    /// 提交"只能挂这里。多行输入框不触发（回车是换行）。
    on_submit: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
    /// IME composition（未 commit 的候选串）。`marked_range` 是 **UTF-16**
    /// 偏移（与 `EntityInputHandler` 约定一致），覆盖 `text` 中尚未 commit
    /// 的段落。`None` = 无进行中的 composition。
    marked_range: Option<Range<usize>>,
    /// 多行输入：`enter` 插入 `\n`（TextArea）；false = 单行（TextField，
    /// enter 忽略）。
    multiline: bool,
    /// 输入框最小高度（multiline TextArea 用，如 60px）。
    min_height: Pixels,
    /// 主题（None = 内置半透明白兜底）。`.themed()` 写入。
    theme: Option<objectui_theme::Theme>,
    /// 「裸」模式：不画自己的底/边/内边距/最小高度，只画文本与光标。
    /// 给宿主把输入框嵌进自己做好的框里（files 的行内重命名）。
    /// 皮肤由 `.oui` 的容器负责——样式只有一处。
    bare: bool,
    /// 裸模式下的文字色（光标同色）。None = 走主题 fg。
    bare_fg: Option<Hsla>,
    /// 遮蔽显示（密码框）：每个字符都画成这个 mask 字符，真实文本、光标
    /// 位置、删除/插入逻辑全部不变。`None` = 明文（普通输入框）。
    obscure: Option<char>,
}

impl TextInputState {
    pub fn new(initial: impl Into<SharedString>, cx: &mut App) -> Self {
        let text: SharedString = initial.into();
        let cursor = text.len();
        Self {
            text,
            cursor,
            focus_handle: cx.focus_handle(),
            on_change: None,
            on_submit: None,
            marked_range: None,
            multiline: false,
            min_height: px(32.),
            theme: None,
            bare: false,
            bare_fg: None,
            obscure: None,
        }
    }

    /// 密码框：渲染时每个字符画成 `mask`（通常 `'•'`）。
    ///
    /// 只影响**显示**：`text()` 仍返回真实口令，光标/选区/退格都按真实字符
    /// 走。登录管理器（greetd）的密码框用它，不再另写一个输入控件。
    pub fn obscure(mut self, mask: char) -> Self {
        self.obscure = Some(mask);
        self
    }

    /// 裸模式：宿主自己画框（`.oui` 容器），这里只出文本 + 光标。
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self.min_height = px(0.);
        self
    }

    /// 裸模式的文字/光标色（通常由调用方按主题或自己的配色给）。
    pub fn bare_fg(mut self, fg: Hsla) -> Self {
        self.bare_fg = Some(fg);
        self
    }

    /// 把光标挪到末尾（新建输入框时定位在文件名尾部，方便改扩展名）。
    pub fn cursor_to_end(&mut self) {
        self.cursor = self.text.len();
    }

    /// 设为多行（TextArea）。enter 插入换行；渲染顶部对齐 + 预换行。
    pub fn multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    /// 设置输入框最小高度（multiline 文本域用；单行默认 32px）。
    pub fn min_height(mut self, h: Pixels) -> Self {
        self.min_height = h;
        self
    }

    /// 应用主题：底色/文字/边框从 `theme.color` 解析（Light/Dark 跟随）。
    pub fn themed(mut self, theme: &objectui_theme::Theme) -> Self {
        self.theme = Some(theme.clone());
        self
    }

    pub fn on_change<F>(&mut self, f: F)
    where
        F: Fn(&str, &mut App) + 'static,
    {
        self.on_change = Some(Rc::new(f));
    }

    /// 单行输入框回车提交（`enter` 不冒泡，宿主只能挂在这里）。
    pub fn on_submit<F>(&mut self, f: F)
    where
        F: Fn(&mut Window, &mut App) + 'static,
    {
        self.on_submit = Some(Rc::new(f));
    }

    pub fn text(&self) -> &SharedString {
        &self.text
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// 外部值覆写（controller 值变 → 同步文本；调用方判断"值不同"）。
    pub fn set_text(&mut self, text: impl Into<SharedString>) {
        self.text = text.into();
        self.cursor = self.text.len();
        self.marked_range = None;
    }

    fn utf8_to_utf16(&self, offset: usize) -> usize {
        let mut count = 0;
        for (i, c) in self.text.char_indices() {
            if i >= offset {
                break;
            }
            count += c.len_utf16();
        }
        count
    }

    fn utf16_to_utf8(&self, offset: usize) -> usize {
        let mut utf16_count = 0;
        for (i, c) in self.text.char_indices() {
            if utf16_count >= offset {
                return i;
            }
            utf16_count += c.len_utf16();
        }
        self.text.len()
    }

    fn do_replace(&mut self, range: Option<std::ops::Range<usize>>, new_text: &str, cx: &mut Context<Self>) {
        let mut s = self.text.to_string();
        let (start, end) = match range {
            Some(r) => (self.utf16_to_utf8(r.start), self.utf16_to_utf8(r.end)),
            None => (self.cursor, self.cursor),
        };
        let start = start.min(s.len());
        let end = end.min(s.len());
        s.replace_range(start..end, new_text);
        self.cursor = (start + new_text.len()).min(s.len());
        self.text = SharedString::from(s);
        // commit 路径（replace_text_in_range）：清除进行中的 composition。
        self.marked_range = None;
        if let Some(f) = &self.on_change {
            let f = f.clone();
            let t = self.text.clone();
            f(&t, cx);
        }
        cx.notify();
    }

    /// IME composition 替换 + 标记：替换 `range`（None=marked_range 或 cursor）
    /// 为 `new_text`，并把新插入段标为 marked（未 commit），**不** 触发
    /// on_change（候选串未 commit，业务层不感知）。notify 重渲染显示下划线。
    fn do_replace_and_mark(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        new_text: &str,
        cx: &mut Context<Self>,
    ) {
        let mut s = self.text.to_string();
        // None → 优先替换当前 marked_range（若有），否则 cursor 处插入。
        let (start, end) = match range {
            Some(r) => (self.utf16_to_utf8(r.start), self.utf16_to_utf8(r.end)),
            None => match &self.marked_range {
                Some(mr) => (self.utf16_to_utf8(mr.start), self.utf16_to_utf8(mr.end)),
                None => (self.cursor, self.cursor),
            },
        };
        let start = start.min(s.len());
        let end = end.min(s.len());
        s.replace_range(start..end, new_text);
        self.text = SharedString::from(s);
        let new_len_utf16 = new_text.encode_utf16().count();
        let mark_start_utf16 = self.utf8_to_utf16(start);
        self.marked_range = Some(mark_start_utf16..mark_start_utf16 + new_len_utf16);
        self.cursor = (start + new_text.len()).min(self.text.len());
        // composition 未 commit：不触发 on_change。
        cx.notify();
    }
}

impl EntityInputHandler for TextInputState {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        _adjusted: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let s = self.utf16_to_utf8(range.start);
        let e = self.utf16_to_utf8(range.end);
        self.text.get(s..e).map(|s| s.to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let p = self.utf8_to_utf16(self.cursor);
        Some(UTF16Selection { range: p..p, reversed: false })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        self.marked_range.clone()
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.is_some() {
            self.marked_range = None;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.do_replace(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        new_text: &str,
        _nsr: Option<std::ops::Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.do_replace_and_mark(range, new_text, cx);
    }

    fn bounds_for_range(
        &mut self,
        _r: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self, _p: Point<Pixels>, _w: &mut Window, _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl EventEmitter<()> for TextInputState {}

impl gpui::Render for TextInputState {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_focused = self.focus_handle.is_focused(window);
        // 遮蔽态：文本整体换成 mask，光标算成「mask 字节数」的偏移。
        let (text, cursor) = match self.obscure {
            Some(mask) => {
                let mut shown = String::with_capacity(self.text.len());
                for _ in self.text.chars() {
                    shown.push(mask);
                }
                let before = self.text[..self.cursor.min(self.text.len())].chars().count();
                let caret = before * mask.len_utf8();
                (SharedString::from(shown), caret)
            }
            None => (self.text.clone(), self.cursor),
        };
        let obscure = self.obscure.is_some();
        let focus = self.focus_handle.clone();
        let entity = cx.entity();
        // Separate clones for the input-handler canvas (the on_mouse_down /
        // on_key_down closures above consume `focus` / `entity` by move).
        let focus_for_handler = self.focus_handle.clone();
        let entity_for_handler = cx.entity();

        // 底色/文字/边框跟随主题（Light=浅底深字；Dark=深底浅字）——
        // 不再硬编码半透明白/黑。focus 边框用主题 primary。
        let bare = self.bare;
        let (bg, mut fg, border, focus_border) = match &self.theme {
            Some(t) => (
                t.color.bg,
                t.color.fg,
                t.color.border,
                t.color.primary,
            ),
            None => (
                gpui::hsla(0., 0., 1., 0.25),
                gpui::black(),
                gpui::hsla(0., 0., 0.7, 1.),
                gpui::hsla(0.6, 0.8, 0.6, 1.),
            ),
        };
        if let Some(c) = self.bare_fg {
            fg = c;
        }
        let mut base = div()
            .min_h(self.min_height)
            .w_full()
            .flex()
            .items_center()
            .id("text-input-state")
            .role(gpui::Role::TextInput)
            .aria_label("Text input")
            .track_focus(&focus)
            .on_mouse_down(gpui::MouseButton::Left, move |_e: &MouseDownEvent, w: &mut Window, cx: &mut App| {
                focus.focus(w, cx);
            });
        // 裸模式：底/边/内边距全交给宿主容器（`.oui`），这里只出文字与光标。
        if bare {
            base = base.text_color(fg);
        } else {
            base = base
                .px(px(8.))
                .py(px(4.))
                .bg(bg)
                .text_color(fg)
                .border_1()
                .border_color(if is_focused { focus_border } else { border });
        }
        if self.multiline {
            // 多行：顶部对齐 + 允许换行（\n 换行）。
            base = base.items_start();
        }

        // 渲染文本 + 光标。IME composition（marked_range）期间，给候选串
        // 加下划线 highlight（不显示文本光标，光标在候选串末尾）。
        let marked_utf16 = if obscure { None } else { self.marked_range.clone() };
        let mark_utf8 = marked_utf16.as_ref().map(|mr| {
            (self.utf16_to_utf8(mr.start), self.utf16_to_utf8(mr.end))
        });
        if is_focused {
            if let Some((ms, me)) = mark_utf8.filter(|(s, e)| s < e) {
                // composition 进行中：整段文本，marked 部分加下划线。
                let underline = HighlightStyle {
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(gpui::black()),
                        wavy: false,
                    }),
                    ..Default::default()
                };
                let st = StyledText::new(text.clone())
                    .with_highlights(std::iter::once((ms..me, underline)));
                base = base.child(st);
            } else {
                let before = text.get(0..cursor).unwrap_or("").to_string();
                let after = text.get(cursor..).unwrap_or("").to_string();
                // 光标颜色跟随文字色（主题 fg）——Dark 主题下黑光标不可见。
                let caret_fg = fg;
                base = base.child(
                    div()
                        .flex()
                        .flex_row()
                        .child(StyledText::new(SharedString::from(before)))
                        .child(div().w(px(1.)).h(px(20.)).bg(caret_fg))
                        .child(StyledText::new(SharedString::from(after))),
                );
            }
        } else {
            base = base.child(StyledText::new(text));
        }

        // 键盘输入（on_key_down 处理 ASCII + 光标移动）
        base = base.on_key_down(move |event: &KeyDownEvent, w: &mut Window, cx: &mut App| {
            let key = event.keystroke.key.as_str();
            let mods = &event.keystroke.modifiers;
            if mods != &Modifiers::none() && !(mods.control || mods.platform) {
                // 忽略带修饰键的输入（Ctrl+A 等），留给 action 处理
                return;
            }
            match key {
                "backspace" => {
                    entity.update(cx, |s, cx| {
                        if s.cursor > 0 {
                            let mut text = s.text.to_string();
                            let prev = text[..s.cursor].char_indices().last();
                            if let Some((i, _)) = prev {
                                text.replace_range(i..s.cursor, "");
                                s.cursor = i;
                                s.text = SharedString::from(text);
                                if let Some(f) = &s.on_change {
                                    let f = f.clone();
                                    let t = s.text.clone();
                                    f(&t, cx);
                                }
                                cx.notify();
                            }
                        }
                    });
                }
                "left" => {
                    entity.update(cx, |s, cx| {
                        if s.cursor > 0 {
                            s.cursor = s.text[..s.cursor]
                                .char_indices()
                                .last()
                                .map(|(i, _)| i)
                                .unwrap_or(0);
                            cx.notify();
                        }
                    });
                }
                "right" => {
                    entity.update(cx, |s, cx| {
                        if s.cursor < s.text.len() {
                            let rest = &s.text[s.cursor..];
                            let next = rest.char_indices().nth(1);
                            if let Some((i, c)) = next {
                                s.cursor += i + c.len_utf8();
                            } else {
                                s.cursor = s.text.len();
                            }
                            cx.notify();
                        }
                    });
                }
                "enter" | "escape" | "tab" => {
                    // enter：多行（TextArea）插入换行；单行（TextField）忽略，
                    // 但会触发 `on_submit`。
                    //
                    // 焦点在输入框上时，`enter` **不会冒泡**到宿主的
                    // `on_key_down`（gpui 的键只投给焦点路径上的元素），所以
                    // 登录页那种"输完口令按回车提交"必须走这里，不能等宿主
                    // 的 key_handler——否则回车永远石沉大海。
                    if key == "enter" {
                        let mut submit = None;
                        entity.update(cx, |s, cx| {
                            if s.multiline {
                                let mut text = s.text.to_string();
                                text.insert_str(s.cursor, "\n");
                                s.cursor += 1;
                                s.text = SharedString::from(text);
                                if let Some(f) = &s.on_change {
                                    let f = f.clone();
                                    let t = s.text.clone();
                                    f(&t, cx);
                                }
                                cx.notify();
                            } else {
                                submit = s.on_submit.clone();
                            }
                        });
                        if let Some(f) = submit {
                            f(w, cx);
                        }
                    }
                }
                _ if key.len() == 1 => {
                    // 可打印字符。两条来源都要认：
                    // - 无 `key_char`：WM_KEYDOWN 直传（旧路径）。
                    // - 有 `key_char`：Forma 的 `EV_KEYBOARD_KEY`（`deliver_keys`
                    //   给每个可打印字节都带 `key_char`）。
                    //
                    // 原来只认第一条，注释说"带 key_char 的走
                    // replace_text_in_range"——但那条路要窗口此刻挂着
                    // `PlatformInputHandler`，而我们没有在 paint 里
                    // `window.handle_input(...)`，`take_input_handler()` 恒为
                    // None，于是带 key_char 的键一路走到这里既不插入也不冒泡，
                    // 输入框永远打不进字（登录页口令框实测）。
                    let ch = event
                        .keystroke
                        .key_char
                        .as_ref()
                        .and_then(|s| s.chars().next())
                        .unwrap_or_else(|| key.chars().next().unwrap());
                    entity.update(cx, |s, cx| {
                        let mut text = s.text.to_string();
                        text.insert_str(s.cursor, &ch.to_string());
                        s.cursor += ch.len_utf8();
                        s.text = SharedString::from(text);
                        if let Some(f) = &s.on_change {
                            let f = f.clone();
                            let t = s.text.clone();
                            f(&t, cx);
                        }
                        cx.notify();
                    });
                }
                _ => {}
            }
        });

        // Register an `ElementInputHandler` during paint so the platform IME
        // path (Win32 WM_IME_COMPOSITION / Wayland zwp_text_input_v3) can
        // reach `replace_text_in_range` via `take_input_handler`. The canvas
        // is absolutely positioned over the field so it doesn't disturb the
        // flex text layout; its paint callback re-registers the handler every
        // frame (handle_input only acts when the focus handle is focused).
        base = base.child(
            canvas(
                |_bounds, _window, _cx| {},
                move |bounds, _state, window, cx| {
                    window.handle_input(
                        &focus_for_handler,
                        ElementInputHandler::new(bounds, entity_for_handler),
                        cx,
                    );
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h_full(),
        );

        base
    }
}

// ─── codegen 路径 entity 缓存 ───────────────────────────────────────
// codegen `gen_text_field` 每帧 `cx.new()` 创建新 entity → entity_id 变 →
// gpui element state cache miss → 光标/焦点每帧重置。此 thread_local 缓存
// 按 span+for_key 键存 `Entity<TextInputState>` 跨帧复用（同 interp 路径
// 的 `VirtualNode.widget_state`）。限制：thread_local 不跨线程；entity
// 随 App 生命周期（App drop 后 handle 的 Weak upgrade 失败 → 自动失效）。

thread_local! {
    static TEXT_INPUT_CACHE: std::cell::RefCell<std::collections::HashMap<String, gpui::Entity<TextInputState>>>
        = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// codegen 路径：按 key 取缓存的 `Entity<TextInputState>`（cache hit → 复用，
/// 保持光标/焦点）。key 由 codegen 从 AST span + for_key 变量生成。
pub fn get_cached_text_input(key: &str) -> Option<gpui::Entity<TextInputState>> {
    TEXT_INPUT_CACHE.with(|c| c.borrow().get(key).cloned())
}

/// `.oui` 的 `Input { input = <Entity<TextInputState>> }`：把宿主自己持有的
/// 输入实体直接塞进布局（与 codegen 的 TwoWay `TextField` 不同，实体由应用
/// 创建，所以光标/焦点/撤销点都能由应用控制）。
pub fn render_input(entity: gpui::Entity<TextInputState>) -> gpui::AnyElement {
    use gpui::IntoElement as _;
    entity.into_any_element()
}

/// codegen 路径：存入 `Entity<TextInputState>` 供后续帧复用。
pub fn set_cached_text_input(key: &str, entity: gpui::Entity<TextInputState>) {
    TEXT_INPUT_CACHE.with(|c| c.borrow_mut().insert(key.to_string(), entity));
}
