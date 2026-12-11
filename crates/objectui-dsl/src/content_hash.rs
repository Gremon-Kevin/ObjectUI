//! AST 结构 hash（DSL §内容指纹）。
//!
//! 手写 `Expr` / `Stmt` / `ObjectNode` / `Member` / `Type` 等结构 hash，
//! **跳过所有 `Span` 字段**（byte offset 在热重载时漂移 → hash 不稳定）。
//! `DefaultHasher` + discriminant byte + 递归字段 hash。
//!
//! 用途：`VirtualNode.content_hash` 由 `hash_object(ast)` + binding 值 hash +
//! 子节点 content_hash 组合 → 跨帧对比决定 `Memo` reuse。Span 不入 hash →
//! 同结构不同 offset 算同 hash（热重载改文本不改结构 → content_hash 稳定）。

use std::hash::{Hash, Hasher};

use crate::ast::{
    BinOp, BindingOp, CallbackBody, Expr, ExprPart, Import, Member, ObjectNode, Property,
    SlotKind, Stmt, Type, Unit,
};

/// 把一个 u64 子 hash 写入父 hasher（区分性靠顺序 + 前缀 tag 字节）。
fn write_child<H: Hasher>(h: &mut H, tag: u8, child: u64) {
    h.write_u8(tag);
    h.write_u64(child);
}

// ──────────────────────────────────────────────────────────────────────
// Expr
// ──────────────────────────────────────────────────────────────────────

/// 计算 `Expr` 的结构 hash（跳 Span）。
pub fn hash_expr(expr: &Expr) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write_u8(0); // Expr discriminant base
    match expr {
        Expr::Number(s, unit, _span) => {
            h.write_u8(1);
            h.write(s.as_bytes());
            unit.hash(&mut h);
        }
        Expr::String(s, _span) => {
            h.write_u8(2);
            h.write(s.as_bytes());
        }
        Expr::Bool(b, _span) => {
            h.write_u8(3);
            h.write_u8(*b as u8);
        }
        Expr::Ident(s, _span) => {
            h.write_u8(4);
            h.write(s.as_bytes());
        }
        Expr::Template(parts, _span) => {
            h.write_u8(5);
            h.write_usize(parts.len());
            for p in parts {
                hash_expr_part(&mut h, p);
            }
        }
        Expr::Binary { op, lhs, rhs, .. } => {
            h.write_u8(6);
            op.hash(&mut h);
            write_child(&mut h, 0xA, hash_expr(lhs));
            write_child(&mut h, 0xB, hash_expr(rhs));
        }
        Expr::Unary { op, expr, .. } => {
            h.write_u8(7);
            h.write_u8(*op as u8);
            write_child(&mut h, 0xC, hash_expr(expr));
        }
        Expr::Call { callee, args, .. } => {
            h.write_u8(8);
            write_child(&mut h, 0xD, hash_expr(callee));
            h.write_usize(args.len());
            for a in args {
                write_child(&mut h, 0xE, hash_expr(a));
            }
        }
        Expr::Member { base, field, .. } => {
            h.write_u8(9);
            write_child(&mut h, 0xF, hash_expr(base));
            h.write(field.as_bytes());
        }
        Expr::List(items, _span) => {
            h.write_u8(10);
            h.write_usize(items.len());
            for it in items {
                write_child(&mut h, 0x10, hash_expr(it));
            }
        }
        Expr::NamedTable(entries, _span) => {
            h.write_u8(11);
            h.write_usize(entries.len());
            for (k, v) in entries {
                h.write(k.as_bytes());
                write_child(&mut h, 0x11, hash_expr(v));
            }
        }
        Expr::Ternary { cond, then, els, .. } => {
            h.write_u8(12);
            write_child(&mut h, 0x12, hash_expr(cond));
            write_child(&mut h, 0x13, hash_expr(then));
            write_child(&mut h, 0x14, hash_expr(els));
        }
        Expr::Color(s, _span) => {
            h.write_u8(13);
            h.write(s.as_bytes());
        }
        Expr::TrString(s, _span) => {
            h.write_u8(14);
            h.write(s.as_bytes());
        }
        Expr::Resource(s, _span) => {
            h.write_u8(15);
            h.write(s.as_bytes());
        }
    }
    h.finish()
}

