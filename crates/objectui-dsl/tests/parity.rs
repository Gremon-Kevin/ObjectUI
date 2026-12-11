//! Phase 0.3 护栏测试（plan §0.3）。
//!
//! 1. **spec 覆盖**：遍历 `examples/*.oui` 的 kit ObjectNode，凡 `find_spec`
//!    命中者都过 `lower_control` 不 panic，且 props/events 名均在 spec 中
//!    （结构性保证——`extract_bindings` 把未匹配单段 binding 归入 `extra`）。
//! 2. **find_map 禁令**：pilot 薄函数（`gen_*`/`compile_*` 5 控件）函数体内
//!    0 命中 `find_map`（仅 `extract_bindings` 允许）。0.6b 全扫后扩展到全部。
//! 3. **lower_control 同构**：两路（codegen/interp）都调同一 `lower_control`，
//!    故 IR 天然同构——本测试只断言单点行为。
//! 4. **classify_div_binding 一致性**：div 族 ObjectNode 的每个 `Stmt::Binding`
//!    经 `classify_div_binding` + `classify_style_path` 分类，结果与预期一致。
//!    kit 控件走 `extract_bindings`（不走 `classify_div_binding`），护栏 drift。

use objectui_dsl::ast::{BindingOp, Member, ObjectNode, Stmt};
use objectui_dsl::control_spec::{extract_bindings, find_spec, lower_control};
use objectui_dsl::semantic::{
    classify_div_binding, classify_style_path, AriaKind, BindingClass, StyleKind,
};
use objectui_dsl::Parser;

/// workspace 根（`crates/objectui-dsl` 的上两级）。
const WORKSPACE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
fn ws(p: &str) -> String {
    format!("{WORKSPACE}/{p}")
}

/// 递归收集 Document 内所有 `ObjectNode`（component render body + 嵌套对象）。
fn collect_objects(stmts: &[Stmt], out: &mut Vec<ObjectNode>) {
    for s in stmts {
        match s {
            Stmt::Object { object, .. } => {
                out.push(object.clone());
                collect_objects(&object.members, out);
            }
            Stmt::For { body, .. } => collect_objects(body, out),
            Stmt::If { branches, else_body, .. } => {
                for (_, b) in branches {
                    collect_objects(b, out);
                }
                if let Some(eb) = else_body {
                    collect_objects(eb, out);
                }
            }
            Stmt::Slot { body, .. } => collect_objects(body, out),
            _ => {}
        }
    }
}

/// 从 Document 收集所有 component render body 的对象节点。
fn doc_objects(doc: &objectui_dsl::ast::Document) -> Vec<ObjectNode> {
    let mut out = Vec::new();
    for c in &doc.components {
        for m in &c.members {
            if let Member::Render { body, .. } = m {
                collect_objects(body, &mut out);
            }
        }
    }
    out
}

/// 例：遍历全部 examples/*.oui，对 spec 命中的 kit 控件过 lower_control 不 panic。
#[test]
fn spec_coverage_on_examples() {
    let paths: &[&str] = &[
        "docs/examples/todo_view.oui",
        "crates/objectui-win32/examples/all_kit_view.oui",
        "crates/objectui-win32/examples/counter_view.oui",
        "crates/objectui-win32/examples/dialog_view.oui",
        "crates/objectui-win32/examples/for_if_view.oui",
        "crates/objectui-win32/examples/interp_form_view.oui",
        "crates/objectui-win32/examples/interp_for_if_view.oui",
        "crates/objectui-win32/examples/interp_items_view.oui",
        "crates/objectui-win32/examples/interp_view.oui",
        "crates/objectui-win32/examples/interp_theme_view.oui",
        "crates/objectui-win32/examples/kit_view.oui",
        "crates/objectui-win32/examples/m7_view.oui",
        "crates/objectui-win32/examples/overlay_view.oui",
        "crates/objectui-win32/examples/split_view.oui",
        "crates/objectui-win32/examples/class_demo.oui",
        "crates/objectui-win32/examples/animate_view.oui",
    ];
    let mut checked = 0usize;
    for p in paths {
        let src = match std::fs::read_to_string(&ws(p)) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let (doc, errs) = Parser::parse_strict(&src);
        assert!(errs.is_empty(), "{p}: parse errors: {errs:?}");
        for obj in doc_objects(&doc) {
            let Some(spec) = find_spec(&obj.ty) else { continue };
            // spec 命中 → 过 extract_bindings + lower_control 不 panic。
            let bindings = extract_bindings(&obj, spec);
            let ir = lower_control(&obj, spec);
            // 结构性保证：提取出的 prop/event 名必在 spec 中（别名已归一）。
            for ep in &bindings.props {
                assert!(
                    spec.props.iter().any(|sp| sp.name == ep.name),
                    "{p}: prop `{}` not in spec `{}`", ep.name, spec.name
                );
            }
            for ev in &bindings.events {
                assert!(
                    spec.events.iter().any(|se| se.name == ev.name),
                    "{p}: event `{}` not in spec `{}`", ev.name, spec.name
                );
            }
            let _ = ir;
            checked += 1;
        }
    }
    // 至少覆盖到几个 spec 控件实例（避免测试空跑）。
    assert!(checked >= 5, "expected >=5 spec'd control instances, got {checked}");
}

