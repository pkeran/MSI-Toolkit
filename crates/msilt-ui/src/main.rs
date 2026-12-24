//! MSI-Toolkit Fluent 2 shell.
//!
//! Renderer: Slint 1.19 with `renderer-software` + `backend-winit` (measured on
//! the reference machine at 12.6 MiB private / ~118 ms first frame / 0 GPU
//! context / 0 dGPU wake). Widget style: Fluent 2 from `std-widgets.slint`.
//!
//! Ownership: the UI never touches the EC, never creates an OSD/crosshair
//! window, and never polls IPC. Every hardware intent becomes one `Control`
//! command carrying the current `expected_revision`.
//!
//! Flags:
//!   `--demo`          load a read-only snapshot of the MS-17S3 factory values
//!   `--check-layout`  headless self-check of the geometry + editor invariants

#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

mod demo;
mod dwm;
mod editor;
mod ipc_client;
mod subscriptions;
mod options;
mod dump;
mod updater;
mod view;

use std::cell::RefCell;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use msilt_core::{
    AutomationPreset, AutomationRuleView, ControlChange, FanChannel, IpcCommand, IpcEvent,
    IpcMessage, IpcReply, IpcResult, KeyboardEffect, KeyboardSpeed, OemAction, OemInventory,
    OemPackageId, OemScope, StartupStatus, SystemSnapshot, TelemetrySample, FAN_POINT_COUNT,
    KEYBOARD_ZONE_COUNT,
};
use msilt_core::{FileAssocAction, FileAssocCandidate, FileAssocCategory, FileAssocEntry, FileAssocState};
use slint::{Color, SharedString, Timer, TimerMode};

slint::include_modules!();

use editor::{CurveEditor, ZoneEditor};
use ipc_client::{Endpoint, Incoming, IpcClient};
use subscriptions::SubscriptionPlan;
use options::Options;
use view::{History, Notice};

/// Command codes. **Must stay in sync with the `AppState.command` calls in
/// `ui/**/*.slint`.**
mod cmd {
    pub const PAGE: i32 = 10;
    pub const NAV_TOGGLE: i32 = 11;
    pub const MODE: i32 = 20;
    pub const COOLER: i32 = 21;
    pub const CHARGE: i32 = 22;
    pub const REFRESH: i32 = 23;
    pub const BRIGHTNESS: i32 = 24;
    pub const COLOR: i32 = 25;
    pub const CURVE_APPLY: i32 = 31;
    pub const CURVE_RESET: i32 = 32;
    pub const CURVE_PRESET: i32 = 33;
    pub const FAN_AUTO: i32 = 34;
    pub const GPU_OC_CORE: i32 = 35;
    pub const GPU_OC_MEM: i32 = 36;
    pub const GPU_OC_APPLY: i32 = 37;
    pub const GPU_OC_RESET: i32 = 38;
    pub const GPU_OC_RESTORE_BOOT: i32 = 39;
    pub const ZONE_APPLY: i32 = 41;
    pub const ZONE_PRESET: i32 = 42;
    pub const ZONE_SELECT: i32 = 43;
    pub const ZONE_BRIGHTNESS: i32 = 44;
    pub const ZONE_COLOR: i32 = 45;
    pub const ZONE_EFFECT: i32 = 46;
    pub const ZONE_SPEED: i32 = 47;
    pub const RULE_TOGGLE: i32 = 50;
    pub const DRY_RUN: i32 = 51;
    pub const ENGINE: i32 = 52;
    pub const RULE_ADD_PRESET: i32 = 53;
    pub const RULE_DELETE: i32 = 54;
    pub const RELEASE_OVERRIDES: i32 = 55;
    pub const RECONNECT: i32 = 60;
    pub const BANNER: i32 = 61;
    pub const TOAST_DISMISS: i32 = 62;
    pub const OPEN_SETTINGS: i32 = 63;
    pub const STATUS_PILL: i32 = 64;
    pub const HELP_POPOVER: i32 = 65;
    pub const MONITOR_PAUSE: i32 = 70;
    pub const MONITOR_WINDOW: i32 = 71;
    pub const EXPORT: i32 = 80;
    pub const THEME: i32 = 82;
    pub const STARTUP: i32 = 83;
    pub const OEM_SCOPE: i32 = 84;
    pub const OEM_DISABLE_AUTO: i32 = 85;
    pub const OEM_STOP_NOW: i32 = 86;
    pub const OEM_DISABLE_AND_STOP: i32 = 87;
    pub const OEM_RESTORE: i32 = 88;
    pub const OEM_UNINSTALL_ASK: i32 = 89;
    pub const GPU_TELEMETRY: i32 = 90;
    pub const OSD_ENABLE: i32 = 91;
    pub const OSD_DURATION: i32 = 92;
    pub const OEM_UNINSTALL_CONFIRM: i32 = 93;
    pub const OEM_REFRESH: i32 = 94;
    pub const TEST_OSD: i32 = 95;
    pub const UPDATE_CHECK: i32 = 96;
    pub const UPDATE_INSTALL: i32 = 97;
    pub const UPDATE_OPEN_PAGE: i32 = 98;
    pub const UPDATE_AUTO_CHECK: i32 = 99;
    pub const OPEN_CONFIG_DIR: i32 = 102;
    pub const LAUNCH_UNINSTALL: i32 = 103;
    pub const ASSOC_REFRESH: i32 = 110;
    pub const ASSOC_GUARD: i32 = 111;
    pub const ASSOC_ACL: i32 = 112;
    pub const ASSOC_ENFORCE: i32 = 113;
    pub const ASSOC_SAVE: i32 = 114;
    pub const ASSOC_RESTORE: i32 = 115;
    pub const ASSOC_LOCK_ALL: i32 = 116;
    pub const ASSOC_CATEGORY: i32 = 117;
    pub const ASSOC_LOCK_GROUP: i32 = 118;
    pub const ASSOC_BIND_GROUP: i32 = 119;
    pub const ASSOC_EXPAND: i32 = 120;
    pub const ASSOC_LOCK: i32 = 121;
    pub const ASSOC_ADD: i32 = 122;
    pub const ASSOC_REMOVE: i32 = 123;
    pub const ASSOC_BROWSE: i32 = 124;
    pub const ASSOC_SETTINGS: i32 = 125;
    pub const ASSOC_CLEAR: i32 = 126;
}

const TOAST_TTL_SHORT: Duration = Duration::from_millis(2_600);
const TOAST_TTL_LONG: Duration = Duration::from_millis(4_000);
const MIN_WINDOW: (f32, f32) = (820.0, 580.0);

/// Process start, used for the first-frame measurement (the software renderer
/// has no `RenderingSetup` hook, so "frame is up" is observed from the DWM
/// callback that runs right after `show`).
static PROCESS_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn elapsed_ms() -> i32 {
    PROCESS_START
        .get()
        .map(|start| start.elapsed().as_millis().min(i32::MAX as u128) as i32)
        .unwrap_or(-1)
}

// ── application state ───────────────────────────────────────────────────────

struct App {
    ui: slint::Weak<AppWindow>,
    snapshot: SystemSnapshot,
    curves: [CurveEditor; 2],
    zones: ZoneEditor,
    gpu_oc_draft: (i16, i16),
    gpu_oc_dirty: bool,
    history: History,
    demo: bool,
    ipc: Option<IpcClient>,
    endpoint: Endpoint,
    connected: bool,
    dark: bool,
    started: Instant,
    report: dwm::DwmReport,
    toast_visible: bool,
    toast_seq: u64,
    toast_notice: Notice,
    app_installed: bool,
    demo_tick: u64,
    subscriptions: SubscriptionPlan,
    pending_control: Option<(u64, ControlChange)>,
    pending_fan_reset: Option<u64>,
    pending_fan_curves: Vec<(FanChannel, msilt_core::FanCurve)>,
    pending_fan_batch: bool,
    config: Option<(u64, msilt_core::AppConfig)>,
    config_pending: Option<u64>,
    theme_override: Option<bool>,
    first_frame_ms: i32,
    startup: StartupStatus,
    oem: OemInventory,
    oem_busy: bool,
    pending_tools_notice: Option<&'static str>,
    pending_auto_toast: Option<&'static str>,
    pending_release_toast: bool,
    pending_releases: Vec<msilt_core::ControlTarget>,
    auto_rules: Vec<AutomationRuleView>,
    auto_summary: String,
    update_state: i32,
    update_status_text: String,
    update_release: Option<updater::ReleaseInfo>,
    startup_update_checked: bool,
    auto_start_tried: bool,
    connecting: bool,
    headless: bool,
    file_assoc: Option<FileAssocState>,
    assoc_snapshot: Vec<FileAssocEntry>,
    assoc_candidates: Vec<FileAssocCandidate>,
    assoc_state_pending: Option<u64>,
    assoc_action_pending: Option<u64>,
    assoc_candidate_pending: Option<(u64, String)>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn take_app() -> Option<App> {
    APP.with(|cell| cell.borrow_mut().take())
}

fn put_app(app: App) {
    APP.with(|cell| *cell.borrow_mut() = Some(app));
}

fn with_app(mut f: impl FnMut(&mut App)) {
    let Some(mut app) = take_app() else {
        return;
    };
    f(&mut app);
    put_app(app);
}

fn curves_from(snapshot: &SystemSnapshot) -> [CurveEditor; 2] {
    let make = |channel: FanChannel, state: Option<&msilt_core::FanState>| match state {
        Some(state) => CurveEditor::new(channel, state),
        None => CurveEditor::placeholder(channel),
    };
    [
        make(FanChannel::Cpu, snapshot.hardware.cpu_fan.as_ref()),
        make(FanChannel::Gpu, snapshot.hardware.gpu_fan.as_ref()),
    ]
}

impl App {

    fn push_file_assoc(&self) {
        let Some(ui) = self.ui.upgrade() else { return; };
        let state = ui.global::<AppState>();
        state.set_assoc_loaded(self.file_assoc.is_some());
        state.set_assoc_busy(self.assoc_action_pending.is_some() || self.assoc_state_pending.is_some());
        state.set_assoc_candidates_loading(self.assoc_candidate_pending.is_some());
        if let Some(assoc) = self.file_assoc.as_ref() {
            view::apply_file_assoc(&state, assoc);
            let ext = state.get_assoc_expanded_ext();
            let mut candidates = self.assoc_candidates.clone();
            if let Some(entry) = assoc.entries.iter().find(|entry| entry.ext == ext.as_str()) {
                for candidate in &mut candidates { candidate.is_current = candidate.prog_id == entry.current_prog_id; }
                if !entry.current_prog_id.is_empty() && !candidates.iter().any(|candidate| candidate.is_current)
                    && self.assoc_candidate_pending.is_none() && !ext.is_empty() {
                    candidates.insert(0, FileAssocCandidate {
                        prog_id: entry.current_prog_id.clone(), app_name: entry.current_app_name.clone(), executable: entry.current_exe.clone(),
                        is_current: true, is_custom: !entry.current_exe.is_empty(), hijack_suspect: entry.hijack_suspect, suspect_vendor: entry.suspect_vendor.clone(),
                    });
                }
            }
            view::apply_file_assoc_candidates(&state, &candidates);
        }
    }

    fn request_file_assoc(&mut self) {
        if self.demo || !self.connected || self.assoc_state_pending.is_some() || self.assoc_action_pending.is_some() { return; }
        if let Some(ipc) = self.ipc.as_ref() {
            match ipc.send(IpcCommand::GetFileAssocState {}) {
                Ok(id) => self.assoc_state_pending = Some(id),
                Err(error) => self.on_disconnect(error.to_string()),
            }
        }
    }

    fn can_manage_file_assoc(&self) -> bool {
        self.file_assoc.is_some() && (self.demo || self.connected) && !self.endpoint.diagnostic
            && self.assoc_action_pending.is_none() && self.assoc_state_pending.is_none()
    }

    fn manage_file_assoc(&mut self, action: FileAssocAction) {
        if !self.can_manage_file_assoc() { return; }
        if self.demo {
            if let Some(state) = self.file_assoc.as_mut() {
                match demo::apply_file_assoc_action(state, &mut self.assoc_snapshot, action) {
                    Ok(()) => self.transient(3, "默认应用保护", "设置已更新".into()),
                    Err(error) => self.transient(1, "操作未生效", error),
                }
            }
        } else if let Some(ipc) = self.ipc.as_ref() {
            match ipc.send(IpcCommand::ManageFileAssoc { action }) {
                Ok(id) => self.assoc_action_pending = Some(id),
                Err(error) => self.on_disconnect(error.to_string()),
            }
        }
        self.push_file_assoc();
    }