fn hash_expr_part<H: Hasher>(h: &mut H, part: &ExprPart) {
    match part {
        ExprPart::Lit(s) => {
            h.write_u8(1);
            h.write(s.as_bytes());
        }
        ExprPart::Expr(e) => {
            h.write_u8(2);
            write_child(h, 0x15, hash_expr(e));
        }
    }
}

// ──────────────────────────────────────────────────────────────────────
// Stmt
// ──────────────────────────────────────────────────────────────────────

/// 计算 `Stmt` 的结构 hash（跳 Span）。
pub fn hash_stmt(stmt: &Stmt) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write_u8(1); // Stmt discriminant base
    match stmt {
        Stmt::Binding { path, op, expr, .. } => {
            h.write_u8(1);
            hash_path(&mut h, path);
            op.hash(&mut h);
            write_child(&mut h, 0x20, hash_expr(expr));
        }
        Stmt::Callback { event, body, .. } => {
            h.write_u8(2);
            hash_path(&mut h, event);
            write_child(&mut h, 0x21, hash_callback_body(body));
        }
        Stmt::Object { object, .. } => {
            h.write_u8(3);
            write_child(&mut h, 0x22, hash_object(object));
        }
        Stmt::For { var, iter, body, key, animate, .. } => {
            h.write_u8(4);
            h.write(var.as_bytes());
            write_child(&mut h, 0x23, hash_expr(iter));
            h.write_usize(body.len());
            for s in body {
                write_child(&mut h, 0x24, hash_stmt(s));
            }
            h.write_u8(if key.is_some() { 1 } else { 0 });
            if let Some(k) = key {
                write_child(&mut h, 0x25, hash_expr(k));
            }
            // animate 子句进 hash：热重载时增删 `animate` / 改时长要能触发重建。
            h.write_u8(match animate {
                None => 0,
                Some(a) if a.duration_ms.is_none() => 1,
                Some(_) => 2,
            });
            if let Some(d) = animate.as_ref().and_then(|a| a.duration_ms.as_ref()) {
                write_child(&mut h, 0x2f, hash_expr(d));
            }
        }
        Stmt::If { branches, else_body, .. } => {
            h.write_u8(5);
            h.write_usize(branches.len());
            for (cond, body) in branches {
                write_child(&mut h, 0x26, hash_expr(cond));
                h.write_usize(body.len());
                for s in body {
                    write_child(&mut h, 0x27, hash_stmt(s));
                }
            }
            h.write_u8(if else_body.is_some() { 1 } else { 0 });
            if let Some(b) = else_body {
                h.write_usize(b.len());
                for s in b {
                    write_child(&mut h, 0x28, hash_stmt(s));
                }
            }
        }
        Stmt::Let { name, expr, .. } => {
            h.write_u8(6);
            h.write(name.as_bytes());
            write_child(&mut h, 0x29, hash_expr(expr));
        }
        Stmt::Slot { name, body, kind, .. } => {
            h.write_u8(7);
            h.write_u8(if name.is_some() { 1 } else { 0 });
            if let Some(n) = name {
                h.write(n.as_bytes());
            }
            kind.hash(&mut h);
            h.write_usize(body.len());
            for s in body {
                write_child(&mut h, 0x2A, hash_stmt(s));
            }
        }
        Stmt::Expr { expr, .. } => {
            h.write_u8(8);
            write_child(&mut h, 0x2B, hash_expr(expr));
        }
        &Stmt::Transition { duration, ref easing, ref properties, repeat, .. } => {
            h.write_u8(9);
            h.write_u32(duration.to_bits());
            h.write(easing.as_bytes());
            for p in properties {
                h.write(p.as_bytes());
            }
            h.write_u8(if repeat { 1 } else { 0 });
        }
        &Stmt::Switch { ref scrutinee, ref cases, ref else_body, .. } => {
            h.write_u8(10);
            write_child(&mut h, 0x30, hash_expr(scrutinee));
            for (val, body) in cases {
                write_child(&mut h, 0x31, hash_expr(val));
                for s in body {
                    write_child(&mut h, 0x32, hash_stmt(s));
                }
            }
            if let Some(eb) = else_body {
                for s in eb {
                    write_child(&mut h, 0x33, hash_stmt(s));
                }
            }
        }
    }
    h.finish()
}