/// lower_control 基本行为：合成 DSL 片段，断言 IR 字段。
#[test]
fn lower_control_basic() {
    // Button { label = "Hi"; on-click = => controller.go() }
    let src = r#"
        component C {
            prop c: Counter
            render {
                Button {
                    label = "Hi"
                    on-click = => controller.go()
                }
            }
        }
    "#;
    let (doc, errs) = Parser::parse_strict(src);
    assert!(errs.is_empty(), "{errs:?}");
    let objs = doc_objects(&doc);
    assert_eq!(objs.len(), 1);
    let spec = find_spec("Button").unwrap();
    let ir = lower_control(&objs[0], spec);
    assert_eq!(ir.spec_name, "Button");
    assert_eq!(ir.props.len(), 1);
    assert_eq!(ir.props[0].0, "label");
    assert_eq!(ir.events, vec!["on-click"]);
    assert!(!ir.has_class);
}

/// find_map 禁令：pilot 薄函数体内 0 命中 `find_map`。
/// 0.6b 全扫后此列表扩展到全部 gen_*/compile_*。
#[test]
fn find_map_ban_pilot() {
    let pilot_fns_codegen = [
        "gen_kit_button", "gen_checkbox", "gen_slider", "gen_switch", "gen_dialog",
        "gen_progress", "gen_badge", "gen_divider", "gen_alert",
        "gen_avatar", "gen_icon", "gen_skeleton", "gen_statistic",
        "gen_wrap", "gen_grid", "gen_collapsible", "gen_card", "gen_app_bar",
        "gen_empty_state", "gen_image", "gen_toast", "gen_snackbar",
        "gen_popconfirm", "gen_result", "gen_pagination", "gen_segmented_control",
        "gen_status_bar", "gen_number_field", "gen_search_field", "gen_text_area",
        "gen_upload", "gen_color_picker", "gen_date_picker", "gen_time_picker",
        "gen_otp_input", "gen_virtual_list", "gen_text_field", "gen_scroll_view",
        "gen_spinner", "gen_tooltip", "gen_menu", "gen_menu_item",
        "gen_drawer", "gen_tab_bar", "gen_form", "gen_combo_box",
        "gen_tree_view", "gen_split", "gen_radio_group", "gen_chip",
        "gen_breadcrumb", "gen_accordion", "gen_timeline", "gen_table",
        "gen_sidebar", "gen_bottom_nav", "gen_menubar", "gen_button_group",
        "gen_dropdown_button", "gen_speed_dial", "gen_auto_complete", "gen_spacer",
    ];
    let pilot_fns_interp = [
        "compile_button", "compile_checkbox", "compile_slider", "compile_switch",
        "compile_dialog", "compile_progress", "compile_badge", "compile_divider",
        "compile_alert", "compile_avatar", "compile_app_bar",
        "compile_empty_state", "compile_pagination", "compile_image",
        "compile_icon", "compile_skeleton", "compile_statistic",
        "compile_wrap", "compile_grid", "compile_collapsible",
        "compile_toast", "compile_snackbar", "compile_popconfirm", "compile_result",
        "compile_button_group", "compile_dropdown_button", "compile_speed_dial",
        "compile_number_field", "compile_search_field", "compile_text_area",
        "compile_upload", "compile_color_picker", "compile_date_picker",
        "compile_time_picker", "compile_otp_input", "compile_status_bar",
        "compile_virtual_list", "compile_segmented_control",
        "compile_text_field", "compile_scroll_view", "compile_spinner",
        "compile_tooltip", "compile_menu", "compile_menu_item",
        "compile_drawer", "compile_tab_bar", "compile_form",
        "compile_combo_box", "compile_tree_view", "compile_split",
        "compile_radio_group", "compile_chip", "compile_card",
        "compile_breadcrumb", "compile_accordion", "compile_timeline",
        "compile_auto_complete", "compile_table", "compile_sidebar",
        "compile_bottom_nav", "compile_menubar", "compile_spacer",
    ];
    let cg = std::fs::read_to_string(&ws("crates/objectui-codegen/src/dsl.rs")).unwrap();
    let ip = std::fs::read_to_string(&ws("crates/objectui-interp/src/eval.rs")).unwrap();
    for name in pilot_fns_codegen {
        let body = function_body(&cg, name)
            .unwrap_or_else(|| panic!("codegen: function `{name}` not found"));
        assert!(
            !body.contains("find_map"),
            "find_map ban: `find_map` found in codegen `{name}` body"
        );
    }
    for name in pilot_fns_interp {
        let body = function_body(&ip, name)
            .unwrap_or_else(|| panic!("interp: function `{name}` not found"));
        assert!(
            !body.contains("find_map"),
            "find_map ban: `find_map` found in interp `{name}` body"
        );
    }
}