    fn on_file_assoc_command(&mut self, kind: i32, value: i32) {
        if kind == cmd::ASSOC_REFRESH { self.request_file_assoc(); return; }
        if kind == cmd::ASSOC_SETTINGS { self.open_assoc_settings(); return; }
        if kind == cmd::ASSOC_CATEGORY {
            if let Some(ui) = self.ui.upgrade() {
                let state = ui.global::<AppState>();
                state.set_assoc_category(value.clamp(0, 7));
                state.set_assoc_expanded_ext("".into());
            }
            self.assoc_candidates.clear();
            self.assoc_candidate_pending = None;
            return;
        }
        if !self.can_manage_file_assoc() { return; }
        let Some(assoc) = self.file_assoc.as_ref() else { return; };
        let action = match kind {
            cmd::ASSOC_GUARD => FileAssocAction::SetGuardConfig { enabled: value != 0, acl_lock: assoc.acl_lock_enabled },
            cmd::ASSOC_ACL => FileAssocAction::SetGuardConfig { enabled: assoc.guard_enabled, acl_lock: value != 0 },
            cmd::ASSOC_ENFORCE => FileAssocAction::EnforceNow {},
            cmd::ASSOC_SAVE => FileAssocAction::SaveSnapshot {},
            cmd::ASSOC_RESTORE => FileAssocAction::RestoreSnapshot {},
            cmd::ASSOC_LOCK_ALL => FileAssocAction::LockAll { locked: value != 0 },
            cmd::ASSOC_LOCK_GROUP => {
                let Some(category) = self.assoc_category() else { return; };
                FileAssocAction::LockAllCategory { category, locked: value != 0 }
            }
            cmd::ASSOC_BIND_GROUP => {
                let Some(category) = self.assoc_category() else { return; };
                let Some(exe_path) = self.pick_assoc_executable() else { return; };
                FileAssocAction::ApplyCategoryCustomExe { category, exe_path, display_name: None, lock: true }
            }
            cmd::ASSOC_CLEAR => FileAssocAction::ClearEvents {},
            _ => return,
        };
        self.manage_file_assoc(action);
    }

    fn assoc_category(&self) -> Option<FileAssocCategory> {
        let ui = self.ui.upgrade()?;
        let category = FileAssocCategory::from_index(ui.global::<AppState>().get_assoc_category())?;
        (category != FileAssocCategory::Custom).then_some(category)
    }

    fn pick_assoc_executable(&mut self) -> Option<String> {
        if self.headless { return None; }
        let owner = self.ui.upgrade().and_then(|ui| dwm::hwnd_of(ui.window()));
        let path = dwm::pick_executable_file(owner)?;
        if !msilt_core::is_valid_exe_path(&path) {
            self.transient(1, "请选择应用程序", "选择有效的本地 .exe 文件".into());
            return None;
        }
        Some(path)
    }

    fn open_assoc_settings(&mut self) {
        if self.demo { self.transient(4, "演示模式", "实际使用时将在 Windows 默认应用设置中更改".into()); }
        else if !self.headless { dwm::open_default_apps_settings(); }
    }

    fn expand_file_assoc(&mut self, ext: &str) {
        let Some(ui) = self.ui.upgrade() else { return; };
        let state = ui.global::<AppState>();
        if !self.file_assoc.as_ref().is_some_and(|assoc| assoc.entries.iter().any(|entry| entry.ext == ext)) { return; }
        let close = state.get_assoc_expanded_ext().as_str() == ext;
        state.set_assoc_expanded_ext(if close { "".into() } else { ext.into() });
        self.assoc_candidates.clear();
        self.assoc_candidate_pending = None;
        if close { return; }
        if self.demo { self.assoc_candidates = demo::file_assoc_candidates(ext); }
        else if let Some(ipc) = self.ipc.as_ref() {
            match ipc.send(IpcCommand::GetFileAssocCandidates { ext: ext.into() }) {
                Ok(id) => self.assoc_candidate_pending = Some((id, ext.into())),
                Err(error) => self.on_disconnect(error.to_string()),
            }
        }
    }

    fn on_file_assoc_text(&mut self, kind: i32, value: &str) {
        if kind == cmd::ASSOC_EXPAND { self.expand_file_assoc(value); return; }
        if !self.can_manage_file_assoc() { return; }
        let action = match kind {
            cmd::ASSOC_ADD => {
                let Some(ext) = msilt_core::normalize_extension(value) else {
                    self.transient(1, "扩展名无效", "请输入扩展名，例如 .psd".into()); return;
                };
                if self.file_assoc.as_ref().is_some_and(|assoc| assoc.entries.iter().any(|entry| entry.ext == ext)) {
                    self.transient(1, "扩展名已存在", ext); return;
                }
                FileAssocAction::AddExtension { ext, category: FileAssocCategory::Custom }
            }
            cmd::ASSOC_LOCK => {
                let Some(entry) = self.file_assoc.as_ref().and_then(|assoc| assoc.entries.iter().find(|entry| entry.ext == value)) else { return; };
                FileAssocAction::SetLock { ext: value.into(), locked: !entry.locked }
            }
            cmd::ASSOC_REMOVE => {
                if !self.file_assoc.as_ref().is_some_and(|assoc| assoc.entries.iter().any(|entry| entry.ext == value && entry.custom_ext)) { return; }
                if let Some(ui) = self.ui.upgrade() {
                    if ui.global::<AppState>().get_assoc_expanded_ext().as_str() == value {
                        ui.global::<AppState>().set_assoc_expanded_ext("".into());
                        self.assoc_candidates.clear(); self.assoc_candidate_pending = None;
                    }
                }
                FileAssocAction::RemoveExtension { ext: value.into() }
            }
            cmd::ASSOC_BROWSE => {
                let Some(entry) = self.file_assoc.as_ref().and_then(|assoc| assoc.entries.iter().find(|entry| entry.ext == value)) else { return; };
                if entry.ucpd_protected { self.open_assoc_settings(); return; }
                let Some(exe_path) = self.pick_assoc_executable() else { return; };
                FileAssocAction::SetCustomExe { ext: value.into(), exe_path, display_name: None, lock: true }
            }
            _ => return,
        };
        self.manage_file_assoc(action);
    }

    fn select_file_assoc(&mut self, ext: &str, prog_id: &str) {
        if !self.can_manage_file_assoc() { return; }
        let Some(ui) = self.ui.upgrade() else { return; };
        if ui.global::<AppState>().get_assoc_expanded_ext().as_str() != ext { return; }
        let Some(entry) = self.file_assoc.as_ref().and_then(|assoc| assoc.entries.iter().find(|entry| entry.ext == ext)) else { return; };
        if entry.ucpd_protected { self.open_assoc_settings(); return; }
        if !self.assoc_candidates.iter().any(|candidate| candidate.prog_id == prog_id) && entry.current_prog_id != prog_id { return; }
        self.manage_file_assoc(FileAssocAction::SetDefault { ext: ext.into(), prog_id: prog_id.into(), lock: true });
    }

    fn push_toast(&self) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        let state = ui.global::<AppState>();
        state.set_toast_level(self.toast_notice.level);
        state.set_toast_title(self.toast_notice.title.clone().into());
        state.set_toast_text(self.toast_notice.text.clone().into());
        state.set_toast_visible(self.toast_visible);
    }

