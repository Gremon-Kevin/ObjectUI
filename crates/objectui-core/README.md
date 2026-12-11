# objectui-core

ObjectUI melted kernel — the GPUI source tree (originally
`zed/crates/gpui/`) physically relocated into `crates/objectui-core/`
during Phase B (DESIGN §3.3 全融化).

The crate is published under the name `objectui-core` with lib name
`objectui_core`, but the workspace exposes a `gpui` alias
(`gpui = { path = "crates/objectui-core", package = "objectui-core" }`)
so the gpui_* closure crates (`gpui_apple`, `gpui_linux`, `gpui_macos`,
`gpui_platform`, `gpui_windows`, `gpui_web`, `gpui_wgpu`, `gpui_macros`,
`gpui_tokio`) keep writing `gpui.workspace = true` / `use gpui::...`
unchanged. objectui-* backend crates depend on `objectui-core` directly
and alias it locally via `use objectui_core as gpui;`.

See `HISTORY.md` for the melt record and `D:/ObjectUI/DESIGN.md` §3.3
for the architectural rationale.
