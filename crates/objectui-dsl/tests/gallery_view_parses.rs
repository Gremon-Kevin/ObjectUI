//! gallery demo 的 `.oui` 走**运行时解释**（Interp + 热重载），语法错误不会被
//! `cargo build` 发现——只在启动窗口那一刻才炸。这里把它在编译期 include 进来
//! 做严格解析，任何写坏的属性（不支持的简写、拼错的事件名）都在测试阶段拦住。

#[test]
fn gallery_view_parses_without_errors() {
    let src = include_str!("../../objectui-win32/examples/gallery_view.oui");
    let (doc, errors) = objectui_dsl::Parser::parse_strict(src);
    assert!(
        errors.is_empty(),
        "gallery_view.oui 解析出错（共 {} 处）：{errors:#?}",
        errors.len()
    );
    // 解析成功但拿不到 window 说明 include 路径或解析入口不对，同样要拦住。
    assert!(
        doc.window.is_some(),
        "gallery_view.oui 未解析出 window 块，检查 include 路径"
    );
}