    fn push_system_metrics(&self) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        let state = ui.global::<AppState>();
        state.set_session_seconds(self.started.elapsed().as_secs().min(i32::MAX as u64) as i32);
        state.set_private_kib(dwm::private_kib().map_or(-1, |kib| kib as i32));
        state.set_app_installed(if self.demo { true } else { self.app_installed });
    }

    /// Pushes the view model into Slint globals (used on state/config/tools changes,
    /// NEVER on 1 Hz telemetry ticks or toast visibility toggles).
    fn push_all(&self) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        let state = ui.global::<AppState>();
        view::apply_snapshot(&state, &self.snapshot, self.demo);
        view::apply_curves(&state, &self.curves);
        view::apply_curve_flags(&state, &self.curves, self.curve_channel());
        view::apply_zones(&state, &self.zones, self.dark);
        self.push_gpu_oc_draft(&state);
        if state.get_page() == 6 {
            view::apply_history(&state, &self.history);
        } else if state.get_page() == 0 {
            view::apply_history_paths(&state, &self.history);
        }
        view::apply_system_tools(&state, &self.startup, &self.oem);
        view::apply_automation_rules(&state, &self.auto_rules, &self.auto_summary);
        self.push_file_assoc();
        state.set_oem_busy(self.oem_busy);
        state.set_dark(self.dark);
        if let Some((_, config)) = self.config {
            state.set_theme_choice(match config.theme {
                msilt_core::Theme::System => 0,
                msilt_core::Theme::Dark => 1,
                msilt_core::Theme::Light => 2,
            });
        } else {
            state.set_theme_choice(match self.theme_override {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            });
        }

        state.set_connection(if self.demo {
            3
        } else if self.connected {
            1
        } else if self.ipc.is_some() || self.connecting {
            0
        } else {
            2
        });
        let (conn_level, conn_text) = if self.demo {
            (0, "演示模式")
        } else if !self.connected {
            if self.ipc.is_some() || self.connecting {
                (4, "正在连接…")
            } else {
                (2, "服务未运行")
            }
        } else if self.snapshot.status == msilt_core::DaemonStatus::Starting {
            (4, "正在初始化")
        } else if self.snapshot.ec_write_status == msilt_core::EcWriteStatus::RecoveryRequired {
            (2, "控制已暂停")
        } else if self.snapshot.status == msilt_core::DaemonStatus::Degraded {
            (1, "控制受限")
        } else {
            match self.snapshot.ec_write_status {
                msilt_core::EcWriteStatus::Enabled => (3, "服务正常"),
                msilt_core::EcWriteStatus::ConflictDetected => (1, "软件冲突"),
                msilt_core::EcWriteStatus::ReadOnlyFirmware
                | msilt_core::EcWriteStatus::UnverifiedMapping => (1, "仅查看"),
                msilt_core::EcWriteStatus::Unavailable => (1, "控制受限"),
                msilt_core::EcWriteStatus::RecoveryRequired => (2, "控制已暂停"),
            }
        };
        state.set_connection_level(conn_level);
        state.set_connection_text(conn_text.into());
        state.set_demo(self.demo);
        state.set_first_frame_ms(self.first_frame_ms);
        state.set_curve_apply_pending(
            self.pending_control.is_some() || self.pending_fan_reset.is_some(),
        );
        state.set_request_pending(
            self.pending_control.is_some()
                || self.pending_fan_reset.is_some()
                || self.config_pending.is_some(),
        );
        state.set_config_known(self.config.is_some());
        if let Some((_, config)) = self.config {
            state.set_automation_enabled(config.automation.enabled);
            state.set_osd_enabled(config.osd.enabled);
            state.set_osd_duration(i32::from(config.osd.duration_ms));
            state.set_gpu_oc_restore_boot(config.restore_gpu_offset_on_boot);
            state.set_update_auto_check(config.updates.auto_check);
            state.set_override_policy(match config.automation.manual_override {
                msilt_core::ManualOverride::UntilReleased => "手动恢复前保持".into(),
                msilt_core::ManualOverride::Timed { seconds } => format!("{seconds} 秒后恢复自动").into(),
            });
        }
        state.set_app_installed(if self.demo { true } else { self.app_installed });
        state.set_diagnostic(self.endpoint.diagnostic);
        state.set_render_backend("纯 CPU 软件渲染".into());
        if state.get_page() == 8 {
            state.set_session_seconds(self.started.elapsed().as_secs().min(i32::MAX as u64) as i32);
            state.set_private_kib(dwm::private_kib().map_or(-1, |kib| kib as i32));
        }
        state.set_diagnostics_hint(self.report.summary().into());
        state.set_update_state(self.update_state);
        state.set_update_latest(
            self.update_release
                .as_ref()
                .map(|r| r.tag.clone())
                .unwrap_or_default()
                .into(),
        );
        state.set_update_status_text(self.update_status_text.clone().into());

        // Persistent banner ONLY for global blocking abnormal states (updates use the left-nav badge).
        let installed = !self.demo && self.app_installed;
        let notice = if self.connecting && !self.connected {
            None
        } else {
            view::notice(&self.snapshot, self.connected, self.demo, installed)
        };
        match notice {
            Some(notice) => {
                state.set_banner_visible(true);
                state.set_banner_level(notice.level);
                state.set_banner_title(notice.title.into());
                state.set_banner_text(notice.text.into());
                state.set_banner_action(notice.action.into());
            }
            None => {
                state.set_banner_visible(false);
                state.set_banner_title("".into());
                state.set_banner_text("".into());
                state.set_banner_action("".into());
            }
        }

        // Sync floating toast state as well.
        self.push_toast();
    }

    fn push_gpu_oc_draft(&self, state: &AppState<'_>) {
        state.set_gpu_oc_draft_core(i32::from(self.gpu_oc_draft.0));
        state.set_gpu_oc_draft_mem(i32::from(self.gpu_oc_draft.1));
        state.set_gpu_oc_dirty(self.gpu_oc_dirty);
    }

    fn sync_gpu_oc_from_snapshot(&mut self, force: bool) {
        if let Some(oc) = self.snapshot.hardware.gpu_clock_offset {
            if force || !self.gpu_oc_dirty {
                self.gpu_oc_draft = (oc.core_mhz, oc.mem_mhz);
                self.gpu_oc_dirty = false;
            }
        } else {
            self.gpu_oc_draft = (0, 0);
            self.gpu_oc_dirty = false;
        }
    }

    fn curve_channel(&self) -> usize {
        self.ui
            .upgrade()
            .map(|ui| ui.global::<AppState>().get_curve_channel().clamp(0, 1) as usize)
            .unwrap_or(0)
    }

    fn transient(&mut self, level: i32, title: &str, text: String) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        let ttl = if level == 1 || level == 2 { TOAST_TTL_LONG } else { TOAST_TTL_SHORT };
        self.toast_notice = Notice {
            level,
            title: title.to_string(),
            text,
            action: String::new(),
        };
        self.toast_visible = true;
        self.push_toast();
        Timer::single_shot(ttl, move || {
            with_app(|app| {
                if app.toast_seq == seq && app.toast_visible {
                    // Keep title/text intact while fading out smoothly.
                    app.toast_visible = false;
                    app.push_toast();
                }
            });
        });
    }

    fn dismiss_toast(&mut self) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        if self.toast_visible {
            self.toast_visible = false;
            self.push_toast();
        }
    }

    fn apply_snapshot(&mut self, snapshot: SystemSnapshot) {
        if snapshot.revision < self.snapshot.revision {
            return;
        }
        let was_unavailable = self.connected
            && (self.snapshot.status == msilt_core::DaemonStatus::Degraded
                || self.snapshot.ec_write_status == msilt_core::EcWriteStatus::Unavailable);
        let recovered = was_unavailable
            && snapshot.status == msilt_core::DaemonStatus::Ready
            && snapshot.ec_write_status == msilt_core::EcWriteStatus::Enabled;
        let mode_changed =
            self.snapshot.hardware.performance_mode != snapshot.hardware.performance_mode;
        let keep_cpu = !mode_changed && self.curves[0].is_dirty();
        let keep_gpu = !mode_changed && self.curves[1].is_dirty();
        self.snapshot = snapshot;
        let fresh = curves_from(&self.snapshot);
        if !keep_cpu {
            self.curves[0] = fresh[0].clone();
        }
        if !keep_gpu {
            self.curves[1] = fresh[1].clone();
        }
        self.sync_gpu_oc_from_snapshot(false);
        self.connected = true;
        if recovered {
            self.transient(3, "硬件控制已恢复", String::new());
        }
    }

    fn apply_telemetry(&mut self, sample: &TelemetrySample) {
        let smoothed = self.history.push(sample);
        let age = unix_now_ms().saturating_sub(sample.sampled_at_unix_ms);
        if let Some(ui) = self.ui.upgrade() {
            let state = ui.global::<AppState>();
            view::apply_telemetry(&state, sample, smoothed, age);
            match state.get_page() {
                0 => view::apply_history_paths(&state, &self.history),
                6 => view::apply_history(&state, &self.history),
                _ => {}
            }
        }
    }

    fn apply_battery(&mut self, sample: &msilt_core::BatterySample) {
        if let Some(source) = sample.power_source {
            self.snapshot.hardware.power_source = Some(source);
        }
        if let Some(percent) = sample.battery_percent {
            self.snapshot.hardware.battery_percent = Some(percent);
        }
        if let Some(detail) = sample.detail {
            self.snapshot.hardware.battery_detail = Some(detail);
        }
        if let Some(ui) = self.ui.upgrade() {
            let state = ui.global::<AppState>();
            view::apply_battery(&state, sample);
        }
    }

    fn on_disconnect(&mut self, reason: String) {
        self.connected = false;
        self.connecting = false;
        self.subscriptions = SubscriptionPlan::default();
        self.pending_control = None;
        self.pending_fan_reset = None;
        self.pending_fan_curves.clear();
        self.pending_fan_batch = false;
        self.config_pending = None;
        self.pending_tools_notice = None;
        self.pending_auto_toast = None;
        self.pending_release_toast = false;
        self.pending_releases.clear();
        self.oem_busy = false;
        self.config = None;
        self.ipc = None;
        self.file_assoc = None;
        self.assoc_state_pending = None;
        self.assoc_action_pending = None;
        self.assoc_candidate_pending = None;
        self.assoc_candidates.clear();
        self.transient(2, "后台服务已断开", reason);
    }

    fn sync_subscriptions(&mut self) {
        if !self.connected || self.demo { return; }
        let Some(ui) = self.ui.upgrade() else { return; };
        let state = ui.global::<AppState>();
        let desired = subscriptions::for_page(
            state.get_page(),
            state.get_monitor_paused(),
            state.get_gpu_telemetry(),
        );
        if let Some(topics) = self.subscriptions.next(desired) {
            if let Some(ipc) = self.ipc.as_ref() {
                if let Err(error) = ipc.send(IpcCommand::SetSubscriptions { topics }) {
                    self.on_disconnect(format!("连接中断：{error}"));
                }
            }
        }
    }

    fn submit(&mut self, change: ControlChange) {
        if self.demo {
            self.transient(4, "演示模式", "当前为演示模式，不会改动本机硬件。".into());
            return;
        }
        if self.endpoint.diagnostic
            || self.pending_control.is_some()
            || self.pending_fan_reset.is_some()
            || !self.connected
        {
            return;
        }
        if !view::can_submit(&self.snapshot, &change) {
            self.transient(1, "暂不支持此选项", "当前设备或状态无法应用该设置。".into());
            return;
        }
        let Some(ipc) = self.ipc.as_ref() else {
            self.transient(2, "后台服务未连接", "请先启动或重新连接后台服务。".into());
            return;
        };
        let command = IpcCommand::Control {
            expected_revision: self.snapshot.revision,
            change: change.clone(),
        };
        match ipc.send(command) {
            Ok(id) => {
                self.pending_control = Some((id, change));
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    state.set_curve_apply_pending(true);
                    state.set_request_pending(true);
                }
            }
            Err(error) => self.on_disconnect(format!("发送失败：{error}")),
        }
    }

    fn submit_fan_reset(&mut self) {
        if self.demo {
            self.transient(4, "演示模式", "当前为演示模式，不会改动本机硬件。".into());
            return;
        }
        if self.endpoint.diagnostic
            || self.pending_control.is_some()
            || self.pending_fan_reset.is_some()
            || !self.connected
        {
            return;
        }
        let Some(ipc) = self.ipc.as_ref() else {
            self.transient(2, "后台服务未连接", "请先启动或重新连接后台服务。".into());
            return;
        };
        let command = IpcCommand::ResetFanMode {
            expected_revision: self.snapshot.revision,
        };
        match ipc.send(command) {
            Ok(id) => {
                self.pending_fan_reset = Some(id);
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    state.set_curve_apply_pending(true);
                    state.set_request_pending(true);
                }
            }
            Err(error) => self.on_disconnect(format!("发送失败：{error}")),
        }
    }

    fn on_command(&mut self, kind: i32, a: i32, b: i32) {
        if (cmd::ASSOC_REFRESH..=cmd::ASSOC_CLEAR).contains(&kind) {
            self.on_file_assoc_command(kind, a);
            self.push_file_assoc();
            return;
        }
        match kind {
            cmd::PAGE => {
                let target = a.clamp(0, 8);
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    state.set_help_topic(0);
                    state.set_page(target);
                    if target == 0 {
                        view::apply_history_paths(&state, &self.history);
                    } else if target == 6 {
                        view::apply_history(&state, &self.history);
                    } else if target == 8 {
                        self.push_system_metrics();
                    }
                }
                self.sync_subscriptions();
                if target == 7 && self.file_assoc.is_none() { self.request_file_assoc(); }
                return;
            }
            cmd::NAV_TOGGLE => {
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    if b == 1 {
                        state.set_nav_collapsed(a != 0);
                    } else {
                        state.set_nav_collapsed(!state.get_nav_collapsed());
                    }
                }
                return;
            }
            cmd::HELP_POPOVER => {
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    let cur = state.get_help_topic();
                    state.set_help_topic(if a <= 0 || cur == a { 0 } else { a });
                }
                return;
            }
            cmd::CURVE_RESET => {
                if a < 0 {
                    for editor in &mut self.curves {
                        editor.reset();
                    }
                } else if let Some(editor) = self.curves.get_mut(a.clamp(0, 1) as usize) {
                    editor.reset();
                }
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    view::apply_curves(&state, &self.curves);
                    view::apply_curve_flags(&state, &self.curves, self.curve_channel());
                }
                return;
            }
            cmd::CURVE_PRESET => {
                let preset_kind = a.clamp(0, 2) as u8;
                for editor in &mut self.curves {
                    editor.preset(preset_kind);
                }
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    view::apply_curves(&state, &self.curves);
                    view::apply_curve_flags(&state, &self.curves, self.curve_channel());
                }
                return;
            }
            cmd::CURVE_APPLY => {
                if a < 0 {
                    let mut batch = Vec::new();
                    let any_dirty = self.curves.iter().any(CurveEditor::is_dirty);
                    for (idx, channel) in [FanChannel::Cpu, FanChannel::Gpu].into_iter().enumerate() {
                        if self.curves[idx].is_editable() && (!any_dirty || self.curves[idx].is_dirty()) {
                            batch.push((channel, self.curves[idx].curve()));
                        }
                    }
                    if batch.is_empty() {
                        return;
                    }
                    if self.demo {
                        self.transient(4, "演示模式", "当前为演示模式，不会改动本机硬件。".into());
                        return;
                    }
                    let (first_ch, first_curve) = batch.remove(0);
                    self.pending_fan_batch = !batch.is_empty();
                    self.pending_fan_curves = batch;
                    self.submit(ControlChange::SetFanCurve {
                        channel: first_ch,
                        curve: first_curve,
                    });
                } else {
                    let channel = a.clamp(0, 1) as usize;
                    let curve = self.curves[channel].curve();
                    let fan_channel = if channel == 0 { FanChannel::Cpu } else { FanChannel::Gpu };
                    self.pending_fan_curves.clear();
                    self.pending_fan_batch = false;
                    self.submit(ControlChange::SetFanCurve { channel: fan_channel, curve });
                }
                return;
            }
            cmd::FAN_AUTO => {
                self.submit_fan_reset();
                return;
            }
            cmd::GPU_OC_CORE => {
                let (min, max) = self
                    .snapshot
                    .hardware
                    .gpu_clock_offset
                    .map_or((0, 200), |o| (o.core_min_mhz, o.core_max_mhz));
                let next = a.clamp(i32::from(min), i32::from(max)) as i16;
                self.gpu_oc_draft.0 = next;
                let cur = self.snapshot.hardware.gpu_clock_offset.map_or((0, 0), |o| (o.core_mhz, o.mem_mhz));
                self.gpu_oc_dirty = self.gpu_oc_draft != cur;
                if let Some(ui) = self.ui.upgrade() {
                    self.push_gpu_oc_draft(&ui.global::<AppState>());
                }
                return;
            }
            cmd::GPU_OC_MEM => {
                let (min, max) = self
                    .snapshot
                    .hardware
                    .gpu_clock_offset
                    .map_or((0, 200), |o| (o.mem_min_mhz, o.mem_max_mhz));
                let next = a.clamp(i32::from(min), i32::from(max)) as i16;
                self.gpu_oc_draft.1 = next;
                let cur = self.snapshot.hardware.gpu_clock_offset.map_or((0, 0), |o| (o.core_mhz, o.mem_mhz));
                self.gpu_oc_dirty = self.gpu_oc_draft != cur;
                if let Some(ui) = self.ui.upgrade() {
                    self.push_gpu_oc_draft(&ui.global::<AppState>());
                }
                return;
            }
            cmd::GPU_OC_APPLY => {
                let (core_mhz, mem_mhz) = self.gpu_oc_draft;
                if self.demo {
                    if let Some(oc) = self.snapshot.hardware.gpu_clock_offset.as_mut() {
                        oc.core_mhz = core_mhz;
                        oc.mem_mhz = mem_mhz;
                    }
                    self.gpu_oc_dirty = false;
                    self.transient(4, "演示模式", format!("演示预览：核心 +{core_mhz} MHz / 显存 +{mem_mhz} MHz。"));
                    self.push_all();
                    return;
                }
                self.submit(ControlChange::SetGpuClockOffset { core_mhz, mem_mhz });
                return;
            }
            cmd::GPU_OC_RESET => {
                self.gpu_oc_draft = (0, 0);
                if self.demo {
                    if let Some(oc) = self.snapshot.hardware.gpu_clock_offset.as_mut() {
                        oc.core_mhz = 0;
                        oc.mem_mhz = 0;
                    }
                    self.gpu_oc_dirty = false;
                    self.transient(4, "演示模式", "演示预览：已重置显卡频率偏移为 0 MHz。".into());
                    self.push_all();
                    return;
                }
                self.gpu_oc_dirty = false;
                self.submit(ControlChange::SetGpuClockOffset { core_mhz: 0, mem_mhz: 0 });
                return;
            }
            cmd::GPU_OC_RESTORE_BOOT => {
                let enabled = a != 0;
                if self.demo {
                    if let Some((_, config)) = self.config.as_mut() {
                        config.restore_gpu_offset_on_boot = enabled;
                    }
                } else {
                    self.update_config(|config| config.restore_gpu_offset_on_boot = enabled);
                    return;
                }
            }
            cmd::ZONE_PRESET => {
                self.zones.apply_preset(a.clamp(0, 3) as usize);
                if let Some(ui) = self.ui.upgrade() {
                    view::apply_zones(&ui.global::<AppState>(), &self.zones, self.dark);
                }
                return;
            }
            cmd::ZONE_SELECT => {
                if a == 1 {
                    self.zones.select_all();
                } else {
                    self.zones.select_none();
                }
                if let Some(ui) = self.ui.upgrade() {
                    view::apply_zones(&ui.global::<AppState>(), &self.zones, self.dark);
                }
                return;
            }
            cmd::ZONE_BRIGHTNESS => {
                self.zones.set_brightness(a);
                if let Some(ui) = self.ui.upgrade() {
                    view::apply_zones(&ui.global::<AppState>(), &self.zones, self.dark);
                }
                return;
            }
            cmd::ZONE_EFFECT => {
                let effect = match a {
                    1 => KeyboardEffect::Breathing,
                    2 => KeyboardEffect::ColorCycle,
                    3 => KeyboardEffect::Wave,
                    _ => KeyboardEffect::Static,
                };
                self.zones.set_effect(effect);
                if let Some(ui) = self.ui.upgrade() {
                    view::apply_zones(&ui.global::<AppState>(), &self.zones, self.dark);
                }
                return;
            }
            cmd::ZONE_SPEED => {
                let speed = match a {
                    0 => KeyboardSpeed::Slow,
                    2 => KeyboardSpeed::Fast,
                    _ => KeyboardSpeed::Medium,
                };
                self.zones.set_speed(speed);
                if let Some(ui) = self.ui.upgrade() {
                    view::apply_zones(&ui.global::<AppState>(), &self.zones, self.dark);
                }
                return;
            }
            cmd::ZONE_APPLY => {
                let zones = self.zones.scaled();
                let effect = self.zones.effect();
                let speed = self.zones.speed();
                self.submit(ControlChange::SetKeyboardLighting { zones, effect, speed });
                if self.demo {
                    if let Some(ui) = self.ui.upgrade() {
                        ui.global::<AppState>().set_keyboard_submit("演示模式".into());
                    }
                }
                return;
            }
            cmd::MODE => {
                if let Some(mode) = self.snapshot.hardware.supported_performance_modes.get(a as usize).copied() {
                    self.submit(ControlChange::SetPerformanceMode { mode });
                    return;
                }
            }
            cmd::COOLER => {
                self.submit(ControlChange::SetCoolerBoost { enabled: a != 0 });
                return;
            }
            cmd::CHARGE => {
                if let Some(percent) = self.snapshot.hardware.supported_charge_limits.get(a as usize).copied() {
                    self.submit(ControlChange::SetChargeLimit { percent });
                }
                return;
            }
            cmd::REFRESH => {
                if let Some(hz) = self.snapshot.hardware.supported_refresh_rates.get(a as usize).copied() {
                    self.submit(ControlChange::SetDisplayRefreshRate { hz });
                }
                return;
            }
            cmd::BRIGHTNESS => {
                self.submit(ControlChange::SetDisplayBrightness { percent: a.clamp(0, 100) as u8 });
                return;
            }
            cmd::OPEN_SETTINGS => {
                dwm::open_power_settings();
                return;
            }
            cmd::RECONNECT => {
                self.transient(4, "正在重新连接", "正在连接后台服务…".into());
                self.ipc = None;
                self.connected = false;
                self.subscriptions = SubscriptionPlan::default();
                self.pending_control = None;
                self.pending_fan_reset = None;
                schedule_connect(self.ui.clone(), 0);
                return;
            }
            cmd::TOAST_DISMISS => {
                self.dismiss_toast();
                return;
            }
            cmd::MONITOR_PAUSE => {
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    state.set_monitor_paused(!state.get_monitor_paused());
                }
                self.sync_subscriptions();
                return;
            }
            cmd::MONITOR_WINDOW => {
                if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    state.set_monitor_window(a.clamp(1, 15));
                    view::apply_history(&state, &self.history);
                }
                return;
            }
            cmd::GPU_TELEMETRY => {
                let next = if let Some(ui) = self.ui.upgrade() {
                    let state = ui.global::<AppState>();
                    let v = !state.get_gpu_telemetry();
                    state.set_gpu_telemetry(v);
                    v
                } else {
                    return;
                };
                self.sync_subscriptions();
                self.transient(
                    4,
                    if next { "已开启独立显卡实时监控" } else { "已关闭独立显卡按需监控" },
                    if next {
                        "在总览/性能/监控页显示 GPU 功耗、频率与显存；离开监控页或关闭窗口后自动卸载 NVML。".into()
                    } else {
                        "独显直连模式下仍自动采集；混合显卡模式下不额外唤醒独显。".into()
                    },
                );
                return;
            }
            cmd::OSD_ENABLE => {
                self.update_config(|config| config.osd.enabled = a != 0);
                return;
            }
            cmd::OSD_DURATION => {
                self.update_config(|config| config.osd.duration_ms = a.clamp(800, 5000) as u16);
                return;
            }
            cmd::ENGINE => { self.update_config(|config| config.automation.enabled = a != 0); return; }
            cmd::THEME => {
                let target = match a {
                    1 => msilt_core::Theme::Dark,
                    2 => msilt_core::Theme::Light,
                    _ => msilt_core::Theme::System,
                };
                self.theme_override = match target {
                    msilt_core::Theme::System => None,
                    msilt_core::Theme::Dark => Some(true),
                    msilt_core::Theme::Light => Some(false),
                };
                self.dark = match target {
                    msilt_core::Theme::Dark => true,
                    msilt_core::Theme::Light => false,
                    msilt_core::Theme::System => dwm::registry_prefers_dark().unwrap_or(true),
                };
                if let Some(ui) = self.ui.upgrade() {
                    let theme = ui.global::<Theme>();
                    theme.set_dark(self.dark);
                    theme.invoke_apply();
                    if let Some(hwnd) = dwm::hwnd_of(ui.window()) {
                        dwm::retheme(hwnd, self.dark);
                    }
                }
                if self.demo {
                    if let Some((_, config)) = self.config.as_mut() {
                        config.theme = target;
                    }
                } else {
                    self.update_config(|config| config.theme = target);
                    return;
                }
            }
            cmd::STARTUP => {
                let enabled = a != 0;
                if self.demo {
                    self.startup.enabled = enabled;
                    self.transient(4, "演示模式", format!("开机自启预览已切换为{}。", if enabled { "开启" } else { "关闭" }));
                } else {
                    self.oem_busy = true;
                    self.pending_tools_notice = Some(if enabled { "已开启 MSI-Toolkit 开机自启" } else { "已关闭 MSI-Toolkit 开机自启" });
                    self.send_simple(IpcCommand::SetStartup { enabled });
                }
            }
            cmd::OEM_SCOPE => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.global::<AppState>().set_oem_scope(a.clamp(0, 3));
                }
                return;
            }
            cmd::OEM_DISABLE_AUTO | cmd::OEM_STOP_NOW | cmd::OEM_DISABLE_AND_STOP | cmd::OEM_RESTORE => {
                let scope = scope_from(a);
                let (action, notice) = match kind {
                    cmd::OEM_DISABLE_AUTO => (OemAction::DisableAutoStart { scope }, "已关闭所选 MSI 官方软件的开机自启（已保存可逆备份）"),
                    cmd::OEM_STOP_NOW => (OemAction::StopNow { scope }, "已停止所选 MSI 官方软件后台服务与进程"),
                    cmd::OEM_DISABLE_AND_STOP => (OemAction::DisableAndStop { scope }, "已禁启并停止所选 MSI 官方软件，底层驱动保持完好"),
                    _ => (OemAction::RestoreBackup {}, "已从可逆备份恢复 MSI 官方软件原始启动状态"),
                };
                if self.demo {
                    self.transient(4, "演示模式", "演示模式下不会改动本机 MSI 软件。".into());
                } else {
                    self.oem_busy = true;
                    self.pending_tools_notice = Some(notice);
                    self.send_simple(IpcCommand::ManageOem { action });
                }
            }
            cmd::OEM_UNINSTALL_ASK => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.global::<AppState>().set_oem_confirm_uninstall(a);
                }
                return;
            }
            cmd::OEM_UNINSTALL_CONFIRM => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.global::<AppState>().set_oem_confirm_uninstall(-1);
                }
                let Some(package) = package_from(a) else { return; };
                if self.demo {
                    self.transient(4, "演示模式", "演示模式下不会卸载本机软件。".into());
                } else {
                    self.oem_busy = true;
                    self.pending_tools_notice = Some("卸载已完成，底层硬件驱动保持完好");
                    self.transient(4, "正在卸载", "正在卸载所选 MSI 软件，底层硬件驱动将保持完好。".into());
                    self.send_simple(IpcCommand::ManageOem {
                        action: OemAction::UninstallPackage { package },
                    });
                }
            }
            cmd::OEM_REFRESH => {
                if !self.demo {
                    self.oem_busy = true;
                    self.send_simple(IpcCommand::GetSystemTools {});
                } else {
                    self.transient(4, "已刷新", String::new());
                }
            }
            cmd::RULE_TOGGLE => {
                let Some(rule) = self.auto_rules.get_mut(a as usize) else { return; };
                let enabled = b != 0;
                if self.demo {
                    rule.enabled = enabled;
                    rule.diagnostic = if enabled { "已启用（演示）" } else { "已禁用" }.into();
                } else {
                    let id = rule.id.clone();
                    self.send_simple(IpcCommand::SetAutomationRuleEnabled { id, enabled });
                }
            }
            cmd::RULE_ADD_PRESET => {
                let Some(preset) = preset_from(a) else { return; };
                if self.demo {
                    let (id, name, trigger, actions) = demo_preset_meta(preset);
                    if !self.auto_rules.iter().any(|r| r.id == id) {
                        self.auto_rules.push(AutomationRuleView {
                            id: id.into(),
                            name: name.into(),
                            enabled: true,
                            priority: 500,
                            trigger: trigger.into(),
                            actions: actions.into(),
                            diagnostic: "已添加到演示列表".into(),
                            active: false,
                        });
                        self.transient(3, "已添加自动化规则", name.into());
                    }
                } else {
                    self.pending_auto_toast = Some("已添加自动化规则");
                    self.send_simple(IpcCommand::AddAutomationPreset { preset });
                }
            }
            cmd::RULE_DELETE => {
                let Some(rule) = self.auto_rules.get(a as usize) else { return; };
                if self.demo {
                    self.auto_rules.remove(a as usize);
                    self.transient(3, "已删除自动化规则", String::new());
                } else {
                    let id = rule.id.clone();
                    self.pending_auto_toast = Some("已删除自动化规则");
                    self.send_simple(IpcCommand::DeleteAutomationRule { id });
                }
            }
            cmd::DRY_RUN => {
                if self.demo {
                    if let Some(ui) = self.ui.upgrade() {
                        ui.global::<AppState>().set_dry_run_result("测试完成：当前已接电源，命中 1 条规则，无冲突。".into());
                    }
                    self.transient(3, "模拟测试完成", "当前规则配置正常，无冲突。".into());
                } else {
                    self.pending_auto_toast = Some("模拟测试完成");
                    self.send_simple(IpcCommand::DryRunAutomation {});
                }
            }
            cmd::RELEASE_OVERRIDES => {
                if self.demo {
                    self.snapshot.manual_overrides.clear();
                    self.transient(3, "已恢复自动切换", String::new());
                } else if !self.snapshot.manual_overrides.is_empty() {
                    self.pending_release_toast = true;
                    self.pending_releases = self.snapshot.manual_overrides.clone();
                    if let Some(target) = self.pending_releases.pop() {
                        let expected_revision = self.snapshot.revision;
                        self.send_simple(IpcCommand::ReleaseManualOverride { expected_revision, target });
                    }
                }
            }
            cmd::TEST_OSD => {
                if self.demo {
                    self.transient(4, "演示模式", "请连接后台服务以预览屏幕悬浮提示。".into());
                } else {
                    self.send_simple(IpcCommand::TestOsd {});
                }
            }
            cmd::UPDATE_CHECK => {
                self.start_update_check(false);
                return;
            }
            cmd::UPDATE_INSTALL => {
                self.start_update_install();
                return;
            }
            cmd::UPDATE_OPEN_PAGE => {
                let url = self
                    .update_release
                    .as_ref()
                    .map(|r| r.html_url.as_str())
                    .unwrap_or(updater::RELEASES_PAGE_URL);
                updater::open_release_page(url);
                return;
            }
            cmd::UPDATE_AUTO_CHECK => {
                let enabled = a != 0;
                if self.demo {
                    if let Some((_, config)) = self.config.as_mut() {
                        config.updates.auto_check = enabled;
                    }
                } else {
                    self.update_config(|config| config.updates.auto_check = enabled);
                    return;
                }
            }
            cmd::OPEN_CONFIG_DIR => {
                if let Err(err) = updater::open_config_dir() {
                    self.transient(1, "无法打开配置目录", err);
                }
            }
            cmd::LAUNCH_UNINSTALL => {
                if self.demo {
                    self.transient(4, "演示模式", "演示模式下不会启动卸载程序。".into());
                } else if let Err(err) = updater::launch_uninstaller() {
                    self.transient(1, "无法启动卸载程序", err);
                }
            }
            cmd::EXPORT => {
                self.transient(4, "诊断摘要", self.report.summary());
                return;
            }
            cmd::STATUS_PILL => {
                if self.demo {
                    return;
                }
                if !self.connected {
                    self.on_command(cmd::BANNER, 0, 0);
                } else if self.snapshot.status == msilt_core::DaemonStatus::Degraded
                    || self.snapshot.ec_write_status == msilt_core::EcWriteStatus::Unavailable
                {
                    self.transient(4, "正在重新检测硬件", "正在向后台请求重新读取硬件接口…".into());
                    self.send_simple(IpcCommand::GetSnapshot {});
                } else if let Some(ui) = self.ui.upgrade() {
                    ui.global::<AppState>().set_page(8);
                    self.push_system_metrics();
                    self.sync_subscriptions();
                }
                return;
            }
            cmd::BANNER => {
                if !self.connected && !self.demo {
                    self.app_installed = updater::is_installed();
                    if self.app_installed {
                        match updater::start_installed_daemon() {
                            Ok(()) => {
                                self.transient(4, "正在启动服务", "正在建立连接…".into());
                                self.ipc = None;
                                self.connected = false;
                                self.subscriptions = SubscriptionPlan::default();
                                self.pending_control = None;
                                self.pending_fan_reset = None;
                                schedule_connect(self.ui.clone(), 1);
                            }
                            Err(err) => {
                                self.transient(1, "启动服务失败", err);
                            }
                        }
                        self.push_all();
                    } else {
                        self.on_command(cmd::RECONNECT, 0, 0);
                    }
                } else if self.connected
                    && self.snapshot.ec_write_status == msilt_core::EcWriteStatus::Unavailable
                {
                    self.transient(4, "正在重新检测硬件", "正在向后台请求重新读取硬件接口…".into());
                    self.send_simple(IpcCommand::GetSnapshot {});
                } else if let Some(ui) = self.ui.upgrade() {
                    ui.global::<AppState>().set_page(8);
                    self.push_system_metrics();
                    self.sync_subscriptions();
                }
                return;
            }
            _ => return,
        }
        self.push_all();
    }

    fn start_update_check(&mut self, silent: bool) {
        if self.update_state == 1 || self.update_state == 4 {
            return;
        }
        if self.demo {
            let current = env!("CARGO_PKG_VERSION");
            self.update_state = 2;
            self.update_status_text = format!("当前 v{current} · 演示模式不访问网络");
            self.transient(4, "演示模式", format!("当前版本 v{current}（演示模式下不连接 GitHub）。"));
            self.push_all();
            return;
        }
        self.update_state = 1;
        if !silent {
            self.update_status_text = format!("当前 v{} · 正在检查 GitHub Releases…", env!("CARGO_PKG_VERSION"));
        }
        self.push_all();

        let current = env!("CARGO_PKG_VERSION").to_string();
        std::thread::spawn(move || {
            let outcome = updater::check_latest(&current);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|app| match &outcome {
                    updater::CheckOutcome::Available(info) => {
                        app.update_state = 3;
                        app.update_status_text = if info.notes_summary.is_empty() {
                            format!("当前 v{current} → 发现新版本 {}", info.tag)
                        } else {
                            format!("v{current} → {} · {}", info.tag, info.notes_summary)
                        };
                        app.update_release = Some(info.clone());
                        if !silent {
                            app.transient(
                                4,
                                "发现新版本",
                                format!("MSI-Toolkit {} 已发布，点击「立即更新」校验并一键升级。", info.tag),
                            );
                        }
                        app.push_all();
                    }
                    updater::CheckOutcome::UpToDate { latest, .. } => {
                        app.update_state = 2;
                        app.update_release = None;
                        app.update_status_text = format!("当前 v{current} · 已是最新（v{latest}）");
                        if !silent {
                            app.transient(3, "已是最新版本", format!("当前 MSI-Toolkit v{current} 已是最新发行版。"));
                        }
                        app.push_all();
                    }
                    updater::CheckOutcome::NoReleaseYet { .. } => {
                        app.update_state = 2;
                        app.update_release = None;
                        app.update_status_text = format!("当前 v{current} · 远端尚未发布新版本");
                        if !silent {
                            app.transient(4, "暂无更新", "GitHub 仓库尚未发布更新版本。".into());
                        }
                        app.push_all();
                    }
                    updater::CheckOutcome::Failed(reason) => {
                        app.update_state = if silent { 0 } else { 5 };
                        app.update_status_text = if silent {
                            format!("当前 v{current} · GitHub Releases")
                        } else {
                            format!("检查失败：{reason}")
                        };
                        if !silent {
                            app.transient(1, "检查更新失败", reason.clone());
                        }
                        app.push_all();
                    }
                });
            });
        });
    }

    fn start_update_install(&mut self) {
        if self.demo || self.update_state == 4 {
            return;
        }
        let Some(info) = self.update_release.clone() else {
            self.start_update_check(false);
            return;
        };
        self.update_state = 4;
        self.update_status_text = format!("正在下载 {} 并校验 SHA-256…", info.tag);
        self.transient(4, "开始下载更新", format!("正在下载 {} 安装包并验证完整性…", info.tag));
        self.push_all();

        std::thread::spawn(move || {
            let outcome = updater::download_and_launch_update(&info, |stage_text| {
                let text = stage_text.to_string();
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|app| {
                        if app.update_state == 4 {
                            app.update_status_text = text.clone();
                            app.push_all();
                        }
                    });
                });
            });
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|app| match &outcome {
                    updater::InstallOutcome::Launched { tag } => {
                        app.update_state = 4;
                        app.update_status_text = format!("{tag} 校验通过 · 已启动升级安装程序");
                        app.transient(
                            3,
                            "校验通过，正在升级",
                            format!("请在弹出的管理员授权窗口确认，安装程序将自动替换并重启至 {tag}。"),
                        );
                        app.push_all();
                    }
                    updater::InstallOutcome::Failed(reason) => {
                        app.update_state = 3;
                        app.update_status_text = format!("更新失败：{reason}");
                        app.transient(2, "自动更新失败", reason.clone());
                        app.push_all();
                    }
                });
            });
        });
    }

    fn send_simple(&mut self, command: IpcCommand) {
        if !self.connected {
            self.oem_busy = false;
            self.pending_tools_notice = None;
            self.transient(2, "后台服务未连接", "请先启动或重新连接后台服务。".into());
            return;
        }
        let Some(ipc) = self.ipc.as_ref() else {
            self.oem_busy = false;
            self.pending_tools_notice = None;
            return;
        };
        if let Err(error) = ipc.send(command) {
            self.oem_busy = false;
            self.pending_tools_notice = None;
            self.on_disconnect(format!("发送失败：{error}"));
        }
    }

    fn update_config(&mut self, edit: impl FnOnce(&mut msilt_core::AppConfig)) {
        if self.demo || self.endpoint.diagnostic || self.config_pending.is_some() { return; }
        let Some((revision, mut config)) = self.config else { return; };
        let previous = config;
        edit(&mut config);
        if previous == config || config.validate().is_err() { return; }
        if let Some(ipc) = self.ipc.as_ref() {
            match ipc.send(IpcCommand::SetConfig { expected_revision: revision, config }) {
                Ok(id) => self.config_pending = Some(id),
                Err(error) => self.on_disconnect(error.to_string()),
            }
        }
        self.push_all();
    }

    fn on_command_text(&mut self, kind: i32, value: SharedString) {
        if (cmd::ASSOC_EXPAND..=cmd::ASSOC_BROWSE).contains(&kind) {
            self.on_file_assoc_text(kind, value.as_str());
            self.push_file_assoc();
            return;
        }
        if kind == cmd::COLOR {
            let profile = value.to_string();
            if profile == "—" || profile.is_empty() {
                return;
            }
            self.submit(ControlChange::SetColorProfile { profile_id: profile });
            return;
        } else if kind == cmd::ZONE_COLOR {
            if let Some(rgb) = editor::parse_hex_rgb(value.as_str()) {
                self.zones.paint(rgb);
                if let Some(ui) = self.ui.upgrade() {
                    view::apply_zones(&ui.global::<AppState>(), &self.zones, self.dark);
                }
            } else {
                self.transient(1, "颜色格式无效", "请输入 6 位十六进制颜色，例如 #38BDF8。".into());
            }
            return;
        }
        self.push_all();
    }

    fn on_curve_edit(&mut self, channel: i32, index: i32, duty: i32) {
        let channel = channel.clamp(0, 1) as usize;
        if index < 0 || index as usize >= FAN_POINT_COUNT {
            return;
        }
        let changed = self.curves[channel].set_duty(index as usize, duty);
        if changed {
            self.curves[channel].clear_hint();
        }
        if let Some(ui) = self.ui.upgrade() {
            let state = ui.global::<AppState>();
            state.set_curve_channel(channel as i32);
            view::apply_curves(&state, &self.curves);
            view::apply_curve_flags(&state, &self.curves, channel);
        }
    }

    fn on_zone_edit(&mut self, index: i32, additive: bool) {
        if index < 0 || index as usize >= KEYBOARD_ZONE_COUNT {
            return;
        }
        self.zones.toggle(index as usize, additive);
        if let Some(ui) = self.ui.upgrade() {
            view::apply_zones(&ui.global::<AppState>(), &self.zones, self.dark);
        }
    }

    fn on_zone_hsv(&mut self, h: f32, s: f32, v: f32) {
        self.zones.paint_hsv(h, s, v);
        if let Some(ui) = self.ui.upgrade() {
            view::apply_zones(&ui.global::<AppState>(), &self.zones, self.dark);
        }
    }

    fn on_response(&mut self, id: u64, reply: IpcResult) {
        let assoc_action_completed = self.assoc_action_pending == Some(id);
        if assoc_action_completed { self.assoc_action_pending = None; }
        if self.assoc_state_pending == Some(id) { self.assoc_state_pending = None; }
        if matches!(&reply, IpcResult::Error { .. })
            && self.assoc_candidate_pending.as_ref().is_some_and(|(pending, _)| *pending == id) {
            self.assoc_candidate_pending = None;
        }
        let completed_change = if self.pending_control.as_ref().is_some_and(|(pending, _)| *pending == id) {
            self.pending_control.take().map(|(_, change)| change)
        } else {
            None
        };
        let completed_fan_reset = if self.pending_fan_reset == Some(id) {
            self.pending_fan_reset = None;
            true
        } else {
            false
        };
        let control = completed_change.is_some() || completed_fan_reset;
        if self.config_pending == Some(id) { self.config_pending = None; }
        match reply {
            IpcResult::Ok { reply } => match reply {
                IpcReply::Hello { snapshot, version } => {
                    if version != msilt_core::IPC_VERSION {
                        self.on_disconnect("版本不兼容，请重启或重新安装".into());
                        return;
                    }
                    // Revision belongs to a daemon generation, not the lifetime of the UI.
                    self.snapshot = snapshot;
                    self.curves = curves_from(&self.snapshot);
                    self.zones.sync_mode(
                        self.snapshot.hardware.keyboard_effect,
                        self.snapshot.hardware.keyboard_speed,
                    );
                    self.sync_gpu_oc_from_snapshot(true);
                    self.history = History::default();
                    self.connected = true;
                    self.connecting = false;
                    self.sync_subscriptions();
                    if let Some(ipc) = self.ipc.as_ref() {
                        let _ = ipc.send(IpcCommand::GetConfig {});
                        let _ = ipc.send(IpcCommand::GetSystemTools {});
                        let _ = ipc.send(IpcCommand::GetAutomationRules {});
                    }
                    if self.file_assoc.is_none() { self.request_file_assoc(); }
                }
                IpcReply::Subscriptions { snapshot, topics } => {
                    if !self.subscriptions.acknowledge(topics) {
                        self.on_disconnect("连接状态异常，请重新连接".into());
                        return;
                    }
                    self.apply_snapshot(snapshot);
                    self.sync_subscriptions();
                }
                IpcReply::Snapshot { snapshot } | IpcReply::Applied { snapshot } => {
                    if completed_fan_reset {
                        self.curves = curves_from(&snapshot);
                    } else if control {
                        match &completed_change {
                            Some(ControlChange::SetFanCurve { channel: FanChannel::Cpu, .. }) => {
                                self.curves[0] = curves_from(&snapshot)[0].clone();
                            }
                            Some(ControlChange::SetFanCurve { channel: FanChannel::Gpu, .. }) => {
                                self.curves[1] = curves_from(&snapshot)[1].clone();
                            }
                            _ => {
                                self.curves = curves_from(&snapshot);
                            }
                        }
                    }
                    self.apply_snapshot(snapshot);
                    if completed_fan_reset {
                        let detail = self
                            .snapshot
                            .hardware
                            .performance_mode
                            .map(|mode| format!("「{}」将由主板自动调节风扇转速。", view::mode_name(mode)))
                            .unwrap_or_default();
                        self.transient(3, "已恢复自动风扇策略", detail);
                    } else {
                        match completed_change {
                            Some(ControlChange::SetFanCurve { channel, .. }) => {
                                if !self.pending_fan_curves.is_empty() {
                                    let (next_ch, next_curve) = self.pending_fan_curves.remove(0);
                                    self.submit(ControlChange::SetFanCurve {
                                        channel: next_ch,
                                        curve: next_curve,
                                    });
                                } else {
                                    let was_batch = std::mem::take(&mut self.pending_fan_batch);
                                    let label = if was_batch {
                                        "自定义风扇曲线已生效"
                                    } else {
                                        match channel {
                                            FanChannel::Cpu => "CPU 风扇曲线已生效",
                                            FanChannel::Gpu => "GPU 风扇曲线已生效",
                                        }
                                    };
                                    let detail = self
                                        .snapshot
                                        .hardware
                                        .performance_mode
                                        .map(|mode| format!("已为「{}」启用并记忆自定义曲线，切换模式时自动套用。", view::mode_name(mode)))
                                        .unwrap_or_default();
                                    self.transient(3, label, detail);
                                }
                            }
                            Some(ControlChange::SetPerformanceMode { mode }) => {
                                if self.snapshot.hardware.fan_mode == Some(msilt_core::FanMode::Advanced)
                                    && self.snapshot.custom_fan_modes.contains(&mode)
                                {
                                    self.transient(
                                        3,
                                        "已切换性能模式",
                                        format!("已自动套用「{}」记忆的自定义风扇曲线。", view::mode_name(mode)),
                                    );
                                }
                            }
                            Some(ControlChange::SetKeyboardLighting { .. }) => {
                                if let Some(ui) = self.ui.upgrade() {
                                    ui.global::<AppState>().set_keyboard_submit("已应用".into());
                                }
                                self.transient(3, "键盘灯效已应用", String::new());
                            }
                            Some(ControlChange::SetGpuClockOffset { core_mhz, mem_mhz }) => {
                                self.sync_gpu_oc_from_snapshot(true);
                                if core_mhz == 0 && mem_mhz == 0 {
                                    self.transient(3, "已重置显卡频率偏移", "核心与显存偏移已恢复默认 0 MHz。".into());
                                } else {
                                    let boot = self.config.map_or(true, |(_, c)| c.restore_gpu_offset_on_boot);
                                    let suffix = if boot { "已记忆，开机插电后自动恢复" } else { "仅本次开机生效" };
                                    self.transient(
                                        3,
                                        "显卡频率偏移已生效",
                                        format!("核心 +{core_mhz} MHz · 显存 +{mem_mhz} MHz（{suffix}）。"),
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(next_target) = self.pending_releases.pop() {
                        let expected_revision = self.snapshot.revision;
                        self.send_simple(IpcCommand::ReleaseManualOverride {
                            expected_revision,
                            target: next_target,
                        });
                    } else if self.pending_release_toast {
                        self.pending_release_toast = false;
                        self.transient(3, "已恢复自动切换", String::new());
                    }
                }
                IpcReply::Config { config, revision } => {
                    self.config = Some((revision, config));
                    if self.theme_override.is_none() {
                        self.dark = match config.theme {
                            msilt_core::Theme::Light => false,
                            msilt_core::Theme::Dark => true,
                            msilt_core::Theme::System => dwm::registry_prefers_dark().unwrap_or(self.dark),
                        };
                        if let Some(ui) = self.ui.upgrade() {
                            let theme = ui.global::<Theme>();
                            theme.set_dark(self.dark);
                            theme.invoke_apply();
                            if let Some(hwnd) = dwm::hwnd_of(ui.window()) { dwm::retheme(hwnd, self.dark); }
                        }
                    }
                    if !self.demo && !self.headless && !self.endpoint.diagnostic {
                        if config.updates.auto_check && !self.startup_update_checked {
                            self.startup_update_checked = true;
                            let weak_update = self.ui.clone();
                            Timer::single_shot(Duration::from_millis(1_800), move || {
                                if weak_update.upgrade().is_some() {
                                    with_app(|app| app.start_update_check(true));
                                }
                            });
                        }
                    }
                }
                IpcReply::SystemTools { startup, oem } => {
                    self.oem_busy = false;
                    self.startup = startup;
                    self.oem = oem;
                    if let Some(ui) = self.ui.upgrade() {
                        ui.global::<AppState>().set_oem_confirm_uninstall(-1);
                    }
                    if let Some(msg) = self.pending_tools_notice.take() {
                        self.transient(3, "操作完成", msg.into());
                        if let Some(ipc) = self.ipc.as_ref() {
                            let _ = ipc.send(IpcCommand::GetSnapshot {});
                        }
                    }
                }
                IpcReply::AutomationRules { rules, summary } => {
                    self.auto_rules = rules;
                    self.auto_summary = summary.clone();
                    if let Some(ui) = self.ui.upgrade() {
                        ui.global::<AppState>().set_dry_run_result(summary.clone().into());
                    }
                    if let Some(title) = self.pending_auto_toast.take() {
                        let detail = if title == "模拟测试完成" { summary } else { String::new() };
                        self.transient(3, title, detail);
                    }
                }
                IpcReply::OsdShown {} => {
                    self.transient(3, "悬浮提示已显示", "已在屏幕右下角预览效果。".into());
                }
                IpcReply::FileAssocState { state } => {
                    if assoc_action_completed {
                        self.transient(4, "默认应用保护", if state.summary.is_empty() { "设置已更新".into() } else { state.summary.clone() });
                    }
                    self.file_assoc = Some(state);
                }
                IpcReply::FileAssocCandidates { ext, candidates } => {
                    if self.assoc_candidate_pending.as_ref().is_some_and(|(pending, expected)| *pending == id && *expected == ext) {
                        self.assoc_candidate_pending = None;
                        if self.ui.upgrade().is_some_and(|ui| ui.global::<AppState>().get_assoc_expanded_ext().as_str() == ext) {
                            self.assoc_candidates = candidates;
                        }
                    }
                }
            },
            IpcResult::Error { error } => {
                self.oem_busy = false;
                self.pending_fan_curves.clear();
                self.pending_fan_batch = false;
                self.pending_tools_notice = None;
                self.pending_auto_toast = None;
                self.pending_release_toast = false;
                self.pending_releases.clear();
                self.transient(2, "操作未生效", error_code_text(error.code));
            }
        }
    }
}

fn scope_from(index: i32) -> OemScope {
    match index {
        1 => OemScope::Core,
        2 => OemScope::Lighting,
        3 => OemScope::TrueColor,
        _ => OemScope::All,
    }
}

fn package_from(index: i32) -> Option<OemPackageId> {
    match index {
        0 => Some(OemPackageId::MsiCenterUwp),
        1 => Some(OemPackageId::MsiCenterSdk),
        2 => Some(OemPackageId::MsiTrueColor),
        _ => None,
    }
}

fn preset_from(index: i32) -> Option<AutomationPreset> {
    match index {
        0 => Some(AutomationPreset::BatterySilent60Hz),
        1 => Some(AutomationPreset::AcBalanced240Hz),
        2 => Some(AutomationPreset::LowBatterySuperSave),
        3 => Some(AutomationPreset::LockScreenDarkKeyboard),
        _ => None,
    }
}

fn demo_preset_meta(preset: AutomationPreset) -> (&'static str, &'static str, &'static str, &'static str) {
    match preset {
        AutomationPreset::BatterySilent60Hz => ("battery-silent-60hz", "拔电切静音与 60Hz", "电源切换 · 使用电池", "静音模式 + 60 Hz 刷新率"),
        AutomationPreset::AcBalanced240Hz => ("ac-balanced-240hz", "插电恢复平衡与 240Hz", "电源切换 · 交流电", "平衡模式 + 240 Hz 刷新率"),
        AutomationPreset::LowBatterySuperSave => ("low-battery-supersave", "低电量自动超级省电", "电量 ≤ 20%（迟滞 3%）", "超级省电 + 亮度 35%"),
        AutomationPreset::LockScreenDarkKeyboard => ("lock-dark-keyboard", "锁屏自动熄灭键盘灯", "会话锁屏", "24 区键盘灯全黑"),
    }
}

fn error_code_text(code: msilt_core::ErrorCode) -> String {
    use msilt_core::ErrorCode as E;
    let text = match code {
        E::InvalidRequest => "请求格式有误",
        E::IncompatibleVersion => "程序与后台服务版本不一致，请更新或重启",
        E::AccessDenied => "当前账户权限不足",
        E::NotReady => "后台服务正在初始化，请稍后再试",
        E::Unsupported => "当前设备不支持此项设置",
        E::ReadOnlyFirmware => "当前机型暂不支持该项硬件调节",
        E::DeniedWrite => "该操作受硬件安全策略保护",
        E::WriteNotAllowed => "当前为仅查看模式，无法修改",
        E::ValidationFailed => "设置值超出允许范围",
        E::RevisionConflict => "硬件状态刚有变化，请再试一次",
        E::RequestExpired => "等待超时，请重试",
        E::ConflictDetected => "被其他软件占用或状态冲突",
        E::Busy => "后台正在处理上一项操作，请稍候",
        E::TimedOut => "硬件响应超时，请确认当前状态",
        E::BackendUnavailable => "硬件接口暂不可用",
        E::WriteFailed => "设置未能写入硬件",
        E::VerificationFailed => "硬件未确认生效，请重试",
        E::RollbackFailed | E::RecoveryRequired => "为保护硬件已暂停控制，请重启服务或重启电脑",
        E::Internal => "后台服务出现内部异常",
    };
    text.to_string()
}

// ── event plumbing ──────────────────────────────────────────────────────────

fn process_inbox() {
    let items: Vec<Incoming> = APP.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(app) = guard.as_mut() else {
            return Vec::new();
        };
        app.ipc.as_ref().map(IpcClient::drain).unwrap_or_default()
    });
    if items.is_empty() {
        return;
    }
    let Some(mut app) = take_app() else {
        return;
    };
    let mut needs_full_push = false;
    for item in items {
        match item {
            Incoming::Message(IpcMessage::Event(event)) => match event {
                IpcEvent::StateChanged { snapshot } => {
                    app.apply_snapshot(snapshot);
                    needs_full_push = true;
                }
                // 1 Hz telemetry updates ONLY scalar readouts + active trend chart (never full model rebuild).
                IpcEvent::TelemetryTick { sample } => app.apply_telemetry(&sample),
                IpcEvent::BatteryTick { sample } => app.apply_battery(&sample),
                IpcEvent::OsdNotify { .. } => {}
                IpcEvent::FileAssocChanged { state } => {
                    app.file_assoc = Some(state);
                    app.push_file_assoc();
                }
            },
            Incoming::Message(IpcMessage::Response(response)) => {
                app.on_response(response.id, response.result);
                needs_full_push = true;
            }
            Incoming::Message(IpcMessage::Request(_)) => {}
            Incoming::Lost(reason) => {
                app.on_disconnect(reason);
                needs_full_push = true;
            }
        }
    }
    if needs_full_push {
        app.push_all();
    }
    put_app(app);
}

fn schedule_connect(ui: slint::Weak<AppWindow>, attempt: u32) {
    let delay = match attempt {
        0 => 0,
        1 => 250,
        2 => 400,
        3 => 600,
        4 => 900,
        5 => 1_200,
        6 => 1_600,
        _ => 2_500,
    };
    let weak = ui.clone();
    Timer::single_shot(Duration::from_millis(delay), move || {
        if weak.upgrade().is_none() {
            return;
        }
        let waker: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(|| {
            let _ = slint::invoke_from_event_loop(process_inbox);
        });
        let endpoint = APP.with(|cell| cell.borrow().as_ref().map(|app| app.endpoint.clone()));
        let Some(endpoint) = endpoint else { return; };
        match IpcClient::connect(endpoint, waker) {
            Ok(client) => {
                let hello_sent = client.hello().is_ok();
                let mut slot = Some(client);
                with_app(|app| {
                    app.connected = false;
                    app.subscriptions = SubscriptionPlan::default();
                    app.ipc = slot.take();
                    if !hello_sent {
                        app.transient(2, "连接失败", "无法连接到后台服务。".into());
                    }
                    app.push_all();
                });
            }
            Err(_) => {
                let should_autostart = APP.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    guard.as_mut().is_some_and(|app| {
                        if !app.demo && app.app_installed && !app.auto_start_tried {
                            app.auto_start_tried = true;
                            true
                        } else {
                            false
                        }
                    })
                });
                if should_autostart {
                    let _ = updater::try_start_daemon_silently();
                }
                with_app(|app| {
                    app.connected = false;
                    if attempt >= 5 {
                        app.connecting = false;
                    }
                    app.push_all();
                });
                if attempt < 10 {
                    schedule_connect(ui, attempt + 1);
                }
            }
        }
    });
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn schedule_chrome(weak: slint::Weak<AppWindow>, dark: bool, attempt: u32) {
    let weak_inner = weak.clone();
    Timer::single_shot(Duration::from_millis(if attempt == 0 { 0 } else { 16 }), move || {
        let Some(ui) = weak_inner.upgrade() else {
            return;
        };
        let Some(hwnd) = dwm::hwnd_of(ui.window()) else {
            if attempt < 8 {
                schedule_chrome(weak.clone(), dark, attempt + 1);
            }
            return;
        };
        let report = dwm::apply_chrome(hwnd, dark);
        let scale = ui.window().scale_factor().max(1.0);
        let min_size = dwm::enforce_min_size(
            hwnd,
            (MIN_WINDOW.0 * scale) as i32,
            (MIN_WINDOW.1 * scale) as i32,
        );
        with_app(|app| {
            app.report = dwm::DwmReport { min_size, ..report };
            app.first_frame_ms = elapsed_ms();
            if let Some(ui) = app.ui.upgrade() {
                ui.global::<Theme>().set_mica(report.mica);
            }
            app.push_all();
        });
    });
}

fn run(options: Options) -> ExitCode {
    let demo = options.demo;
    let headless = if options.dump_png.is_some() {
        match dump::install() {
            Ok(window) => Some(window),
            Err(error) => { eprintln!("msilt-ui: {error}"); return ExitCode::FAILURE; }
        }
    } else { None };
    let ui = match AppWindow::new() {
        Ok(ui) => ui,
        Err(error) => {
            eprintln!("msilt-ui: 无法创建窗口：{error}");
            return ExitCode::FAILURE;
        }
    };

    // ── theme ───────────────────────────────────────────────────────────────
    let animations = headless.is_none() && dwm::client_area_animations();
    let dark = options.dark.unwrap_or_else(|| dwm::registry_prefers_dark().unwrap_or(true));
    {
        let theme = ui.global::<Theme>();
        if headless.is_none() {
            if let Some(((dr, dg, db), (lr, lg, lb))) = dwm::system_accent_pair() {
                theme.set_accent_dark(Color::from_rgb_u8(dr, dg, db));
                theme.set_accent_light(Color::from_rgb_u8(lr, lg, lb));
            }
        }
        theme.set_dark(dark);
        theme.set_reduced_motion(!animations);
        theme.set_mica(headless.is_none());
        theme.invoke_apply();
    }
    ui.window().set_size(slint::LogicalSize::new(options.width as f32, options.height as f32));

    // ── view model ──────────────────────────────────────────────────────────
    let snapshot = if demo { demo::snapshot() } else { SystemSnapshot::default() };
    let curves = curves_from(&snapshot);
    let mut zones = ZoneEditor::new(snapshot.hardware.keyboard_zones.as_ref());
    zones.sync_mode(snapshot.hardware.keyboard_effect, snapshot.hardware.keyboard_speed);
    let gpu_oc_draft = snapshot
        .hardware
        .gpu_clock_offset
        .map_or((0, 0), |o| (o.core_mhz, o.mem_mhz));
    let report = dwm::DwmReport { dark, animations, ..dwm::DwmReport::default() };

    let app = App {
        ui: ui.as_weak(),
        snapshot,
        curves,
        zones,
        gpu_oc_draft,
        gpu_oc_dirty: false,
        history: History::default(),
        demo,
        ipc: None,
        endpoint: options.endpoint,
        connected: false,
        dark,
        started: Instant::now(),
        report,
        toast_visible: false,
        toast_seq: 0,
        toast_notice: Notice { level: 4, title: String::new(), text: String::new(), action: String::new() },
        app_installed: !demo && updater::is_installed(),
        demo_tick: 0,
        subscriptions: SubscriptionPlan::default(),
        pending_control: None,
        pending_fan_reset: None,
        pending_fan_curves: Vec::new(),
        pending_fan_batch: false,
        config: demo.then_some((0, msilt_core::AppConfig::default())),
        config_pending: None,
        theme_override: options.dark,
        first_frame_ms: -1,
        startup: if demo { demo::startup_status() } else { StartupStatus::default() },
        oem: if demo { demo::oem_inventory() } else { OemInventory::default() },
        oem_busy: false,
        pending_tools_notice: None,
        pending_auto_toast: None,
        pending_release_toast: false,
        pending_releases: Vec::new(),
        auto_rules: if demo { demo::automation_rules() } else { Vec::new() },
        auto_summary: if demo { "演示规则 · 2 条已加载".into() } else { "正在读取规则…".into() },
        update_state: 0,
        update_status_text: format!("当前 v{} · GitHub Releases", env!("CARGO_PKG_VERSION")),
        update_release: None,
        startup_update_checked: false,
        auto_start_tried: false,
        connecting: !demo,
        headless: headless.is_some(),
        file_assoc: demo.then(demo::file_assoc_state),
        assoc_snapshot: if demo { demo::file_assoc_snapshot() } else { Vec::new() },
        assoc_candidates: Vec::new(),
        assoc_state_pending: None,
        assoc_action_pending: None,
        assoc_candidate_pending: None,
    };
    put_app(app);

    {
        let state = ui.global::<AppState>();
        state.set_ui_version(env!("CARGO_PKG_VERSION").into());
        state.set_daemon_version(env!("CARGO_PKG_VERSION").into());
        state.set_page(options.page);
        state.set_nav_collapsed(options.width < 1008);
        state.set_keyboard_conflict(false);
        state.set_keyboard_layout("24 区背光".into());
        state.set_automation_summary("正在读取规则…".into());
        state.set_monitor_window(5);
        state.set_osd_duration(1800);
    }
    with_app(|app| app.push_all());
    if demo {
        with_app(|app| {
            for tick in 0..180 {
                app.apply_telemetry(&demo::telemetry(tick, 1_800_000_000_000 + tick * 1000));
            }
        });
    }
    if let (Some(window), Some(path)) = (headless.as_ref(), options.dump_png.as_ref()) {
        let result = ui.show().map_err(|e| e.to_string())
            .and_then(|()| dump::render(window, options.width, options.height))
            .and_then(|pixels| dump::save(path, &pixels).map_err(|e| e.to_string()));
        take_app();
        return match result {
            Ok(()) => { println!("PNG {} ({}x{}, page {})", path.display(), options.width, options.height, options.page); ExitCode::SUCCESS }
            Err(error) => { eprintln!("msilt-ui: PNG 导出失败：{error}"); ExitCode::FAILURE }
        };
    }

    // ── callbacks ───────────────────────────────────────────────────────────
    {
        let state = ui.global::<AppState>();
        state.on_command(|kind, a, b| {
            with_app(|app| app.on_command(kind, a, b));
        });
        state.on_command_text(|kind, value| {
            let mut slot = Some(value.clone());
            with_app(|app| {
                if let Some(text) = slot.take() {
                    app.on_command_text(kind, text);
                }
            });
        });
        state.on_curve_edit(|channel, index, duty| {
            with_app(|app| app.on_curve_edit(channel, index, duty));
        });
        state.on_zone_edit(|index, additive| {
            with_app(|app| app.on_zone_edit(index, additive));
        });
        state.on_zone_hsv(|h, s, v| {
            with_app(|app| app.on_zone_hsv(h, s, v));
        });
        state.on_assoc_select(|ext, prog_id| {
            with_app(|app| app.select_file_assoc(ext.as_str(), prog_id.as_str()));
        });
    }

    let ticker = Timer::default();
    if demo { ticker.start(TimerMode::Repeated, Duration::from_secs(1), || {
        with_app(|app| {
            if let Some(ui) = app.ui.upgrade() {
                let state = ui.global::<AppState>();
                if !subscriptions::for_page(state.get_page(), state.get_monitor_paused(), state.get_gpu_telemetry()).telemetry { return; }
                app.demo_tick = app.demo_tick.wrapping_add(1);
                let sample = demo::telemetry(app.demo_tick, unix_now_ms());
                app.apply_telemetry(&sample);
            }
        });
    }); }

    // ── window lifecycle ────────────────────────────────────────────────────
    ui.window().on_close_requested(|| {
        APP.with(|cell| {
            if let Some(app) = cell.borrow_mut().as_mut() {
                if let Some(mut ipc) = app.ipc.take() {
                    ipc.shutdown();
                }
            }
        });
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });

    if ui.show().is_err() {
        eprintln!("msilt-ui: 无法显示窗口");
        return ExitCode::FAILURE;
    }
    schedule_chrome(ui.as_weak(), dark, 0);
    if !demo {
        schedule_connect(ui.as_weak(), 0);
    }

    let outcome = slint::run_event_loop();
    // Explicit teardown: drop the pipe and the view model so nothing survives.
    if let Some(mut app) = take_app() {
        if let Some(mut ipc) = app.ipc.take() {
            ipc.shutdown();
        }
    }
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("msilt-ui: 事件循环异常退出：{error}");
            ExitCode::FAILURE
        }
    }
}

