//! Offline demo snapshot built from the real factory parameters of the
//! reference machine (MS-17S3 / `17S3EMS1.107` / AUO84A6 2560x1600 60-240 Hz /
//! HID `1462:1603` 24-zone keyboard).

use msilt_core::{
    AutomationRuleView, BatteryDetail, CapabilityFlags, DaemonStatus, EcWriteStatus, FanCurve,
    FanCurveLimits, FanMode, FanPoint, FanState, GpuClockOffsetState, GpuMuxMode, GpuMuxState,
    HardwareIdentity, HardwareState, KeyboardEffect, KeyboardSpeed, OemInventory, OemItemKind,
    OemItemStatus, OemPackageId, OemPackageStatus, OemProcessStatus, OemScope, PerformanceMode,
    PowerSource, Rgb8, StartupMode, StartupStatus, SystemSnapshot, TelemetrySample,
    KEYBOARD_ZONE_COUNT,
};

pub const CPU_TEMPS: [u8; 6] = [0, 48, 56, 62, 70, 78];

const PHOTO_PROG_ID: &str = "AppX43hnxtbyyps62jhe9sqpdzxn1790zetc";

fn assoc_default(ext: &str) -> (&'static str, &'static str) {
    match ext {
        ".pdf" => ("MSEdgePDF", "Microsoft Edge"),
        ".doc" | ".docx" => ("Word.Document.12", "Word"),
        ".xls" | ".xlsx" => ("Excel.Sheet.12", "Excel"),
        ".ppt" | ".pptx" => ("PowerPoint.Show.12", "PowerPoint"),
        ".txt" | ".md" | ".json" | ".xml" | ".log" => (r"Applications\notepad.exe", "记事本"),
        ".mp4" | ".mkv" | ".avi" | ".mov" | ".webm" | ".mp3" | ".flac" | ".wav" => ("AppXMediaPlayer", "媒体播放器"),
        ".zip" => ("CompressedFolder", "Windows 资源管理器"),
        ".7z" | ".rar" => ("7-Zip.7z", "7-Zip"),
        _ => (PHOTO_PROG_ID, "照片查看器"),
    }
}

pub fn file_assoc_state() -> msilt_core::FileAssocState {
    use msilt_core::{FileAssocEntry, FileAssocGuardEvent, FileAssocState, BUILTIN_FILE_ASSOC_EXTENSIONS};
    let entries = BUILTIN_FILE_ASSOC_EXTENSIONS.iter().map(|&(ext, category)| {
        let (prog_id, name) = assoc_default(ext);
        let suspect = ext == ".jpg";
        FileAssocEntry {
            ext: ext.into(), category,
            current_prog_id: if suspect { "BaiduNetdiskImageViewerAssociations".into() } else { prog_id.into() },
            current_app_name: if suspect { "智能看图".into() } else { name.into() },
            current_exe: String::new(),
            pinned_prog_id: (!suspect).then(|| prog_id.into()),
            pinned_app_name: if suspect { String::new() } else { name.into() },
            locked: !suspect,
            acl_locked: !suspect && ext != ".pdf",
            ucpd_protected: ext == ".pdf",
            hijack_suspect: suspect,
            suspect_vendor: if suspect { "百度网盘".into() } else { String::new() },
            drifted: false, custom_ext: false,
        }
    }).collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    FileAssocState {
        guard_enabled: true, acl_lock_enabled: true, hash_version: 1, ucpd_active: true,
        has_snapshot: true, snapshot_count: BUILTIN_FILE_ASSOC_EXTENSIONS.len() as u32,
        blocked_total: 12, entries,
        recent_events: vec![
            FileAssocGuardEvent {
                timestamp_unix_ms: now.saturating_sub(4 * 60_000), ext: ".png".into(),
                expected_prog_id: PHOTO_PROG_ID.into(), expected_app_name: "照片查看器".into(),
                tampered_prog_id: "WPSPhotoViewer.AssocFile.PNG".into(), tampered_app_name: "WPS 图片".into(),
                restored: true, detail: "检测到静默改写，已恢复默认打开方式".into(),
            },
            FileAssocGuardEvent {
                timestamp_unix_ms: now.saturating_sub(18 * 60_000), ext: ".mp4".into(),
                expected_prog_id: "AppXMediaPlayer".into(), expected_app_name: "媒体播放器".into(),
                tampered_prog_id: "BaiduNetdiskPlayer".into(), tampered_app_name: "百度网盘播放器".into(),
                restored: true, detail: "已拦截播放器关联劫持并恢复".into(),
            },
        ], summary: String::new(),
    }
}

