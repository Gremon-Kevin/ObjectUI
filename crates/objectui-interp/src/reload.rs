//! `Reloader` —— `notify` 文件监听 → 后台线程 parse → 主线程拉取 swap。
//!
//! 后台 watcher 回调不能持有 `&mut Interp`（Interp 在主线程 Render 借用），
//! 故用 `Arc<Mutex<Option<Document>>>` 作 rendezvous：watcher 在回调里
//! 重新 parse 并塞入 pending，主线程每帧 render 调 [`Reloader::take_pending`]
//! 拉取。parse 错误丢弃（保持上次 AST，避免坏编辑导致 UI 崩）。
//!
//! M5 v0：整 AST 替换（非 span-level diff）。状态保留靠 bridge entity
//! 跨 swap 不动 + gpui element state cache 自动复用。

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use objectui_dsl::Parser as DslParser;

// `notify` 只在 `hot-reload` feature 下有：FormaOS（target_os = forma）没有
// 可用的 inotify/kqueue 后端，应用侧一律关掉该 feature，`Reloader` 退化成
// "永远没有新文档"的空壳——结构一致，调用点不用 cfg 分叉。
#[cfg(feature = "hot-reload")]
use notify::Watcher;

/// 文件 watcher + pending AST swap 容器。
pub struct Reloader {
    // `Mutex` 包裹使 `add_theme_watches` 可在 `&self` 上追加 watch
    // （`notify::Watcher::watch` 需 `&mut`，但本结构对外暴露 `&self`）。
    #[cfg(feature = "hot-reload")]
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    doc_path: PathBuf,
    pending: Arc<Mutex<Option<objectui_dsl::ast::Document>>>,
    /// cdylib 热重载：监视 controller .rs 改动 → 设 flag，主线程拉取后
    /// 跑 `rebuild_cdylib` + `DylibController::load` + `Interp::swap_root`。
    /// v0 无状态迁移（controller entity 跨 swap 重置）。
    pending_rebuild: Arc<Mutex<bool>>,
}

impl Reloader {
    /// 构造：开始监听 `doc_path`（NonRecursive）。文件 modify/create 事件
    /// 触发后台 re-parse，结果塞入 pending。
    pub fn new(doc_path: PathBuf) -> Self {
        let pending = Arc::new(Mutex::new(None));
        let pending_rebuild = Arc::new(Mutex::new(false));
        #[cfg(feature = "hot-reload")]
        let watcher = build_watcher(pending.clone(), pending_rebuild.clone(), doc_path.clone());
        Self {
            #[cfg(feature = "hot-reload")]
            watcher: Mutex::new(watcher),
            doc_path,
            pending,
            pending_rebuild,
        }
    }

    /// 主线程每帧 render 调。若 pending 有新 AST，返回之。
    pub fn take_pending(&self) -> Option<objectui_dsl::ast::Document> {
        self.pending.lock().unwrap().take()
    }

    /// cdylib 热重载：若有 .rs 改动待重建，返回 true（调用方负责
    /// `rebuild_cdylib` + `DylibController::load` + `Interp::swap_root`）。
    pub fn take_pending_rebuild(&self) -> bool {
        let mut g = self.pending_rebuild.lock().unwrap();
        let v = *g;
        *g = false;
        v
    }

    /// 文件路径（debug / 错误信息用）。
    pub fn doc_path(&self) -> &PathBuf {
        &self.doc_path
    }

    /// 追加监视 `.theme` 文件（M7.3）。demo 在首次 `interp.compile_root`
    /// 后调用（此时 interp 已解析出 theme_imports 的绝对路径）。
    /// `.theme` 文件改动 → 后台回调重新 parse **主 .oui**（callback 总是
    /// 重读 doc_path），其 `compile_root_inner` 再重载 .theme → 缓存失效重建。
    pub fn add_theme_watches(&self, paths: &[PathBuf]) {
        #[cfg(feature = "hot-reload")]
        {
            let mut guard = self.watcher.lock().unwrap();
            if let Some(w) = guard.as_mut() {
                for p in paths {
                    let _ = w.watch(p, notify::RecursiveMode::NonRecursive);
                }
            }
        }
        #[cfg(not(feature = "hot-reload"))]
        let _ = paths;
    }

    /// 追加监视 controller .rs 源文件（cdylib 热重载）。改动 → 置
    /// `pending_rebuild` flag。主线程 `take_pending_rebuild` 拉取后跑
    /// `cargo build` + swap。
    pub fn add_dylib_watches(&self, src_paths: &[PathBuf]) {
        #[cfg(feature = "hot-reload")]
        {
            let mut guard = self.watcher.lock().unwrap();
            if let Some(w) = guard.as_mut() {
                for p in src_paths {
                    let _ = w.watch(p, notify::RecursiveMode::NonRecursive);
                }
            }
        }
        #[cfg(not(feature = "hot-reload"))]
        let _ = src_paths;
    }
}

#[cfg(feature = "hot-reload")]
fn build_watcher(
    pending: Arc<Mutex<Option<objectui_dsl::ast::Document>>>,
    pending_rebuild: Arc<Mutex<bool>>,
    doc_path: PathBuf,
) -> Option<notify::RecommendedWatcher> {
    let path_for_cb = doc_path.clone();
    let mut watcher = notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
        if let Ok(ev) = res {
            if !ev.kind.is_modify() && !ev.kind.is_create() {
                return;
            }
            // .rs 改动 → cdylib 重建 flag（路径以 .rs 结尾）。
            let is_rs = ev.paths.iter().any(|p| p.extension().and_then(|e| e.to_str()) == Some("rs"));
            if is_rs {
                *pending_rebuild.lock().unwrap() = true;
                return;
            }
            // 重新读 + parse .oui。parse 失败则保持旧 AST。
            let src = match fs::read_to_string(&path_for_cb) {
                Ok(s) => s,
                Err(_) => return,
            };
            let (doc, errs) = DslParser::parse_strict(&src);
            if errs.is_empty() {
                *pending.lock().unwrap() = Some(doc);
            }
        }
    })
    .ok();
    if let Some(w) = &mut watcher {
        let _ = w.watch(&doc_path, notify::RecursiveMode::NonRecursive);
    }
    watcher
}