// ── headless self-check ─────────────────────────────────────────────────────

fn check_layout() -> ExitCode {
    let mut failures: Vec<String> = Vec::new();
    let snapshot = demo::snapshot();

    // 1. both channels publish six strictly increasing knots with a valid floor
    for (name, state) in [
        ("cpu", snapshot.hardware.cpu_fan.as_ref()),
        ("gpu", snapshot.hardware.gpu_fan.as_ref()),
    ] {
        let Some(state) = state else {
            failures.push(format!("{name}: 风扇状态缺失"));
            continue;
        };
        if state.curve.points.len() != FAN_POINT_COUNT {
            failures.push(format!("{name}: 期望 {FAN_POINT_COUNT} 个节点"));
        }
        for pair in state.curve.points.windows(2) {
            if pair[0].temperature_c >= pair[1].temperature_c {
                failures.push(format!("{name}: 温度节点未严格递增"));
            }
            if pair[0].duty_percent > pair[1].duty_percent {
                failures.push(format!("{name}: 占空比递减"));
            }
        }
        if let Some(limits) = state.limits {
            if let Err(error) = state.curve.validate_with_limits(&limits) {
                failures.push(format!("{name}: 出厂曲线不满足 limits：{error}"));
            }
            if limits.floor.points[0].duty_percent != 0 {
                failures.push(format!("{name}: 锚点不是 0%"));
            }
        } else {
            failures.push(format!("{name}: 缺少 limits，画布会退化为只读"));
        }
    }

    // 2. editors clamp instead of producing an illegal curve
    let demo_curves = curves_from(&snapshot);
    for (index, channel) in [FanChannel::Cpu, FanChannel::Gpu].into_iter().enumerate() {
        if !demo_curves[index].is_editable() {
            failures.push(format!("{}: 演示快照应可编辑", view::channel_name(channel)));
        }
    }
    let mut editor = CurveEditor::new(FanChannel::Cpu, snapshot.hardware.cpu_fan.as_ref().unwrap());
    editor.set_duty(0, 40);
    if editor.knots()[0].duty_percent != 0 {
        failures.push("锚点未被锁定".into());
    }
    editor.set_duty(5, 0);
    if editor.knots()[5].duty_percent < editor.knots()[5].floor_percent {
        failures.push("安全下限未生效".into());
    }
    for kind in 0..3u8 {
        editor.preset(kind);
        if let Err(error) = editor.curve().validate_shape() {
            failures.push(format!("预设 {kind} 产生非法曲线：{error}"));
        }
    }

    // 3. keyboard model (multi-select left-click + exclusive right-click + effects)
    let mut zones = ZoneEditor::new(snapshot.hardware.keyboard_zones.as_ref());
    if zones.colors().len() != KEYBOARD_ZONE_COUNT {
        failures.push("键盘区数量不是 24".into());
    }
    if zones.selected_count() != 0 {
        failures.push("初始选区应为空（默认全键盘）".into());
    }
    zones.toggle(1, true);
    zones.toggle(12, true);
    if zones.selected_count() != 2 || !zones.selected()[1] || !zones.selected()[12] {
        failures.push("多选累加语义错误".into());
    }
    zones.select_all();
    if zones.selected_count() != KEYBOARD_ZONE_COUNT {
        failures.push("全选未覆盖 24 区".into());
    }
    zones.toggle(3, false);
    if zones.selected_count() != 1 || !zones.selected()[3] {
        failures.push("独占选择语义错误".into());
    }
    zones.set_effect(KeyboardEffect::Breathing);
    zones.set_speed(KeyboardSpeed::Fast);
    if zones.effect() != KeyboardEffect::Breathing || zones.speed() != KeyboardSpeed::Fast {
        failures.push("灯效模式/速度状态错误".into());
    }

    // 4. trend geometry
    let mut history = History::default();
    for tick in 0..8u64 {
        history.push(&demo::telemetry(tick, 1_000 + tick));
    }
    let path = view::series_path(&history.cpu, view::TREND_MAX_C);
    if !path.starts_with(" M") || !path.contains(" L") {
        failures.push(format!("趋势路径无效：{path}"));
    }

    // 5. banner + notice plumbing
    if view::notice(&snapshot, true, false, true).is_some() {
        failures.push("可写入快照不应产生 banner".into());
    }
    let assoc = demo::file_assoc_state();
    if view::file_assoc_rows(&assoc, 0).len() != msilt_core::BUILTIN_FILE_ASSOC_EXTENSIONS.len()
        || !assoc.entries.iter().any(|entry| entry.ext == ".jpg" && entry.hijack_suspect)
        || !assoc.entries.iter().any(|entry| entry.ext == ".pdf" && entry.ucpd_protected) {
        failures.push("默认应用保护：分类、劫持提示或 UCPD 演示数据缺失".into());
    }

    println!("MSI-Toolkit UI · 布局与交互自检");
    println!("  窗口            1120x720 逻辑像素（最小 820x580，支持半屏分屏与自适应缩放）");
    println!("  顶栏            40 px（与导航共用 Mica）· 状态胶囊 24 px");
    println!("  左导航          184 px（紧凑 48 px，<1008px 自动收起）· 无边框项高 36 px · 3x16 强调条");
    println!("  内容区          设置页居中 1000px · 工作区居中 1200px · 悬浮 Toast 零位移渐入渐出");
    println!("  控件体系        FluentButton · FluentSegmentBar 扁平滑块 · FluentToggle · SettingsExpander");
    println!("  字体            14/13/12 px（Segoe UI Variable）· 数值 Cascadia Mono");
    println!("  页面            9 个（总览/性能与风扇/显卡与显示/电池与电源/键盘灯效/自动化/监控与提示/默认应用保护/系统与工具）· Ctrl + 1–9");
    println!("  默认应用保护    8 类筛选 · 行内候选程序 · 守护/ACL 写锁 · 快照 · UCPD 监控");
    println!("  风扇节点        6 × 2 通道，单行 5 节点直输数值 + 步进微调栏，下限 {MAX_DUTY_REF}");
    println!("  键盘矩阵        1:1 实机 99 键 24 区等比键盘（上 11 + 下 13 区 / 多选 / 悬停预览 / 原生动态灯效）+ 2D HSV 色盘");
    println!("  渲染后端        纯 CPU 软件渲染（renderer-software + backend-winit，0 GPU 上下文）");

    if failures.is_empty() {
        println!("\n结果：通过（0 项失败）");
        ExitCode::SUCCESS
    } else {
        println!("\n结果：失败（{} 项）", failures.len());
        for failure in &failures {
            println!("  - {failure}");
        }
        ExitCode::FAILURE
    }
}