/// 取 `fn name(` 函数体文本到**同级缩进**的下一个 `fn ` 之间。
/// codegen 的 `gen_*` 是 col-0 自由函数（边界 `\nfn `）；interp 的
/// `compile_*` 是 col-4 方法（边界 `\n    fn `）。按目标函数自身缩进判定。
fn function_body(src: &str, name: &str) -> Option<String> {
    let needle = format!("fn {name}(");
    let idx = src.find(&needle)?;
    // 目标函数 `fn` 前的行首缩进（空白）。
    let line_start = src[..idx].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let indent: String = src[line_start..idx]
        .chars()
        .take_while(|c| c.is_whitespace())
        .collect();
    let start = idx + needle.len();
    let rest = &src[start..];
    // 下一个同级 `fn `：`\n<indent>fn `。
    let boundary = format!("\n{indent}fn ");
    let end = rest.find(&boundary).unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

/// `classify_div_binding` 一致性：遍历全部 examples 的 div 族 ObjectNode，
/// 断言每个 `Stmt::Binding` 经共享分类后结果与预期一致。kit 控件走
/// `extract_bindings`（不走 `classify_div_binding`），验证 drift 不可发生。
#[test]
fn classify_div_binding_consistency() {
    let paths: &[&str] = &[
        "docs/examples/todo_view.oui",
        "crates/objectui-win32/examples/all_kit_view.oui",
        "crates/objectui-win32/examples/counter_view.oui",
        "crates/objectui-win32/examples/dialog_view.oui",
        "crates/objectui-win32/examples/for_if_view.oui",
        "crates/objectui-win32/examples/interp_form_view.oui",
        "crates/objectui-win32/examples/interp_for_if_view.oui",
        "crates/objectui-win32/examples/interp_items_view.oui",
        "crates/objectui-win32/examples/interp_view.oui",
        "crates/objectui-win32/examples/interp_theme_view.oui",
        "crates/objectui-win32/examples/kit_view.oui",
        "crates/objectui-win32/examples/m7_view.oui",
        "crates/objectui-win32/examples/overlay_view.oui",
        "crates/objectui-win32/examples/split_view.oui",
        "crates/objectui-win32/examples/class_demo.oui",
        "crates/objectui-win32/examples/animate_view.oui",
    ];
    let mut div_checked = 0usize;
    let mut kit_checked = 0usize;
    for p in paths {
        let src = match std::fs::read_to_string(&ws(p)) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let (doc, errs) = Parser::parse_strict(&src);
        assert!(errs.is_empty(), "{p}: parse errors: {errs:?}");
        for obj in doc_objects(&doc) {
            if find_spec(&obj.ty).is_some() {
                // kit 控件：走 extract_bindings（不走 classify_div_binding）。
                // 断言 props/events 在 spec 中（spec_coverage 已覆盖）。
                let _bindings = extract_bindings(&obj, find_spec(&obj.ty).unwrap());
                kit_checked += 1;
                continue;
            }
            // div 族：classify_div_binding 是单一分类点。
            for stmt in &obj.members {
                if let Stmt::Binding { path, op, expr, .. } = stmt {
                    let cls = classify_div_binding(stmt);
                    match (*op, path.len()) {
                        (BindingOp::OneWay, 1) => match path[0].as_str() {
                            "class" => assert!(
                                matches!(cls, BindingClass::ClassApply(_)),
                                "{p}: `class` in `{}` should be ClassApply", obj.ty
                            ),
                            "animate" => assert!(
                                matches!(cls, BindingClass::Animate(_)),
                                "{p}: `animate` in `{}` should be Animate", obj.ty
                            ),
                            "aria-label" => assert!(
                                matches!(cls, BindingClass::Aria { kind: AriaKind::Label, .. }),
                                "{p}: `aria-label` in `{}` should be Aria::Label", obj.ty
                            ),
                            "aria-role" => assert!(
                                matches!(cls, BindingClass::Aria { kind: AriaKind::Role, .. }),
                                "{p}: `aria-role` in `{}` should be Aria::Role", obj.ty
                            ),
                            _ => {
                                // 其余单段 path：要么 StylePath，要么 Unknown
                                if classify_style_path(path).is_ok() {
                                    assert!(
                                        matches!(cls, BindingClass::StylePath { .. }),
                                        "{p}: `{:?}` in `{}` should be StylePath", path, obj.ty
                                    );
                                }
                            }
                        },
                        (BindingOp::OneWay, _) => {
                            // dotted path（如 font.size）：要么 StylePath，要么 Unknown
                            if classify_style_path(path).is_ok() {
                                assert!(
                                    matches!(cls, BindingClass::StylePath { .. }),
                                    "{p}: `{:?}` in `{}` should be StylePath", path, obj.ty
                                );
                            }
                        },
                        (BindingOp::TwoWay, _) => {
                            assert!(
                                matches!(cls, BindingClass::TwoWay(_)),
                                "{p}: `<=>` binding in `{}` should be TwoWay", obj.ty
                            );
                        }
                    }
                    let _ = expr;
                }
            }
            div_checked += 1;
        }
    }
    assert!(div_checked >= 1, "expected >=1 div-family objects, got {div_checked}");
    assert!(kit_checked >= 1, "expected >=1 kit-control objects, got {kit_checked}");
}

/// `classify_style_path` 覆盖：所有已知 style key + `font.size` 正确分类，
/// 未知名返回 Err。
#[test]
fn classify_style_path_coverage() {
    // 单段 path
    assert_eq!(classify_style_path(&["gap".into()]).unwrap(), StyleKind::Gap);
    assert_eq!(classify_style_path(&["padding".into()]).unwrap(), StyleKind::Padding);
    assert_eq!(classify_style_path(&["pad".into()]).unwrap(), StyleKind::Padding);
    assert_eq!(classify_style_path(&["px".into()]).unwrap(), StyleKind::Px);
    assert_eq!(classify_style_path(&["py".into()]).unwrap(), StyleKind::Py);
    assert_eq!(classify_style_path(&["p".into()]).unwrap(), StyleKind::P);
    assert_eq!(classify_style_path(&["width".into()]).unwrap(), StyleKind::W);
    assert_eq!(classify_style_path(&["w".into()]).unwrap(), StyleKind::W);
    assert_eq!(classify_style_path(&["height".into()]).unwrap(), StyleKind::H);
    assert_eq!(classify_style_path(&["h".into()]).unwrap(), StyleKind::H);
    assert_eq!(classify_style_path(&["bg".into()]).unwrap(), StyleKind::Bg);
    assert_eq!(classify_style_path(&["background".into()]).unwrap(), StyleKind::Bg);
    assert_eq!(classify_style_path(&["text-color".into()]).unwrap(), StyleKind::TextColor);
    assert_eq!(classify_style_path(&["text_color".into()]).unwrap(), StyleKind::TextColor);
    assert_eq!(classify_style_path(&["fg".into()]).unwrap(), StyleKind::TextColor);
    assert_eq!(classify_style_path(&["border-color".into()]).unwrap(), StyleKind::BorderColor);
    assert_eq!(classify_style_path(&["border_color".into()]).unwrap(), StyleKind::BorderColor);
    assert_eq!(classify_style_path(&["justify".into()]).unwrap(), StyleKind::Justify);
    assert_eq!(classify_style_path(&["items".into()]).unwrap(), StyleKind::Items);
    assert_eq!(classify_style_path(&["rounded".into()]).unwrap(), StyleKind::Rounded);
    // dotted path
    assert_eq!(
        classify_style_path(&["font".into(), "size".into()]).unwrap(),
        StyleKind::FontSize
    );
    // 未知 style key
    assert!(classify_style_path(&["unknown-key".into()]).is_err());
    // 非 font.size 的 dotted path
    assert!(classify_style_path(&["font".into(), "weight".into()]).is_err());
}

#[test]
fn theme_control_block_parses() {
    // v2 控件模板块：button/switch 块 + 伪类状态子块，与 dotted path token 共存。
    let src = r#"
        theme Light {
            color.fg = #181818
            button {
                background-color = #3366cc
                color = #ffffff
                hover  { background-color = #4477dd }
                active { background-color = #2255aa }
            }
            switch {
                background-color = #cccccc
                checked { background-color = #3366cc }
            }
        }
    "#;
    let (doc, errs) = Parser::parse_strict(src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");
    assert_eq!(doc.themes.len(), 1);
    let t = &doc.themes[0];
    assert_eq!(t.name, "Light");
    // token 条目保留。
    assert_eq!(t.entries.len(), 1);
    assert_eq!(t.entries[0].0, vec!["color".to_string(), "fg".to_string()]);
    // 控件模板块。
    assert_eq!(t.control_blocks.len(), 2);
    let btn = &t.control_blocks[0];
    assert_eq!(btn.control, "button");
    assert_eq!(btn.base.len(), 2); // background-color + color
    assert_eq!(
        btn.states.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(),
        vec!["hover", "active"]
    );
    let sw = &t.control_blocks[1];
    assert_eq!(sw.control, "switch");
    assert_eq!(sw.states[0].0, "checked");
}

#[test]
fn window_block_parses() {
    // v2 §5.2：window 顶层声明，title/width/height 全部可选、顺序任意。
    let src = r#"
        // 注释用 //（v2）
        window {
            height = 640
            title = "Gallery"
            width = 900
        }
        component App { prop controller: C; render { Text { text = "x" } } }
    "#;
    let (doc, errs) = Parser::parse_strict(src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");
    let w = doc.window.as_ref().expect("window decl present");
    assert_eq!(w.title.as_deref(), Some("Gallery"));
    assert_eq!(w.width, Some(900.0));
    assert_eq!(w.height, Some(640.0));
}

#[test]
fn window_block_optional_and_duplicate_rejected() {
    // 无 window 块 → None；两个 window 块 → 报错。
    let (doc, errs) = Parser::parse_strict("component A { render { } }");
    assert!(errs.is_empty());
    assert!(doc.window.is_none(), "no window block -> None");

    let (_, errs) = Parser::parse_strict(
        "window { width = 100 } window { width = 200 }",
    );
    assert!(!errs.is_empty(), "duplicate window block must error");
}

#[test]
fn border_multitoken_parses() {
    // v2 §4.6：border = 1px solid #ccc（CSS 顺序，任选子集、可乱序）。
    let src = r#"
        component A {
            render {
                Column {
                    border = 1px solid #cccccc
                    border = dashed
                    border = 2px #ff0000
                    border = 1px solid
                }
            }
        }
    "#;
    let (doc, errs) = Parser::parse_strict(src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");
    // 至少证明 border 属性不报错且被解析为 List。
    let c = &doc.components[0];
    let _ = c; // 结构验证靠 eval 层；这里确保 parse 通过即可
}

#[test]
fn multi_value_shorthand_parses() {
    // v2 §4.6：border-radius / margin / box-shadow 数组简写语法可解析。
    let src = r#"
        component A {
            render {
                Column {
                    border-radius = [4, 8, 4, 8]
                    margin = [1, 2, 3, 4]
                    box-shadow = [0, 4, 12, #00000080]
                }
            }
        }
    "#;
    let (doc, errs) = Parser::parse_strict(src);
    assert!(errs.is_empty(), "parse errors: {errs:?}");
}
