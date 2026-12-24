//! File-association management and anti-hijacking guard contracts.
//!
//! Pure data types and strict validation shared between `msilt-hal`,
//! `msilt-daemon`, `msilt-ui`, and `msilt-cli`.

use serde::{Deserialize, Serialize};

use crate::model::str_enum_serde;

pub const MAX_FILE_ASSOC_CONFIG_BYTES: usize = 64 * 1024;
pub const MAX_FILE_ASSOC_EXTENSIONS: usize = 128;
pub const MAX_FILE_ASSOC_EVENTS: usize = 20;
pub const MAX_FILE_ASSOC_CANDIDATES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FileAssocCategory {
    #[default]
    Images,
    Documents,
    TextCode,
    Video,
    Audio,
    Archives,
    Custom,
}
str_enum_serde!(FileAssocCategory, "file association category",
    Images => "images",
    Documents => "documents",
    TextCode => "textCode",
    Video => "video",
    Audio => "audio",
    Archives => "archives",
    Custom => "custom",
);

impl FileAssocCategory {
    pub const ALL: [Self; 7] = [
        Self::Images,
        Self::Documents,
        Self::TextCode,
        Self::Video,
        Self::Audio,
        Self::Archives,
        Self::Custom,
    ];

    pub const fn index(self) -> i32 {
        match self {
            Self::Images => 1,
            Self::Documents => 2,
            Self::TextCode => 3,
            Self::Video => 4,
            Self::Audio => 5,
            Self::Archives => 6,
            Self::Custom => 7,
        }
    }

    pub const fn from_index(idx: i32) -> Option<Self> {
        match idx {
            1 => Some(Self::Images),
            2 => Some(Self::Documents),
            3 => Some(Self::TextCode),
            4 => Some(Self::Video),
            5 => Some(Self::Audio),
            6 => Some(Self::Archives),
            7 => Some(Self::Custom),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Images => "图片",
            Self::Documents => "文档",
            Self::TextCode => "文本",
            Self::Video => "视频",
            Self::Audio => "音频",
            Self::Archives => "压缩",
            Self::Custom => "自定义",
        }
    }
}

/// Curated default file extensions monitored and manageable out of the box.
pub const BUILTIN_FILE_ASSOC_EXTENSIONS: &[(&str, FileAssocCategory)] = &[
    // Images (primary target of WPS Photo Viewer / Baidu Netdisk ImageViewer hijacks)
    (".jpg", FileAssocCategory::Images),
    (".jpeg", FileAssocCategory::Images),
    (".png", FileAssocCategory::Images),
    (".webp", FileAssocCategory::Images),
    (".gif", FileAssocCategory::Images),
    (".bmp", FileAssocCategory::Images),
    (".ico", FileAssocCategory::Images),
    (".svg", FileAssocCategory::Images),
    (".heic", FileAssocCategory::Images),
    // Documents & Office (primary target of WPS Office hijacks)
    (".pdf", FileAssocCategory::Documents),
    (".doc", FileAssocCategory::Documents),
    (".docx", FileAssocCategory::Documents),
    (".xls", FileAssocCategory::Documents),
    (".xlsx", FileAssocCategory::Documents),
    (".ppt", FileAssocCategory::Documents),
    (".pptx", FileAssocCategory::Documents),
    // Text & Code
    (".txt", FileAssocCategory::TextCode),
    (".md", FileAssocCategory::TextCode),
    (".json", FileAssocCategory::TextCode),
    (".xml", FileAssocCategory::TextCode),
    (".log", FileAssocCategory::TextCode),
    // Video (target of Baidu Netdisk Player / Thunder / iQIYI hijacks)
    (".mp4", FileAssocCategory::Video),
    (".mkv", FileAssocCategory::Video),
    (".avi", FileAssocCategory::Video),
    (".mov", FileAssocCategory::Video),
    (".webm", FileAssocCategory::Video),
    // Audio
    (".mp3", FileAssocCategory::Audio),
    (".flac", FileAssocCategory::Audio),
    (".wav", FileAssocCategory::Audio),
    // Archives
    (".zip", FileAssocCategory::Archives),
    (".7z", FileAssocCategory::Archives),
    (".rar", FileAssocCategory::Archives),
];

/// Normalizes and validates a file extension (e.g. `"JPG"` or `".jpg"` -> `".jpg"`).
pub fn normalize_extension(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let body = trimmed.strip_prefix('.').unwrap_or(trimmed);
    if body.is_empty() || body.len() > 24 {
        return None;
    }
    if !body
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
    {
        return None;
    }
    let mut out = String::with_capacity(body.len() + 1);
    out.push('.');
    out.extend(body.bytes().map(|b| (b as char).to_ascii_lowercase()));
    Some(out)
}

