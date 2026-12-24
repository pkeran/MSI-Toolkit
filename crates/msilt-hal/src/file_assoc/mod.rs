//! Windows default applications and event-driven anti-hijacking operations.
pub mod acl_lock;
mod hash_classic;
mod hash_latest;
mod hash_latest_tables;
mod md5_mini;
pub mod registry;

use crate::{Diagnostic, DiagnosticKind};
use msilt_core::*;

fn extensions(cfg: &FileAssocGuardConfig) -> Vec<(String, FileAssocCategory, bool)> {
    let mut out: Vec<_> = BUILTIN_FILE_ASSOC_EXTENSIONS
        .iter()
        .map(|(e, c)| (e.to_string(), *c, false))
        .collect();
    for custom in &cfg.custom_extensions {
        if !out.iter().any(|(e, _, _)| e == &custom.ext) {
            out.push((custom.ext.clone(), custom.category, true));
        }
    }
    for p in &cfg.pinned {
        if !out.iter().any(|(e, _, _)| e == &p.ext) {
            out.push((p.ext.clone(), FileAssocCategory::Custom, true));
        }
    }
    out
}
pub fn inspect_state(cfg: &FileAssocGuardConfig) -> FileAssocState {
    let mut entries = Vec::new();
    for (ext, category, custom_ext) in extensions(cfg) {
        let current = registry::query_effective_assoc(&ext);
        let rule = cfg.pinned.iter().find(|p| p.ext == ext);
        let suspect_vendor = registry::detect_hijack_vendor(
            &current.prog_id,
            &current.app_name,
            &current.executable,
        );
        let drifted = rule.is_some_and(|p| !p.prog_id.eq_ignore_ascii_case(&current.prog_id));
        entries.push(FileAssocEntry {
            acl_locked: acl_lock::is_ext_acl_locked(&ext),
            ext,
            category,
            current_prog_id: current.prog_id,
            current_app_name: current.app_name,
            current_exe: current.executable,
            pinned_prog_id: rule.map(|p| p.prog_id.clone()),
            pinned_app_name: rule.map(|p| p.app_name.clone()).unwrap_or_default(),
            locked: rule.is_some(),
            ucpd_protected: current.ucpd_protected,
            hijack_suspect: !suspect_vendor.is_empty(),
            suspect_vendor,
            drifted,
            custom_ext,
        });
    }
    let drifted = entries.iter().filter(|e| e.drifted).count();
    FileAssocState {
        guard_enabled: cfg.guard_enabled,
        acl_lock_enabled: cfg.acl_lock_enabled,
        hash_version: registry::detect_hash_version(),
        ucpd_active: registry::is_ucpd_running(),
        has_snapshot: !cfg.snapshot.is_empty(),
        snapshot_count: cfg.snapshot.len() as u32,
        blocked_total: cfg.blocked_total,
        recent_events: cfg.recent_events.clone(),
        summary: format!(
            "已固定 {} 个类型，{} 个偏离，累计检测 {} 次篡改",
            cfg.pinned.len(),
            drifted,
            cfg.blocked_total
        ),
        entries,
    }
}
fn ext(raw: &str) -> Result<String, Diagnostic> {
    normalize_extension(raw).ok_or_else(|| Diagnostic::invalid("file association", "扩展名无效"))
}
fn pin(
    cfg: &mut FileAssocGuardConfig,
    ext: &str,
    prog: &str,
    app: String,
    locked: bool,
) -> Result<(), Diagnostic> {
    if locked
        && !cfg.pinned.iter().any(|p| p.ext == ext)
        && cfg.pinned.len() >= MAX_FILE_ASSOC_EXTENSIONS
    {
        return Err(Diagnostic::invalid("file association", "固定规则已达上限"));
    }
    if !locked {
        acl_lock::unlock_user_choice_keys(ext)?;
    }
    cfg.pinned.retain(|p| p.ext != ext);
    if locked {
        cfg.pinned.push(FileAssocPinnedRule {
            ext: ext.into(),
            prog_id: prog.into(),
            app_name: app,
        });
        if cfg.guard_enabled
            && cfg.acl_lock_enabled
            && !registry::query_effective_assoc(ext).ucpd_protected
        {
            acl_lock::lock_user_choice_keys(ext)?;
        }
    }
    Ok(())
}
fn set(
    cfg: &mut FileAssocGuardConfig,
    ext: &str,
    prog: &str,
    locked: bool,
) -> Result<(), Diagnostic> {
    if locked
        && !cfg.pinned.iter().any(|p| p.ext == ext)
        && cfg.pinned.len() >= MAX_FILE_ASSOC_EXTENSIONS
    {
        return Err(Diagnostic::invalid("file association", "固定规则已达上限"));
    }
    registry::set_file_association(
        ext,
        prog,
        locked && cfg.guard_enabled && cfg.acl_lock_enabled,
    )?;
    let current = registry::query_effective_assoc(ext);
    pin(cfg, ext, prog, current.app_name, locked)
}
fn lock(cfg: &mut FileAssocGuardConfig, ext: &str, locked: bool) -> Result<(), Diagnostic> {
    if !locked {
        return pin(cfg, ext, "", String::new(), false);
    }
    let current = registry::query_effective_assoc(ext);
    if current.prog_id.is_empty() {
        return Err(Diagnostic::invalid(
            "file association",
            "此类型尚未设置默认应用",
        ));
    }
    if !current.from_user_choice && !current.ucpd_protected {
        if set(cfg, ext, &current.prog_id, true).is_ok() {
            return Ok(());
        }
    }
    pin(cfg, ext, &current.prog_id, current.app_name, true)
}
pub fn execute_action(
    cfg: &mut FileAssocGuardConfig,
    action: FileAssocAction,
    unix_ms: u64,
) -> Result<FileAssocState, Diagnostic> {
    let mut summary = None;
    match action {
        FileAssocAction::SetDefault {
            ext: raw,
            prog_id,
            lock,
        } => {
            let e = ext(&raw)?;
            set(cfg, &e, &prog_id, lock)?;
        }
        FileAssocAction::SetCustomExe {
            ext: raw,
            exe_path,
            display_name,
            lock,
        } => {
            let e = ext(&raw)?;
            let (id, _) = registry::register_custom_exe(&e, &exe_path, display_name.as_deref())?;
            set(cfg, &e, &id, lock)?;
        }
        FileAssocAction::ApplyCategoryDefault {
            category,
            prog_id,
            lock,
        } => {
            if !is_valid_prog_id(&prog_id) {
                return Err(Diagnostic::invalid("file association", "ProgId 无效"));
            }
            let (mut applied, mut skipped) = (0, 0);
            for (e, _, _) in extensions(cfg)
                .into_iter()
                .filter(|(_, c, _)| *c == category)
            {
                if registry::query_effective_assoc(&e).ucpd_protected {
                    skipped += 1;
                    continue;
                }
                match set(cfg, &e, &prog_id, lock) {
                    Ok(()) => applied += 1,
                    Err(d)
                        if d.kind == DiagnosticKind::AccessDenied
                            && registry::query_effective_assoc(&e).ucpd_protected =>
                    {
                        skipped += 1
                    }
                    Err(d) => return Err(d),
                }
            }
            summary = Some(format!(
                "已应用 {applied} 个类型，已跳过 {skipped} 个 Windows 保护类型"
            ));
        }
        FileAssocAction::ApplyCategoryCustomExe {
            category,
            exe_path,
            display_name,
            lock,
        } => {
            let (mut applied, mut skipped) = (0, 0);
            for (e, _, _) in extensions(cfg)
                .into_iter()
                .filter(|(_, c, _)| *c == category)
            {
                if registry::query_effective_assoc(&e).ucpd_protected {
                    skipped += 1;
                    continue;
                }
                let (id, _) =
                    registry::register_custom_exe(&e, &exe_path, display_name.as_deref())?;
                match set(cfg, &e, &id, lock) {
                    Ok(()) => applied += 1,
                    Err(d)
                        if d.kind == DiagnosticKind::AccessDenied
                            && registry::query_effective_assoc(&e).ucpd_protected =>
                    {
                        skipped += 1
                    }
                    Err(d) => return Err(d),
                }
            }
            summary = Some(format!(
                "已应用 {applied} 个类型，已跳过 {skipped} 个 Windows 保护类型"
            ));
        }
        FileAssocAction::SetLock { ext: raw, locked } => lock(cfg, &ext(&raw)?, locked)?,
        FileAssocAction::LockAllCategory { category, locked } => {
            for (e, _, _) in extensions(cfg)
                .into_iter()
                .filter(|(_, c, _)| *c == category)
            {
                if !locked || !registry::query_effective_assoc(&e).prog_id.is_empty() {
                    lock(cfg, &e, locked)?;
                }
            }
        }
        FileAssocAction::LockAll { locked } => {
            let mut exts: Vec<_> = extensions(cfg).into_iter().map(|(e, _, _)| e).collect();
            for p in &cfg.pinned {
                if !exts.contains(&p.ext) {
                    exts.push(p.ext.clone());
                }
            }
            for e in exts {
                if !locked || !registry::query_effective_assoc(&e).prog_id.is_empty() {
                    lock(cfg, &e, locked)?;
                }
            }
        }
        FileAssocAction::SetGuardConfig { enabled, acl_lock } => {
            if !enabled || !acl_lock {
                for p in &cfg.pinned {
                    acl_lock::unlock_user_choice_keys(&p.ext)?;
                }
            } else {
                for p in &cfg.pinned {
                    if !registry::query_effective_assoc(&p.ext).ucpd_protected {
                        acl_lock::lock_user_choice_keys(&p.ext)?;
                    }
                }
            }
            cfg.guard_enabled = enabled;
            cfg.acl_lock_enabled = acl_lock;
        }
        FileAssocAction::AddExtension { ext: raw, category } => {
            let e = ext(&raw)?;
            if !extensions(cfg).iter().any(|(v, _, _)| v == &e) {
                if cfg.custom_extensions.len() + BUILTIN_FILE_ASSOC_EXTENSIONS.len()
                    >= MAX_FILE_ASSOC_EXTENSIONS
                {
                    return Err(Diagnostic::invalid("file association", "扩展名已达上限"));
                }
                cfg.custom_extensions
                    .push(FileAssocCustomExt { ext: e, category });
            }
        }
        FileAssocAction::RemoveExtension { ext: raw } => {
            let e = ext(&raw)?;
            if BUILTIN_FILE_ASSOC_EXTENSIONS.iter().any(|(v, _)| *v == e) {
                return Err(Diagnostic::invalid("file association", "内置类型不能移除"));
            }
            acl_lock::unlock_user_choice_keys(&e)?;
            cfg.custom_extensions.retain(|v| v.ext != e);
            cfg.pinned.retain(|v| v.ext != e);
            cfg.snapshot.retain(|v| v.ext != e);
        }
        FileAssocAction::SaveSnapshot {} => {
            cfg.snapshot = extensions(cfg)
                .into_iter()
                .filter_map(|(e, _, _)| {
                    let c = registry::query_effective_assoc(&e);
                    (!c.prog_id.is_empty()).then_some(FileAssocSnapshotEntry {
                        ext: e,
                        prog_id: c.prog_id,
                        app_name: c.app_name,
                    })
                })
                .collect();
        }
        FileAssocAction::RestoreSnapshot {} => {
            let (mut applied, mut skipped) = (0, 0);
            for s in cfg.snapshot.clone() {
                if registry::query_effective_assoc(&s.ext).ucpd_protected {
                    skipped += 1;
                    continue;
                }
                let locked = cfg.pinned.iter().any(|p| p.ext == s.ext);
                match set(cfg, &s.ext, &s.prog_id, locked) {
                    Ok(()) => applied += 1,
                    Err(d)
                        if d.kind == DiagnosticKind::AccessDenied
                            && registry::query_effective_assoc(&s.ext).ucpd_protected =>
                    {
                        skipped += 1
                    }
                    Err(d) => return Err(d),
                }
            }
            summary = Some(format!(
                "已恢复 {applied} 个类型，已跳过 {skipped} 个 Windows 保护类型"
            ));
        }
        FileAssocAction::EnforceNow {} => {
            let o = enforce_locked_rules(cfg, unix_ms);
            summary = Some(o.summary);
        }
        FileAssocAction::ClearEvents {} => cfg.recent_events.clear(),
    }
    cfg.validate()
        .map_err(|s| Diagnostic::invalid("file association", s))?;
    let mut state = inspect_state(cfg);
    if let Some(s) = summary {
        state.summary = s;
    }
    Ok(state)
}
#[derive(Default)]
pub struct EnforceOutcome {
    pub changed: bool,
    pub restored: u32,
    pub osd_detail: String,
    pub summary: String,
}
pub fn enforce_locked_rules(cfg: &mut FileAssocGuardConfig, unix_ms: u64) -> EnforceOutcome {
    let mut outcome = EnforceOutcome::default();
    if !cfg.guard_enabled {
        outcome.summary = "默认应用守护已关闭".into();
        return outcome;
    }
    let mut detected = 0;
    for p in cfg.pinned.clone() {
        let current = registry::query_effective_assoc(&p.ext);
        if current.prog_id.eq_ignore_ascii_case(&p.prog_id) {
            if cfg.acl_lock_enabled && !current.ucpd_protected {
                let _ = acl_lock::lock_user_choice_keys(&p.ext);
            }
            continue;
        }
        detected += 1;
        outcome.changed = true;
        cfg.blocked_total = cfg.blocked_total.saturating_add(1);
        let result = if current.ucpd_protected {
            Err(
                Diagnostic::new("file association", DiagnosticKind::AccessDenied)
                    .detail("此类型受 Windows UCPD 内核保护，请使用系统默认应用设置修改"),
            )
        } else {
            registry::set_file_association(&p.ext, &p.prog_id, cfg.acl_lock_enabled)
        };
        let restored = result.is_ok();
        if restored {
            outcome.restored += 1;
        }
        let detail = result.err().map_or_else(
            || "已恢复固定的默认应用".into(),
            |d| d.detail.clone().unwrap_or_else(|| d.to_string()),
        );
        cfg.push_event(FileAssocGuardEvent {
            timestamp_unix_ms: unix_ms,
            ext: p.ext,
            expected_prog_id: p.prog_id,
            expected_app_name: p.app_name,
            tampered_prog_id: current.prog_id,
            tampered_app_name: current.app_name,
            restored,
            detail,
        });
    }
    outcome.summary = format!(
        "检测到 {detected} 次篡改，已恢复 {} 个类型",
        outcome.restored
    );
    if outcome.restored > 0 {
        outcome.osd_detail = format!("已恢复 {} 个默认应用", outcome.restored);
    }
    outcome
}