fn hash_callback_body(body: &CallbackBody) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match body {
        CallbackBody::Expr(e) => {
            h.write_u8(1);
            write_child(&mut h, 0x30, hash_expr(e));
        }
        CallbackBody::Block(stmts) => {
            h.write_u8(2);
            h.write_usize(stmts.len());
            for s in stmts {
                write_child(&mut h, 0x31, hash_stmt(s));
            }
        }
    }
    h.finish()
}

/// dotted key path hash（绑定路径 / 事件路径）。
fn hash_path<H: Hasher>(h: &mut H, path: &[String]) {
    h.write_usize(path.len());
    for seg in path {
        h.write(seg.as_bytes());
    }
}

// ──────────────────────────────────────────────────────────────────────
// ObjectNode
// ──────────────────────────────────────────────────────────────────────

/// 计算 `ObjectNode` 的结构 hash（跳 Span）。
/// ty + modifier + 所有 members（递归）。
pub fn hash_object(obj: &ObjectNode) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write_u8(2); // Object discriminant base
    h.write(obj.ty.as_bytes());
    h.write_u8(if obj.modifier.is_some() { 1 } else { 0 });
    if let Some(m) = &obj.modifier {
        h.write(m.as_bytes());
    }
    h.write_usize(obj.members.len());
    for s in &obj.members {
        write_child(&mut h, 0x40, hash_stmt(s));
    }
    h.finish()
}

// ──────────────────────────────────────────────────────────────────────
// 辅助 hash（Type / Property / Member / Import）
// ──────────────────────────────────────────────────────────────────────

/// `Type` 结构 hash（跳 Span——Type 无 Span 字段，但保留入口供对称）。
pub fn hash_type(ty: &Type) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    hash_type_inner(&mut h, ty);
    h.finish()
}

fn hash_type_inner<H: Hasher>(h: &mut H, ty: &Type) {
    match ty {
        Type::Named(name, args) => {
            h.write_u8(1);
            h.write(name.as_bytes());
            h.write_usize(args.len());
            for a in args {
                hash_type_inner(h, a);
            }
        }
        Type::Invokable { params, ret } => {
            h.write_u8(2);
            h.write_usize(params.len());
            for (name, ty) in params {
                h.write(name.as_bytes());
                hash_type_inner(h, ty);
            }
            hash_type_inner(h, ret);
        }
    }
}

/// `Property` 结构 hash。
pub fn hash_property(prop: &Property) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    hash_type_inner(&mut h, &prop.ty);
    h.write(prop.name.as_bytes());
    h.write_u8(if prop.init.is_some() { 1 } else { 0 });
    if let Some(e) = &prop.init {
        write_child(&mut h, 0x50, hash_expr(e));
    }
    h.finish()
}

/// `Member` 结构 hash。
pub fn hash_member(m: &Member) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match m {
        Member::Property { prop, .. } => {
            h.write_u8(1);
            write_child(&mut h, 0x51, hash_property(prop));
        }
        Member::Render { body, .. } => {
            h.write_u8(2);
            h.write_usize(body.len());
            for s in body {
                write_child(&mut h, 0x52, hash_stmt(s));
            }
        }
        Member::Signal { name, params, .. } => {
            h.write_u8(3);
            h.write(name.as_bytes());
            h.write_usize(params.len());
            for (p, t) in params {
                h.write(p.as_bytes());
                h.write(t.as_bytes());
            }
        }
        Member::Handler { signal, body, .. } => {
            h.write_u8(4);
            h.write(signal.as_bytes());
            h.write_usize(body.len());
            for s in body {
                write_child(&mut h, 0x53, hash_stmt(s));
            }
        }
        Member::Object { object, .. } => {
            h.write_u8(5);
            write_child(&mut h, 0x54, hash_object(object));
        }
    }
    h.finish()
}

/// `Import` 结构 hash。
pub fn hash_import(im: &Import) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write_usize(im.path.len());
    for p in &im.path {
        h.write(p.as_bytes());
    }
    h.write_u8(if im.items.is_some() { 1 } else { 0 });
    if let Some(items) = &im.items {
        h.write_usize(items.len());
        for it in items {
            h.write(it.name.as_bytes());
            h.write_u8(if it.alias.is_some() { 1 } else { 0 });
            if let Some(a) = &it.alias {
                h.write(a.as_bytes());
            }
        }
    }
    h.write_u8(if im.namespace_alias.is_some() { 1 } else { 0 });
    if let Some(a) = &im.namespace_alias {
        h.write(a.as_bytes());
    }
    h.finish()
}

// 便捷 re-export 给单元测试用。