const MAX_DUTY_REF: &str = "150% 上限";

#[cfg(test)]
mod file_assoc_ui_tests {
    use super::*;
    use slint::Model;

    fn demo_app(ui: &AppWindow) -> App {
        let options = Options::parse(["--demo".into(), "--page".into(), "7".into()]).unwrap();
        let demo = true;
        let dark = true;
        let headless = Some(());
        let snapshot = demo::snapshot();
        let curves = curves_from(&snapshot);
        let zones = ZoneEditor::new(snapshot.hardware.keyboard_zones.as_ref());
        let gpu_oc_draft = (0, 0);
        let report = dwm::DwmReport::default();
        App {
            ui: ui.as_weak(),
            snapshot,
            curves,
            zones,
            gpu_oc_draft,
            gpu_oc_dirty: false,
            history: History::default(),
            demo,
            ipc: None,
            endpoint: options.endpoint,
            connected: false,
            dark,
            started: Instant::now(),
            report,
            toast_visible: false,
            toast_seq: 0,
            toast_notice: Notice { level: 4, title: String::new(), text: String::new(), action: String::new() },
            app_installed: !demo && updater::is_installed(),
            demo_tick: 0,
            subscriptions: SubscriptionPlan::default(),
            pending_control: None,
            pending_fan_reset: None,
            pending_fan_curves: Vec::new(),
            pending_fan_batch: false,
            config: demo.then_some((0, msilt_core::AppConfig::default())),
            config_pending: None,
            theme_override: options.dark,
            first_frame_ms: -1,
            startup: if demo { demo::startup_status() } else { StartupStatus::default() },
            oem: if demo { demo::oem_inventory() } else { OemInventory::default() },
            oem_busy: false,
            pending_tools_notice: None,
            pending_auto_toast: None,
            pending_release_toast: false,
            pending_releases: Vec::new(),
            auto_rules: if demo { demo::automation_rules() } else { Vec::new() },
            auto_summary: if demo { "演示规则 · 2 条已加载".into() } else { "正在读取规则…".into() },
            update_state: 0,
            update_status_text: format!("当前 v{} · GitHub Releases", env!("CARGO_PKG_VERSION")),
            update_release: None,
            startup_update_checked: false,
            auto_start_tried: false,
            connecting: !demo,
            headless: headless.is_some(),
            file_assoc: demo.then(demo::file_assoc_state),
            assoc_snapshot: if demo { demo::file_assoc_snapshot() } else { Vec::new() },
            assoc_candidates: Vec::new(),
            assoc_state_pending: None,
            assoc_action_pending: None,
            assoc_candidate_pending: None,
        }
    }