pub fn file_assoc_candidates(ext: &str) -> Vec<msilt_core::FileAssocCandidate> {
    let (prog_id, name) = assoc_default(ext);
    let mut candidates = vec![msilt_core::FileAssocCandidate {
        prog_id: prog_id.into(), app_name: name.into(), executable: String::new(),
        is_current: ext != ".jpg", is_custom: false, hijack_suspect: false, suspect_vendor: String::new(),
    }];
    if matches!(ext, ".jpg" | ".jpeg" | ".png" | ".gif" | ".webp" | ".bmp" | ".heic") {
        for (id, name, vendor) in [
            (r"Applications\ImageGlass.exe", "ImageGlass", ""),
            ("BaiduNetdiskImageViewerAssociations", "智能看图", "百度网盘"),
            ("WPSPhotoViewer.AssocFile.PNG", "WPS 图片", "WPS"),
        ] {
            candidates.push(msilt_core::FileAssocCandidate {
                prog_id: id.into(), app_name: name.into(), executable: String::new(),
                is_current: ext == ".jpg" && vendor == "百度网盘", is_custom: false,
                hijack_suspect: !vendor.is_empty(), suspect_vendor: vendor.into(),
            });
        }
    } else {
        candidates.push(msilt_core::FileAssocCandidate {
            prog_id: r"Applications\Code.exe".into(), app_name: "Visual Studio Code".into(), executable: String::new(),
            is_current: false, is_custom: false, hijack_suspect: false, suspect_vendor: String::new(),
        });
    }
    candidates
}

pub fn file_assoc_snapshot() -> Vec<msilt_core::FileAssocEntry> {
    let mut entries = file_assoc_state().entries;
    if let Some(jpg) = entries.iter_mut().find(|entry| entry.ext == ".jpg") {
        jpg.current_prog_id = PHOTO_PROG_ID.into();
        jpg.current_app_name = "照片查看器".into();
        jpg.hijack_suspect = false;
        jpg.suspect_vendor.clear();
    }
    entries
}

fn demo_assoc_lock(entry: &mut msilt_core::FileAssocEntry, locked: bool, acl: bool) {
    entry.locked = locked && !entry.current_prog_id.is_empty();
    entry.pinned_prog_id = entry.locked.then(|| entry.current_prog_id.clone());
    entry.pinned_app_name = if entry.locked { entry.current_app_name.clone() } else { String::new() };
    entry.acl_locked = entry.locked && acl && !entry.ucpd_protected;
    entry.drifted = false;
}

fn demo_assoc_bind(entry: &mut msilt_core::FileAssocEntry, id: &str, name: &str, exe: &str, lock: bool, acl: bool) {
    if entry.ucpd_protected { return; }
    entry.current_prog_id = id.into();
    entry.current_app_name = name.into();
    entry.current_exe = exe.into();
    let lower = id.to_ascii_lowercase();
    entry.hijack_suspect = lower.contains("baidu") || lower.contains("wps");
    entry.suspect_vendor = if lower.contains("baidu") { "百度网盘".into() } else if lower.contains("wps") { "WPS".into() } else { String::new() };
    demo_assoc_lock(entry, lock, acl);
}