/// Validates a Windows ProgId string (including `Applications\foo.exe` or `AppX...`).
pub fn is_valid_prog_id(prog_id: &str) -> bool {
    let trimmed = prog_id.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed != prog_id {
        return false;
    }
    if trimmed.contains("..") || trimmed.starts_with('\\') || trimmed.ends_with('\\') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| !c.is_control() && !matches!(c, '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// Validates an absolute Windows executable path (`.exe`).
pub fn is_valid_exe_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.len() < 7 || trimmed.len() > 320 || trimmed != path {
        return false;
    }
    if trimmed.chars().any(char::is_control) {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let has_drive = bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    has_drive && trimmed.to_ascii_lowercase().ends_with(".exe")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileAssocCandidate {
    pub prog_id: String,
    pub app_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub executable: String,
    pub is_current: bool,
    pub is_custom: bool,
    pub hijack_suspect: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub suspect_vendor: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileAssocEntry {
    pub ext: String,
    pub category: FileAssocCategory,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_prog_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_app_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_exe: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_prog_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pinned_app_name: String,
    pub locked: bool,
    pub acl_locked: bool,
    pub ucpd_protected: bool,
    pub hijack_suspect: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub suspect_vendor: String,
    pub drifted: bool,
    pub custom_ext: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileAssocGuardEvent {
    pub timestamp_unix_ms: u64,
    pub ext: String,
    pub expected_prog_id: String,
    pub expected_app_name: String,
    pub tampered_prog_id: String,
    pub tampered_app_name: String,
    pub restored: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileAssocState {
    pub guard_enabled: bool,
    pub acl_lock_enabled: bool,
    pub hash_version: u8,
    pub ucpd_active: bool,
    pub has_snapshot: bool,
    pub snapshot_count: u32,
    pub blocked_total: u64,
    pub entries: Vec<FileAssocEntry>,
    pub recent_events: Vec<FileAssocGuardEvent>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum FileAssocAction {
    SetDefault {
        ext: String,
        prog_id: String,
        lock: bool,
    },
    SetCustomExe {
        ext: String,
        exe_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
        lock: bool,
    },
    ApplyCategoryDefault {
        category: FileAssocCategory,
        prog_id: String,
        lock: bool,
    },
    ApplyCategoryCustomExe {
        category: FileAssocCategory,
        exe_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
        lock: bool,
    },
    SetLock {
        ext: String,
        locked: bool,
    },
    LockAllCategory {
        category: FileAssocCategory,
        locked: bool,
    },
    LockAll {
        locked: bool,
    },
    SetGuardConfig {
        enabled: bool,
        acl_lock: bool,
    },
    AddExtension {
        ext: String,
        category: FileAssocCategory,
    },
    RemoveExtension {
        ext: String,
    },
    SaveSnapshot {},
    RestoreSnapshot {},
    EnforceNow {},
    ClearEvents {},
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileAssocPinnedRule {
    pub ext: String,
    pub prog_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileAssocCustomExt {
    pub ext: String,
    pub category: FileAssocCategory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileAssocSnapshotEntry {
    pub ext: String,
    pub prog_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct FileAssocGuardConfig {
    pub schema: u16,
    pub guard_enabled: bool,
    pub acl_lock_enabled: bool,
    pub blocked_total: u64,
    pub pinned: Vec<FileAssocPinnedRule>,
    pub custom_extensions: Vec<FileAssocCustomExt>,
    pub snapshot: Vec<FileAssocSnapshotEntry>,
    pub recent_events: Vec<FileAssocGuardEvent>,
}

impl Default for FileAssocGuardConfig {
    fn default() -> Self {
        Self {
            schema: 1,
            guard_enabled: true,
            acl_lock_enabled: true,
            blocked_total: 0,
            pinned: Vec::new(),
            custom_extensions: Vec::new(),
            snapshot: Vec::new(),
            recent_events: Vec::new(),
        }
    }
}

impl FileAssocGuardConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != 1 {
            return Err("unsupported file association config schema");
        }
        if self.pinned.len() > MAX_FILE_ASSOC_EXTENSIONS
            || self.custom_extensions.len() > MAX_FILE_ASSOC_EXTENSIONS
            || self.snapshot.len() > MAX_FILE_ASSOC_EXTENSIONS
        {
            return Err("too many tracked file extensions");
        }
        if self.recent_events.len() > MAX_FILE_ASSOC_EVENTS {
            return Err("too many guard events");
        }
        for rule in &self.pinned {
            if normalize_extension(&rule.ext).as_deref() != Some(rule.ext.as_str()) {
                return Err("invalid pinned extension");
            }
            if !is_valid_prog_id(&rule.prog_id) {
                return Err("invalid pinned ProgId");
            }
        }
        for custom in &self.custom_extensions {
            if normalize_extension(&custom.ext).as_deref() != Some(custom.ext.as_str()) {
                return Err("invalid custom extension");
            }
        }
        for snap in &self.snapshot {
            if normalize_extension(&snap.ext).as_deref() != Some(snap.ext.as_str())
                || !is_valid_prog_id(&snap.prog_id)
            {
                return Err("invalid snapshot entry");
            }
        }
        Ok(())
    }

    pub fn parse_json(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_FILE_ASSOC_CONFIG_BYTES {
            return Err("file association config exceeds 64 KiB".into());
        }
        let mut cfg: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if cfg.recent_events.len() > MAX_FILE_ASSOC_EVENTS {
            cfg.recent_events.truncate(MAX_FILE_ASSOC_EVENTS);
        }
        cfg.validate().map_err(str::to_string)?;
        Ok(cfg)
    }

    pub fn encode_json(&self) -> Result<Vec<u8>, String> {
        self.validate().map_err(str::to_string)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_FILE_ASSOC_CONFIG_BYTES {
            return Err("file association config exceeds 64 KiB".into());
        }
        Ok(bytes)
    }

    pub fn push_event(&mut self, event: FileAssocGuardEvent) {
        self.recent_events.insert(0, event);
        if self.recent_events.len() > MAX_FILE_ASSOC_EVENTS {
            self.recent_events.truncate(MAX_FILE_ASSOC_EVENTS);
        }
    }

    pub fn has_active_locks(&self) -> bool {
        self.guard_enabled && !self.pinned.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_rejects_bad_extensions() {
        assert_eq!(normalize_extension("JPG").as_deref(), Some(".jpg"));
        assert_eq!(normalize_extension(" .PnG ").as_deref(), Some(".png"));
        assert_eq!(normalize_extension("c++").as_deref(), Some(".c++"));
        for bad in ["", ".", "..", ".a/b", ".a\\b", ".jpg exe", ".测试"] {
            assert_eq!(normalize_extension(bad), None, "accepted {bad:?}");
        }
    }

    #[test]
    fn validates_prog_ids_and_exe_paths() {
        assert!(is_valid_prog_id("AppX43hnxtbyyps62jhe9sqpdzxn1790zetc"));
        assert!(is_valid_prog_id(r"Applications\notepad.exe"));
        assert!(is_valid_prog_id("Word.Document.12"));
        assert!(!is_valid_prog_id(""));
        assert!(!is_valid_prog_id("../evil"));
        assert!(!is_valid_prog_id(r"\leading"));

        assert!(is_valid_exe_path(r"C:\Program Files\ImageGlass\ImageGlass.exe"));
        assert!(!is_valid_exe_path(r"C:\Windows\notepad.bat"));
        assert!(!is_valid_exe_path(r"relative\app.exe"));
    }

    #[test]
    fn guard_config_round_trips_and_caps_events() {
        let mut cfg = FileAssocGuardConfig::default();
        cfg.pinned.push(FileAssocPinnedRule {
            ext: ".jpg".into(),
            prog_id: "AppX43hnxtbyyps62jhe9sqpdzxn1790zetc".into(),
            app_name: "照片查看器".into(),
        });
        for idx in 0..25u64 {
            cfg.push_event(FileAssocGuardEvent {
                timestamp_unix_ms: idx,
                ext: ".jpg".into(),
                expected_prog_id: "AppX43hnxtbyyps62jhe9sqpdzxn1790zetc".into(),
                expected_app_name: "照片查看器".into(),
                tampered_prog_id: "BaiduNetdiskImageViewerAssociations".into(),
                tampered_app_name: "百度网盘智能看图".into(),
                restored: true,
                detail: "已自动恢复".into(),
            });
        }
        assert_eq!(cfg.recent_events.len(), MAX_FILE_ASSOC_EVENTS);
        let bytes = cfg.encode_json().unwrap();
        assert_eq!(FileAssocGuardConfig::parse_json(&bytes).unwrap(), cfg);
    }
}