    #[test]
    fn file_assoc_ui_actions_stale_replies_and_narrow_rendering() {
        let window = dump::install().unwrap();
        let ui = AppWindow::new().unwrap();
        ui.global::<Theme>().set_reduced_motion(true);
        let mut app = demo_app(&ui);
        let state = ui.global::<AppState>();
        state.set_page(7);
        state.set_nav_collapsed(true);
        app.push_all();
        assert!(state.get_assoc_loaded() && state.get_assoc_guard_enabled());
        assert_eq!(state.get_assoc_rows().row_count(), msilt_core::BUILTIN_FILE_ASSOC_EXTENSIONS.len());
        for category in 0..8 {
            app.on_command(cmd::ASSOC_CATEGORY, category, 0);
            assert_eq!(state.get_assoc_category(), category);
            assert_eq!(state.get_assoc_rows().row_count(), view::file_assoc_rows(app.file_assoc.as_ref().unwrap(), category).len());
        }
        app.on_command(cmd::ASSOC_CATEGORY, 1, 0);
        app.on_command_text(cmd::ASSOC_EXPAND, ".jpg".into());
        assert_eq!(state.get_assoc_expanded_ext(), ".jpg");
        assert!(state.get_assoc_candidates().row_count() >= 4);
        app.select_file_assoc(".jpg", "AppX43hnxtbyyps62jhe9sqpdzxn1790zetc");
        assert!(app.file_assoc.as_ref().unwrap().entries[0].locked);
        assert!(!app.file_assoc.as_ref().unwrap().entries[0].hijack_suspect);
        app.on_command_text(cmd::ASSOC_LOCK, ".jpg".into());
        assert!(!app.file_assoc.as_ref().unwrap().entries[0].locked);
        app.on_command(cmd::ASSOC_LOCK_GROUP, 1, 0);
        assert!(app.file_assoc.as_ref().unwrap().entries.iter().filter(|e| e.category == FileAssocCategory::Images).all(|e| e.locked));
        app.on_command(cmd::ASSOC_GUARD, 0, 0);
        app.on_command(cmd::ASSOC_ACL, 0, 0);
        assert!(!state.get_assoc_guard_enabled() && !state.get_assoc_acl_enabled());
        app.on_command(cmd::ASSOC_GUARD, 1, 0);
        app.on_command(cmd::ASSOC_ACL, 1, 0);
        app.on_command_text(cmd::ASSOC_ADD, "PSD".into());
        app.on_command(cmd::ASSOC_CATEGORY, 7, 0);
        assert_eq!(state.get_assoc_rows().row_count(), 1);
        app.on_command_text(cmd::ASSOC_REMOVE, ".psd".into());
        assert_eq!(state.get_assoc_rows().row_count(), 0);
        app.on_command(cmd::ASSOC_CATEGORY, 1, 0);
        app.on_command_text(cmd::ASSOC_EXPAND, ".png".into());
        app.assoc_candidate_pending = Some((77, ".png".into()));
        let candidates = app.assoc_candidates.clone();
        app.on_response(76, IpcResult::Ok { reply: IpcReply::FileAssocCandidates { ext: ".jpg".into(), candidates: Vec::new() } });
        assert_eq!(app.assoc_candidates, candidates);
        assert_eq!(app.assoc_candidate_pending, Some((77, ".png".into())));
        app.on_response(77, IpcResult::Ok { reply: IpcReply::FileAssocCandidates { ext: ".png".into(), candidates: demo::file_assoc_candidates(".png") } });
        assert!(app.assoc_candidate_pending.is_none());
        app.assoc_action_pending = Some(78);
        let assoc = app.file_assoc.as_ref().unwrap().clone();
        app.on_response(78, IpcResult::Ok { reply: IpcReply::FileAssocState { state: assoc } });
        assert!(app.assoc_action_pending.is_none());
        app.push_all();
        app.on_command_text(cmd::ASSOC_EXPAND, ".jpg".into());
        app.dismiss_toast();
        ui.show().unwrap();
        for dark in [true, false] {
            let theme = ui.global::<Theme>();
            theme.set_dark(dark);
            theme.set_mica(false);
            theme.set_reduced_motion(true);
            theme.invoke_apply();
            for height in [580, 900] {
                ui.window().set_size(slint::LogicalSize::new(820.0, height as f32));
                let pixels = dump::render(&window, 820, height).unwrap();
                let path = std::env::temp_dir().join("msilt-ui-audit-v9").join(format!("page7-candidates-{}-{height}.png", if dark { "dark" } else { "light" }));
                dump::save(&path, &pixels).unwrap();
                assert_eq!((pixels.width(), pixels.height()), (820, height));
            }
        }
        app.on_command(cmd::PAGE, 8, 0);
        assert_eq!(state.get_page(), 8);
        app.on_command(cmd::PAGE, 99, 0);
        assert_eq!(state.get_page(), 8);
        app.on_disconnect("test disconnect".into());
        app.push_file_assoc();
        assert!(!state.get_assoc_loaded() && !state.get_assoc_busy());
    }
}


fn main() -> ExitCode {
    let _ = PROCESS_START.set(Instant::now());
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => { eprintln!("msilt-ui: {error}"); return ExitCode::FAILURE; }
    };
    if options.check_layout {
        return check_layout();
    }
    if options.help {
        println!("msilt-ui [--demo] [--page 0..8] [--width W] [--height H] [--theme system|light|dark] [--dump-png PATH] [--pipe NAME] [--check-layout]");
        return ExitCode::SUCCESS;
    }
    run(options)
}