/// Uses the same command shape as IPC, with an independent snapshot for demo restoration.
pub fn apply_file_assoc_action(state: &mut msilt_core::FileAssocState, snapshot: &mut Vec<msilt_core::FileAssocEntry>, action: msilt_core::FileAssocAction) -> Result<(), String> {
    use msilt_core::{FileAssocAction as A, FileAssocEntry};
    let acl = state.acl_lock_enabled;
    match action {
        A::SetDefault { ext, prog_id, lock } => {
            let name = file_assoc_candidates(&ext).into_iter().find(|c| c.prog_id == prog_id).map(|c| c.app_name).unwrap_or_else(|| prog_id.clone());
            if let Some(entry) = state.entries.iter_mut().find(|e| e.ext == ext) {
                let current = entry.current_prog_id == prog_id;
                let name = if current { entry.current_app_name.clone() } else { name };
                let exe = if current { entry.current_exe.clone() } else { String::new() };
                demo_assoc_bind(entry, &prog_id, &name, &exe, lock, acl);
            }
        }
        A::SetCustomExe { ext, exe_path, display_name, lock } => {
            let (id, name) = custom_assoc_program(&exe_path, display_name)?;
            if let Some(entry) = state.entries.iter_mut().find(|e| e.ext == ext) { demo_assoc_bind(entry, &id, &name, &exe_path, lock, acl); }
        }
        A::ApplyCategoryDefault { category, prog_id, lock } => {
            for entry in state.entries.iter_mut().filter(|e| e.category == category) {
                let name = file_assoc_candidates(&entry.ext).into_iter().find(|c| c.prog_id == prog_id).map(|c| c.app_name).unwrap_or_else(|| prog_id.clone());
                demo_assoc_bind(entry, &prog_id, &name, "", lock, acl);
            }
        }
        A::ApplyCategoryCustomExe { category, exe_path, display_name, lock } => {
            let (id, name) = custom_assoc_program(&exe_path, display_name)?;
            for entry in state.entries.iter_mut().filter(|e| e.category == category) { demo_assoc_bind(entry, &id, &name, &exe_path, lock, acl); }
        }
        A::SetLock { ext, locked } => {
            if let Some(entry) = state.entries.iter_mut().find(|e| e.ext == ext) { demo_assoc_lock(entry, locked, acl); }
        }
        A::LockAllCategory { category, locked } => {
            for entry in state.entries.iter_mut().filter(|e| e.category == category) { demo_assoc_lock(entry, locked, acl); }
        }
        A::LockAll { locked } => {
            for entry in &mut state.entries { demo_assoc_lock(entry, locked, acl); }
        }
        A::SetGuardConfig { enabled, acl_lock } => {
            state.guard_enabled = enabled; state.acl_lock_enabled = acl_lock;
            for entry in &mut state.entries { entry.acl_locked = entry.locked && acl_lock && !entry.ucpd_protected; }
        }
        A::AddExtension { ext, category } => {
            let ext = msilt_core::normalize_extension(&ext).ok_or("请输入有效扩展名，例如 .psd")?;
            if state.entries.iter().any(|e| e.ext == ext) { return Err("该扩展名已在列表中".into()); }
            if state.entries.len() >= msilt_core::MAX_FILE_ASSOC_EXTENSIONS { return Err("已达到扩展名数量上限".into()); }
            state.entries.push(FileAssocEntry {
                ext, category, current_prog_id: String::new(), current_app_name: String::new(), current_exe: String::new(),
                pinned_prog_id: None, pinned_app_name: String::new(), locked: false, acl_locked: false,
                ucpd_protected: false, hijack_suspect: false, suspect_vendor: String::new(), drifted: false, custom_ext: true,
            });
        }
        A::RemoveExtension { ext } => { state.entries.retain(|e| e.ext != ext || !e.custom_ext); }
        A::SaveSnapshot {} => {
            *snapshot = state.entries.iter().filter(|entry| !entry.current_prog_id.is_empty()).cloned().collect();
            state.has_snapshot = true; state.snapshot_count = snapshot.len() as u32;
        }
        A::RestoreSnapshot {} => {
            if !state.has_snapshot { return Err("请先保存快照".into()); }
            for saved in snapshot.iter() {
                if let Some(entry) = state.entries.iter_mut().find(|e| e.ext == saved.ext) {
                    if !entry.ucpd_protected {
                        entry.current_prog_id = saved.current_prog_id.clone(); entry.current_app_name = saved.current_app_name.clone();
                        entry.current_exe = saved.current_exe.clone(); entry.hijack_suspect = saved.hijack_suspect; entry.suspect_vendor = saved.suspect_vendor.clone();
                        demo_assoc_lock(entry, entry.locked, acl);
                    }
                }
            }
        }
        A::EnforceNow {} => {
            if state.guard_enabled {
                for entry in &mut state.entries {
                    if entry.locked && entry.drifted && !entry.ucpd_protected {
                        if let Some(id) = entry.pinned_prog_id.clone() {
                            let name = entry.pinned_app_name.clone(); demo_assoc_bind(entry, &id, &name, "", true, acl);
                        }
                    }
                }
            }
        }
        A::ClearEvents {} => state.recent_events.clear(),
    }
    Ok(())
}

