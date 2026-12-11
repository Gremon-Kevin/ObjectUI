//! 分布段注册：启动时遍历 `inventory::iter::<BridgeMetaBuilder>` 构造元数据。
//! §9 bridge 契约校验：`validate_bridge_contract` 在注册后检查元数据一致性。

use std::collections::HashSet;

use crate::meta::{BridgeMeta, BridgeMetaBuilder};

/// 启动期遍历所有 `#[bridge]` 提交的 `BridgeMetaBuilder`，调其构造函数
/// 得到运行时 `BridgeMeta` 列表。M3.0 仅做收集（counter demo 直接用
/// `Entity<T>`，不查 registry）；§3.16 跨窗口通信 / interp 路径会按
/// `type_id` 查 bridge 句柄。
pub fn register_bridges() -> Vec<BridgeMeta> {
    let mut out = Vec::new();
    for builder in inventory::iter::<BridgeMetaBuilder> {
        out.push((builder.0)());
    }
    log::debug!("register_bridges: collected {} bridge(s)", out.len());
    // §9 bridge 契约校验（启动期 warn，不阻塞启动）。
    if let Err(warnings) = validate_bridge_contract(&out) {
        for w in &warnings {
            log::warn!("[bridge contract] {w}");
        }
    }
    out
}

/// 迭代器形式（避免先物化 Vec；调用方按需 `type_id` 匹配）。
pub fn bridge_meta_iter() -> impl Iterator<Item = BridgeMeta> {
    register_bridges().into_iter()
}

/// §9 bridge 契约校验：检查注册的 `BridgeMeta` 列表一致性。
/// 返回 `Ok(())` 表示全部通过；`Err(Vec<String>)` 含警告列表（不阻塞）。
///
/// 检查项：
/// - 类型名不重复（不同 `#[bridge]` struct 不能同名）
/// - 成员名在同一类型内不重复
pub fn validate_bridge_contract(metas: &[BridgeMeta]) -> Result<(), Vec<String>> {
    let mut warnings = Vec::new();
    let mut seen_names: HashSet<&str> = HashSet::new();

    for meta in metas {
        // 类型名唯一
        if !seen_names.insert(meta.type_name) {
            warnings.push(format!(
                "duplicate bridge type name `{}` (multiple #[bridge] structs with same name)",
                meta.type_name
            ));
        }

        // 成员名唯一
        let mut seen_members: HashSet<&str> = HashSet::new();
        for m in meta.members {
            if !seen_members.insert(m.name) {
                warnings.push(format!(
                    "duplicate member `{}` in bridge type `{}`",
                    m.name, meta.type_name
                ));
            }
        }
    }

    if warnings.is_empty() {
        Ok(())
    } else {
        Err(warnings)
    }
}