fn custom_assoc_program(path: &str, display_name: Option<String>) -> Result<(String, String), String> {
    if !msilt_core::is_valid_exe_path(path) { return Err("请选择绝对路径的 .exe 应用程序".into()); }
    let file = path.rsplit('\\').next().ok_or("程序路径无效")?;
    Ok((format!(r"Applications\{file}"), display_name.unwrap_or_else(|| file[..file.len() - 4].into())))
}

#[cfg(test)]
mod file_assoc_tests {
    use super::*;
    use msilt_core::{FileAssocAction as A, FileAssocCategory as C};
    #[test]
    fn demo_state_has_realistic_guard_data() {
        let state = file_assoc_state();
        let jpg = state.entries.iter().find(|e| e.ext == ".jpg").unwrap();
        assert!(jpg.hijack_suspect && !jpg.locked);
        assert_eq!(jpg.suspect_vendor, "百度网盘");
        let pdf = state.entries.iter().find(|e| e.ext == ".pdf").unwrap();
        assert!(pdf.ucpd_protected && pdf.locked && !pdf.acl_locked);
        assert_eq!(state.recent_events.len(), 2);
    }
    #[test]
    fn candidate_binding_locking_guard_and_snapshot_are_interactive() {
        let mut state = file_assoc_state(); let mut snapshot = state.entries.clone();
        apply_file_assoc_action(&mut state, &mut snapshot, A::SetDefault { ext: ".jpg".into(), prog_id: PHOTO_PROG_ID.into(), lock: true }).unwrap();
        assert!(state.entries[0].locked && state.entries[0].acl_locked && !state.entries[0].hijack_suspect);
        apply_file_assoc_action(&mut state, &mut snapshot, A::SaveSnapshot {}).unwrap();
        apply_file_assoc_action(&mut state, &mut snapshot, A::SetCustomExe { ext: ".jpg".into(), exe_path: r"C:\Apps\ImageGlass.exe".into(), display_name: None, lock: true }).unwrap();
        assert_eq!(state.entries[0].current_app_name, "ImageGlass");
        apply_file_assoc_action(&mut state, &mut snapshot, A::RestoreSnapshot {}).unwrap();
        assert_eq!(state.entries[0].current_app_name, "照片查看器");
        apply_file_assoc_action(&mut state, &mut snapshot, A::SetGuardConfig { enabled: false, acl_lock: false }).unwrap();
        assert!(!state.guard_enabled && state.entries.iter().all(|e| !e.acl_locked));
        apply_file_assoc_action(&mut state, &mut snapshot, A::LockAllCategory { category: C::Images, locked: false }).unwrap();
        assert!(state.entries.iter().filter(|e| e.category == C::Images).all(|e| !e.locked));
    }
    #[test]
    fn custom_extensions_validate_and_builtin_removal_is_rejected() {
        let mut state = file_assoc_state(); let mut snapshot = state.entries.clone();
        apply_file_assoc_action(&mut state, &mut snapshot, A::AddExtension { ext: "PSD".into(), category: C::Custom }).unwrap();
        assert!(state.entries.iter().any(|e| e.ext == ".psd" && e.custom_ext));
        assert!(apply_file_assoc_action(&mut state, &mut snapshot, A::AddExtension { ext: ".psd".into(), category: C::Custom }).is_err());
        assert!(apply_file_assoc_action(&mut state, &mut snapshot, A::AddExtension { ext: "../bad".into(), category: C::Custom }).is_err());
        apply_file_assoc_action(&mut state, &mut snapshot, A::RemoveExtension { ext: ".jpg".into() }).unwrap();
        assert!(state.entries.iter().any(|e| e.ext == ".jpg"));
        apply_file_assoc_action(&mut state, &mut snapshot, A::RemoveExtension { ext: ".psd".into() }).unwrap();
        assert!(!state.entries.iter().any(|e| e.ext == ".psd"));
    }
    #[test]
    fn category_custom_bind_skips_ucpd_and_clear_retains_counter() {
        let mut state = file_assoc_state(); let mut snapshot = state.entries.clone();
        apply_file_assoc_action(&mut state, &mut snapshot, A::ApplyCategoryCustomExe { category: C::Documents, exe_path: r"C:\Apps\Reader.exe".into(), display_name: Some("Reader".into()), lock: true }).unwrap();
        assert_eq!(state.entries.iter().find(|e| e.ext == ".pdf").unwrap().current_prog_id, "MSEdgePDF");
        assert_eq!(state.entries.iter().find(|e| e.ext == ".docx").unwrap().current_app_name, "Reader");
        apply_file_assoc_action(&mut state, &mut snapshot, A::ClearEvents {}).unwrap();
        assert!(state.recent_events.is_empty()); assert_eq!(state.blocked_total, 12);
    }
}

pub const CPU_DUTIES: [u8; 6] = [0, 36, 42, 52, 76, 84];
pub const GPU_TEMPS: [u8; 6] = [0, 43, 48, 56, 65, 72];
pub const GPU_DUTIES: [u8; 6] = [0, 36, 46, 56, 80, 88];
pub const MAX_DUTY: u8 = 150;

pub const BOARD_ID: &str = "MS-17S3";
pub const EC_FIRMWARE: &str = "17S3EMS1.107";
pub const PANEL: &str = "AUO84A6 · 2560×1600 · 60/240 Hz";

fn curve(temps: [u8; 6], duties: [u8; 6]) -> FanCurve {
    FanCurve {
        points: std::array::from_fn(|i| FanPoint {
            temperature_c: temps[i],
            duty_percent: duties[i],
        }),
    }
}

fn fan(temps: [u8; 6], duties: [u8; 6]) -> FanState {
    let floor = curve(temps, duties);
    FanState {
        curve: floor,
        limits: Some(FanCurveLimits {
            floor,
            max_duty_percent: MAX_DUTY,
            fixed_anchor: true,
        }),
    }
}

fn zones() -> [Rgb8; KEYBOARD_ZONE_COUNT] {
    // Showcase real MS-1603 24-zone physical layout:
    // top Z1..Z11 (0..10) + bottom Z12..Z24 (11..23), highlighting dedicated WASD (12, 13, 14) in ice blue.
    let crimson = Rgb8 { r: 0xE6, g: 0x20, b: 0x28 };
    let ice = Rgb8 { r: 0x35, g: 0xC8, b: 0xFF };
    let amber = Rgb8 { r: 0xF0, g: 0xB4, b: 0x29 };
    let mut out = [crimson; KEYBOARD_ZONE_COUNT];
    for i in [1, 12, 13, 14] { out[i] = ice; }
    for i in [8, 9, 10, 21, 22, 23] { out[i] = amber; }
    out
}

fn all_controls() -> CapabilityFlags {
    CapabilityFlags::PERFORMANCE_MODE
        | CapabilityFlags::FAN_CURVE
        | CapabilityFlags::COOLER_BOOST
        | CapabilityFlags::CHARGE_LIMIT
        | CapabilityFlags::DISPLAY_REFRESH_RATE
        | CapabilityFlags::DISPLAY_BRIGHTNESS
        | CapabilityFlags::COLOR_PROFILE
        | CapabilityFlags::KEYBOARD_LIGHTING
        | CapabilityFlags::GPU_MUX
        | CapabilityFlags::TELEMETRY
        | CapabilityFlags::OSD
        | CapabilityFlags::AUTOMATION
        | CapabilityFlags::GPU_CLOCK_OFFSET
}

pub fn snapshot() -> SystemSnapshot {
    SystemSnapshot {
        revision: 128,
        status: DaemonStatus::Ready,
        ec_write_status: EcWriteStatus::Enabled,
        capabilities: all_controls(),
        writable: all_controls(),
        hardware: HardwareState {
            identity: HardwareIdentity {
                board_id: Some(BOARD_ID.into()),
                ec_firmware: Some(EC_FIRMWARE.into()),
            },
            supported_performance_modes: vec![
                PerformanceMode::SuperBattery,
                PerformanceMode::Silent,
                PerformanceMode::Balanced,
                PerformanceMode::ExtremePerformance,
            ],
            performance_mode: Some(PerformanceMode::Balanced),
            fan_mode: Some(FanMode::Auto),
            cpu_fan: Some(fan(CPU_TEMPS, CPU_DUTIES)),
            gpu_fan: Some(fan(GPU_TEMPS, GPU_DUTIES)),
            cooler_boost: Some(false),
            power_source: Some(PowerSource::Ac),
            battery_percent: Some(87),
            charge_limit_percent: Some(80),
            supported_charge_limits: vec![60, 80, 100],
            display_refresh_hz: Some(240),
            supported_refresh_rates: vec![60, 240],
            display_brightness_percent: Some(72),
            color_profile_id: Some("TrueColor_DCIP3_6300".into()),
            supported_color_profiles: vec![
                "TrueColor_DCIP3_6300".into(),
                "TrueColor_sRGB_6500".into(),
                "TrueColor_DisplayP3".into(),
            ],
            keyboard_zones: Some(zones()),
            keyboard_effect: Some(KeyboardEffect::Static),
            keyboard_speed: Some(KeyboardSpeed::Medium),
            gpu_mux: Some(GpuMuxState { current: GpuMuxMode::Discrete, pending: None }),
            gpu_clock_offset: Some(GpuClockOffsetState {
                core_mhz: 0,
                mem_mhz: 0,
                core_min_mhz: 0,
                core_max_mhz: 200,
                mem_min_mhz: 0,
                mem_max_mhz: 200,
            }),
            battery_detail: Some(BatteryDetail {
                designed_capacity_mwh: Some(87_395),
                full_charged_capacity_mwh: Some(87_195),
                remaining_capacity_mwh: Some(75_860),
                health_tenths_percent: Some(998),
                cycle_count: Some(12),
                voltage_mv: Some(15_420),
                rate_mw: Some(24_200),
                charging: Some(true),
            }),
            panel_name: Some(PANEL.into()),
            keyboard_conflict: Some(false),
        },
        manual_overrides: Vec::new(),
        custom_fan_modes: Vec::new(),
    }
}

pub fn startup_status() -> StartupStatus {
    StartupStatus {
        enabled: true,
        mode: Some(StartupMode::ScheduledTask),
        elevated: true,
        installed_in_program_files: true,
        detail: "已通过计划任务 \\MSI-Toolkit\\Daemon 注册（登录后免 UAC 静默启动）".into(),
    }
}

pub fn oem_inventory() -> OemInventory {
    OemInventory {
        elevated: true,
        has_backup: true,
        protected_intact: true,
        items: vec![
            OemItemStatus {
                id: "MSI_Center_Service".into(),
                display_name: "MSI Center 核心服务".into(),
                kind: OemItemKind::Service,
                tier: OemScope::Core,
                present: true,
                running: true,
                auto_start: true,
                startup_label: "自动".into(),
            },
            OemItemStatus {
                id: "MSI Foundation Service".into(),
                display_name: "MSI 基础服务".into(),
                kind: OemItemKind::Service,
                tier: OemScope::Core,
                present: true,
                running: true,
                auto_start: true,
                startup_label: "自动".into(),
            },
            OemItemStatus {
                id: "MSI Sendevsvc".into(),
                display_name: "MSI 传感器服务".into(),
                kind: OemItemKind::Service,
                tier: OemScope::Core,
                present: true,
                running: true,
                auto_start: true,
                startup_label: "自动".into(),
            },
            OemItemStatus {
                id: "Mystic_Light_Service".into(),
                display_name: "Mystic Light 灯效服务".into(),
                kind: OemItemKind::Service,
                tier: OemScope::Lighting,
                present: true,
                running: true,
                auto_start: true,
                startup_label: "自动".into(),
            },
            OemItemStatus {
                id: "MSITrueColorService".into(),
                display_name: "MSI True Color 校色服务".into(),
                kind: OemItemKind::Service,
                tier: OemScope::TrueColor,
                present: true,
                running: true,
                auto_start: true,
                startup_label: "自动".into(),
            },
        ],
        processes: vec![
            OemProcessStatus { name: "DCv2".into(), pid: 7048, memory_kib: 142_000, tier: OemScope::Core },
            OemProcessStatus { name: "MSI.CentralServer".into(), pid: 33392, memory_kib: 68_000, tier: OemScope::Core },
            OemProcessStatus { name: "LEDKeeper2".into(), pid: 35792, memory_kib: 44_000, tier: OemScope::Lighting },
            OemProcessStatus { name: "MsiTrueColor".into(), pid: 11928, memory_kib: 38_000, tier: OemScope::TrueColor },
        ],
        packages: vec![
            OemPackageStatus {
                id: OemPackageId::MsiCenterUwp,
                display_name: "MSI Center (Store)".into(),
                version: "2.0.75.0".into(),
                installed: true,
                can_uninstall: true,
                note: "UWP · 734 MiB".into(),
            },
            OemPackageStatus {
                id: OemPackageId::MsiCenterSdk,
                display_name: "MSI Center SDK".into(),
                version: "3.2026.1013.01".into(),
                installed: true,
                can_uninstall: true,
                note: "服务包 · 1.1 GiB".into(),
            },
            OemPackageStatus {
                id: OemPackageId::MsiTrueColor,
                display_name: "MSI True Color".into(),
                version: "5.1.26.0".into(),
                installed: true,
                can_uninstall: true,
                note: "校色组件（保留出厂 ICM）".into(),
            },
        ],
        summary: "演示快照：检测到 5 项运行中 MSI 服务与 3 个已安装官软包".into(),
    }
}

pub fn automation_rules() -> Vec<AutomationRuleView> {
    vec![
        AutomationRuleView {
            id: "battery-silent-60hz".into(),
            name: "拔电切静音与 60Hz".into(),
            enabled: true,
            priority: 500,
            trigger: "电源切换 · 使用电池".into(),
            actions: "静音模式 + 60 Hz 刷新率".into(),
            diagnostic: "未命中（当前 AC）".into(),
            active: false,
        },
        AutomationRuleView {
            id: "ac-balanced-240hz".into(),
            name: "插电恢复平衡与 240Hz".into(),
            enabled: true,
            priority: 500,
            trigger: "电源切换 · 交流电供电".into(),
            actions: "平衡模式 + 240 Hz 刷新率".into(),
            diagnostic: "已命中".into(),
            active: true,
        },
    ]
}

fn tri(tick: u64, period: u64, amplitude: i32) -> i32 {
    let period = period.max(2);
    let half = (period / 2) as i32;
    let position = (tick % period) as i32;
    let folded = if position < half { position } else { period as i32 - position };
    (folded * amplitude * 2 / half) - amplitude
}

pub fn telemetry(tick: u64, now_unix_ms: u64) -> TelemetrySample {
    let cpu = (62 + tri(tick, 47, 6)).clamp(0, 100) as i16;
    let gpu = (55 + tri(tick, 61, 8)).clamp(0, 100) as i16;
    let cpu_duty = (58 + tri(tick, 47, 10)).clamp(0, 150) as u8;
    let gpu_duty = (62 + tri(tick, 61, 12)).clamp(0, 150) as u8;
    TelemetrySample {
        sampled_at_unix_ms: now_unix_ms,
        cpu_temperature_c: Some(cpu),
        gpu_temperature_c: Some(gpu),
        cpu_fan_rpm: Some((2380 + tri(tick, 53, 260)).clamp(0, 6500) as u16),
        gpu_fan_rpm: Some((2520 + tri(tick, 67, 300)).clamp(0, 6500) as u16),
        cpu_reported_duty_percent: Some(cpu_duty),
        gpu_reported_duty_percent: Some(gpu_duty),
        gpu_power_mw: Some((82_000 + tri(tick, 71, 18_000)).clamp(0, 175_000) as u32),
        cpu_utilization_percent: Some((26 + tri(tick, 37, 14)).clamp(1, 100) as u8),
        memory_used_mb: Some(18_420),
        memory_total_mb: Some(65_536),
        gpu_utilization_percent: Some((44 + tri(tick, 43, 22)).clamp(0, 100) as u8),
        gpu_clock_mhz: Some((1860 + tri(tick, 59, 240)).clamp(210, 2600) as u16),
        gpu_mem_clock_mhz: Some(14_001),
        gpu_vram_used_mb: Some(4_320),
        gpu_vram_total_mb: Some(24_463),
        gpu_power_limit_mw: Some(175_000),
    }
}
