use super::{
    acl_lock,
    hash_classic::compute_classic_hash,
    hash_latest::{build_canonical_input, compute_latest_hash},
};
use crate::{
    Diagnostic, DiagnosticKind,
    disabler::{RegKey, current_user_key, reg_open, reg_read, user_sid_string},
};
use msilt_core::*;
use std::{
    fs::OpenOptions,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::{Mutex, OnceLock},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{Com::*, Registry::*, Time::*},
        UI::Shell::*,
    },
    core::{GUID, PCWSTR, PWSTR},
};

#[inline(never)]
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
#[inline(never)]
pub(crate) fn check(status: WIN32_ERROR) -> Result<(), Diagnostic> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(Diagnostic::win32("file association", status.0))
    }
}
pub(crate) fn choice_path(ext: &str) -> Result<String, Diagnostic> {
    let ext = normalize_extension(ext)
        .ok_or_else(|| Diagnostic::invalid("file association", "扩展名无效"))?;
    Ok(format!(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{ext}"
    ))
}
pub(crate) fn open_user(path: &str, access: REG_SAM_FLAGS) -> Result<Option<RegKey>, Diagnostic> {
    let root = current_user_key()?;
    open(root.0, path, access)
}
fn open(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> Result<Option<RegKey>, Diagnostic> {
    reg_open(root, PCWSTR(wide(path).as_ptr()), access)
}
fn string_key(key: &RegKey, name: &str) -> Option<String> {
    let v = reg_read(key, PCWSTR(wide(name).as_ptr())).ok()??;
    if ![REG_SZ.0, REG_EXPAND_SZ.0].contains(&v.value_type) || v.bytes.len() % 2 != 0 {
        return None;
    }
    let words: Vec<u16> = v
        .bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|v| *v != 0)
        .collect();
    String::from_utf16(&words).ok().filter(|v| !v.is_empty())
}
fn read(root: HKEY, path: &str, name: &str) -> Option<String> {
    string_key(&open(root, path, KEY_READ).ok()??, name)
}
fn read_user(path: &str, name: &str) -> Option<String> {
    string_key(&open_user(path, KEY_READ).ok()??, name)
}
fn dword(root: HKEY, path: &str, name: &str) -> Option<u32> {
    let k = open(root, path, KEY_READ).ok()??;
    let v = reg_read(&k, PCWSTR(wide(name).as_ptr())).ok()??;
    if v.value_type != REG_DWORD.0 {
        return None;
    }
    Some(u32::from_le_bytes(v.bytes.as_slice().try_into().ok()?))
}
pub fn detect_hash_version() -> u8 {
    let Ok(sid) = user_sid_string() else {
        return 0;
    };
    dword(HKEY_LOCAL_MACHINE,&format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\SystemProtectedUserData\{sid}\AnyoneRead\AppDefaults"),"HashVersion").unwrap_or(0).min(255) as u8
}
pub fn is_ucpd_running() -> bool {
    dword(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\UCPD",
        "Start",
    )
    .is_some_and(|v| v != 4)
}
static PROTECTED: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
fn protected(ext: &str) -> bool {
    is_ucpd_running()
        && (ext.eq_ignore_ascii_case(".pdf")
            || PROTECTED
                .get()
                .is_some_and(|m| m.lock().is_ok_and(|s| s.iter().any(|v| v == ext))))
}
fn deny(ext: &str, e: Diagnostic) -> Diagnostic {
    if e.kind == DiagnosticKind::AccessDenied && is_ucpd_running() {
        note_access_denied(ext);
        return e.detail("此类型受 Windows UCPD 内核保护，请使用系统默认应用设置修改");
    }
    e
}
pub(crate) fn note_access_denied(ext: &str) {
    if is_ucpd_running() {
        if let Ok(mut p) = PROTECTED.get_or_init(Mutex::default).lock() {
            if !p.iter().any(|s| s == ext) && p.len() < MAX_FILE_ASSOC_EXTENSIONS {
                p.push(ext.into());
            }
        }
    }
}
#[derive(Default)]
pub struct EffectiveAssoc {
    pub prog_id: String,
    pub app_name: String,
    pub executable: String,
    pub from_user_choice: bool,
    pub ucpd_protected: bool,
}
struct ComScope(bool);
impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}
fn effective_com(ext: &str) -> Option<String> {
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let _scope = ComScope(hr.is_ok());
    if hr.is_err() && hr.0 as u32 != 0x80010106 {
        return None;
    }
    let registration: IApplicationAssociationRegistration = unsafe {
        CoCreateInstance(
            &GUID::from_u128(0x591209c7_767b_42b2_9fba_44ee4615f2c7),
            None,
            CLSCTX_INPROC_SERVER,
        )
    }
    .ok()?;
    let text = unsafe {
        registration.QueryCurrentDefault(PCWSTR(wide(ext).as_ptr()), AT_FILEEXTENSION, AL_EFFECTIVE)
    }
    .ok()?;
    let result = unsafe { text.to_string() }.ok().filter(|s| !s.is_empty());
    unsafe {
        CoTaskMemFree(Some(text.0.cast()));
    }
    result
}
fn assoc_string(prog: &str, kind: ASSOCSTR) -> Option<String> {
    let name = wide(prog);
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_NOTRUNCATE,
            kind,
            PCWSTR(name.as_ptr()),
            PCWSTR::null(),
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut len,
        )
    }
    .ok()
    .ok()?;
    let n = buffer.iter().position(|v| *v == 0).unwrap_or(buffer.len());
    String::from_utf16(&buffer[..n])
        .ok()
        .filter(|s| !s.is_empty())
}
fn indirect(s: String) -> String {
    if !s.starts_with('@') {
        return s;
    }
    let mut buf = [0u16; 1024];
    if unsafe { SHLoadIndirectString(PCWSTR(wide(&s).as_ptr()), &mut buf, None) }.is_ok() {
        String::from_utf16_lossy(&buf[..buf.iter().position(|v| *v == 0).unwrap_or(buf.len())])
    } else {
        s
    }
}
fn details(prog: &str) -> (String, String) {
    let exe = assoc_string(prog, ASSOCSTR_EXECUTABLE)
        .or_else(|| {
            let c = read(
                HKEY_CLASSES_ROOT,
                &format!(r"{prog}\shell\open\command"),
                "",
            )?;
            if let Some(c) = c.strip_prefix('"') {
                Some(c.split('"').next()?.into())
            } else {
                Some(c.split_whitespace().next()?.into())
            }
        })
        .unwrap_or_default();
    let app = assoc_string(prog, ASSOCSTR_FRIENDLYAPPNAME)
        .or_else(|| {
            read(
                HKEY_CLASSES_ROOT,
                &format!(r"{prog}\Application"),
                "ApplicationName",
            )
            .map(indirect)
        })
        .or_else(|| read(HKEY_CLASSES_ROOT, prog, "FriendlyAppName").map(indirect))
        .or_else(|| read(HKEY_CLASSES_ROOT, prog, "").map(indirect))
        .unwrap_or_else(|| {
            Path::new(&exe)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(prog)
                .into()
        });
    (app, exe)
}
pub fn query_effective_assoc(ext: &str) -> EffectiveAssoc {
    let Some(ext) = normalize_extension(ext) else {
        return EffectiveAssoc::default();
    };
    let base = choice_path(&ext).unwrap();
    let uc = read_user(&format!(r"{base}\UserChoiceLatest\ProgId"), "ProgId")
        .or_else(|| read_user(&format!(r"{base}\UserChoice"), "ProgId"));
    let prog_id = effective_com(&ext)
        .or_else(|| uc.clone())
        .or_else(|| read_user(&format!(r"Software\Classes\{ext}"), ""))
        .or_else(|| read(HKEY_CLASSES_ROOT, &ext, ""))
        .unwrap_or_default();
    let (app_name, executable) = details(&prog_id);
    let from_user_choice = uc.is_some_and(|p| p.eq_ignore_ascii_case(&prog_id));
    EffectiveAssoc {
        prog_id,
        app_name,
        executable,
        from_user_choice,
        ucpd_protected: protected(&ext),
    }
}
fn names(key: &RegKey, subkeys: bool) -> Vec<String> {
    let mut out = Vec::new();
    for idx in 0..4096 {
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let s = unsafe {
            if subkeys {
                RegEnumKeyExW(
                    key.0,
                    idx,
                    Some(PWSTR(buf.as_mut_ptr())),
                    &mut n,
                    None,
                    None,
                    None,
                    None,
                )
            } else {
                RegEnumValueW(
                    key.0,
                    idx,
                    Some(PWSTR(buf.as_mut_ptr())),
                    &mut n,
                    None,
                    None,
                    None,
                    None,
                )
            }
        };
        if s == ERROR_NO_MORE_ITEMS {
            break;
        }
        if s != ERROR_SUCCESS {
            continue;
        }
        if let Ok(s) = String::from_utf16(&buf[..n as usize]) {
            out.push(s);
        }
    }
    out
}
pub fn detect_hijack_vendor(prog: &str, app: &str, exe: &str) -> String {
    let text = format!("{prog} {app} {exe}").to_ascii_lowercase();
    for (vendor, patterns) in [
        (
            "WPS/金山",
            &[
                "kwps",
                "ket.",
                "wpp.",
                "wps",
                "kingsoft",
                "wpsoffice",
                "金山",
            ] as &[&str],
        ),
        ("百度网盘", &["baidunetdisk", "baiduyun", "百度网盘"]),
        ("2345", &["2345"]),
        ("360", &["360pic", "360browser", "360zip"]),
        ("迅雷", &["xunlei", "thunder", "迅雷"]),
        (
            "影音软件",
            &[
                "iqiyi",
                "qqlive",
                "kugou",
                "kuwo",
                "youku",
                "爱奇艺",
                "优酷",
                "腾讯视频",
            ],
        ),
    ] {
        if patterns.iter().any(|p| text.contains(p)) {
            return vendor.into();
        }
    }
    String::new()
}
pub fn list_candidates(ext: &str) -> Vec<FileAssocCandidate> {
    let Some(ext) = normalize_extension(ext) else {
        return Vec::new();
    };
    let active = query_effective_assoc(&ext);
    let mut ids = Vec::<String>::new();
    let root = current_user_key().ok();
    let mut add = |id: String| {
        if is_valid_prog_id(&id)
            && ids.len() < 4096
            && !ids.iter().any(|p| p.eq_ignore_ascii_case(&id))
        {
            ids.push(id);
        }
    };
    if !active.prog_id.is_empty() {
        add(active.prog_id.clone());
    }
    let mut scans = vec![
        (HKEY_CLASSES_ROOT, format!(r"{ext}\OpenWithProgids")),
        (
            HKEY_CLASSES_ROOT,
            format!(r"SystemFileAssociations\{ext}\OpenWithProgids"),
        ),
    ];
    if let Some(ty) = read(HKEY_CLASSES_ROOT, &ext, "PerceivedType")
        .filter(|t| is_valid_prog_id(t) && !t.contains('\\'))
    {
        scans.push((
            HKEY_CLASSES_ROOT,
            format!(r"SystemFileAssociations\{ty}\OpenWithProgids"),
        ));
    }
    if let Some(root) = &root {
        scans.push((
            root.0,
            format!(r"{}\OpenWithProgids", choice_path(&ext).unwrap()),
        ));
    }
    for (root, path) in scans {
        if let Ok(Some(key)) = open(root, &path, KEY_READ) {
            for id in names(&key, false) {
                add(id);
            }
        }
    }
    for hive in [Some(HKEY_LOCAL_MACHINE), root.as_ref().map(|r| r.0)]
        .into_iter()
        .flatten()
    {
        if let Ok(Some(key)) = open(hive, r"SOFTWARE\RegisteredApplications", KEY_READ) {
            for app in names(&key, false) {
                if let Some(path) = string_key(&key, &app) {
                    if let Some(id) = read(hive, &format!(r"{path}\FileAssociations"), &ext) {
                        add(id);
                    }
                }
            }
        }
    }
    if let Some(root) = &root {
        if let Ok(Some(k)) = open(root.0, r"Software\Classes", KEY_READ) {
            for id in names(&k, true) {
                if id.starts_with("MSIToolkit.App.") {
                    add(id);
                }
            }
        }
    }
    let mut out = Vec::new();
    for id in ids {
        let is_current = id.eq_ignore_ascii_case(&active.prog_id);
        let command = format!(r"{id}\shell\open\command");
        if !is_current
            && read(HKEY_CLASSES_ROOT, &command, "").is_none()
            && read(HKEY_CLASSES_ROOT, &command, "DelegateExecute").is_none()
            && read(
                HKEY_CLASSES_ROOT,
                &format!(r"{id}\shell\open"),
                "DelegateExecute",
            )
            .is_none()
            && read(
                HKEY_CLASSES_ROOT,
                &format!(r"{id}\Application"),
                "AppUserModelID",
            )
            .is_none()
        {
            continue;
        }
        let (app_name, executable) = details(&id);
        let suspect_vendor = detect_hijack_vendor(&id, &app_name, &executable);
        let candidate = FileAssocCandidate {
            is_custom: id.starts_with("MSIToolkit.App."),
            prog_id: id,
            app_name,
            executable,
            is_current,
            hijack_suspect: !suspect_vendor.is_empty(),
            suspect_vendor,
        };
        if candidate.prog_id.starts_with("AppX")
            && out.iter().any(|c: &FileAssocCandidate| {
                c.prog_id.starts_with("AppX") && c.app_name == candidate.app_name
            })
        {
            continue;
        }
        let position = out
            .iter()
            .position(|c| candidate_order(&candidate, c).is_lt())
            .unwrap_or(out.len());
        if position < MAX_FILE_ASSOC_CANDIDATES {
            out.insert(position, candidate);
            out.truncate(MAX_FILE_ASSOC_CANDIDATES);
        }
    }
    out
}
fn candidate_order(a: &FileAssocCandidate, b: &FileAssocCandidate) -> std::cmp::Ordering {
    b.is_current
        .cmp(&a.is_current)
        .then(a.hijack_suspect.cmp(&b.hijack_suspect))
        .then_with(|| {
            a.app_name
                .bytes()
                .map(|b| b.to_ascii_lowercase())
                .cmp(b.app_name.bytes().map(|b| b.to_ascii_lowercase()))
        })
        .then_with(|| a.prog_id.cmp(&b.prog_id))
}
fn create(root: HKEY, path: &str) -> Result<RegKey, Diagnostic> {
    let mut k = HKEY::default();
    check(unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(wide(path).as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut k,
            None,
        )
    })?;
    Ok(RegKey(k))
}
fn write(k: &RegKey, name: &str, value: &str) -> Result<(), Diagnostic> {
    let bytes: Vec<u8> = wide(value).into_iter().flat_map(u16::to_le_bytes).collect();
    check(unsafe { RegSetValueExW(k.0, PCWSTR(wide(name).as_ptr()), None, REG_SZ, Some(&bytes)) })
}
pub fn register_custom_exe(
    ext: &str,
    exe: &str,
    display: Option<&str>,
) -> Result<(String, String), Diagnostic> {
    let base = choice_path(ext)?;
    if !is_valid_exe_path(exe)
        || exe.contains('"')
        || exe[2..].contains(':')
        || exe.contains("\\..\\")
    {
        return Err(Diagnostic::invalid(
            "file association",
            "请选择绝对路径的 .exe 程序",
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(0x00200000)
        .open(exe)
        .map_err(|e| Diagnostic::file("file association", e))?;
    let meta = file
        .metadata()
        .map_err(|e| Diagnostic::file("file association", e))?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return Err(Diagnostic::invalid(
            "file association",
            "程序必须为普通文件",
        ));
    }
    for parent in Path::new(exe).ancestors().skip(1) {
        if std::fs::symlink_metadata(parent).is_ok_and(|m| m.file_attributes() & 0x400 != 0) {
            return Err(Diagnostic::invalid(
                "file association",
                "程序路径包含重解析点",
            ));
        }
    }
    let app = display
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .unwrap_or_else(|| {
            Path::new(exe)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("应用")
        });
    let digest = super::md5_mini::md5(exe.to_ascii_lowercase().as_bytes());
    let slug: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    let id = format!("MSIToolkit.App.{slug}");
    let root = current_user_key()?;
    let path = format!(r"Software\Classes\{id}");
    let k = create(root.0, &path)?;
    write(&k, "", app)?;
    write(&k, "FriendlyAppName", app)?;
    write(
        &create(root.0, &format!(r"{path}\DefaultIcon"))?,
        "",
        &format!("\"{exe}\",0"),
    )?;
    write(
        &create(root.0, &format!(r"{path}\shell\open\command"))?,
        "",
        &format!("\"{exe}\" \"%1\""),
    )?;
    let k = create(root.0, &format!(r"{base}\OpenWithProgids"))?;
    check(unsafe { RegSetValueExW(k.0, PCWSTR(wide(&id).as_ptr()), None, REG_NONE, Some(&[])) })?;
    Ok((id, app.into()))
}
fn delete(root: HKEY, path: &str) -> Result<(), Diagnostic> {
    if let Some(key) = open(root, path, KEY_ENUMERATE_SUB_KEYS)? {
        for child in names(&key, true) {
            delete(root, &format!(r"{path}\{child}"))?;
        }
    }
    match unsafe { RegDeleteKeyW(root, PCWSTR(wide(path).as_ptr())) } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
        s => check(s),
    }
}
fn timestamp(k: &RegKey, minute: bool) -> Result<String, Diagnostic> {
    let mut ft = FILETIME::default();
    check(unsafe {
        RegQueryInfoKeyW(
            k.0,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&mut ft),
        )
    })?;
    let mut st = SYSTEMTIME::default();
    let mut normalized = FILETIME::default();
    unsafe { FileTimeToSystemTime(&ft, &mut st) }
        .map_err(|e| Diagnostic::windows("file association timestamp", e))?;
    if minute {
        st.wSecond = 0;
        st.wMilliseconds = 0;
    }
    unsafe { SystemTimeToFileTime(&st, &mut normalized) }
        .map_err(|e| Diagnostic::windows("file association timestamp", e))?;
    Ok(format!(
        "{:08x}{:08x}",
        normalized.dwHighDateTime, normalized.dwLowDateTime
    ))
}
pub(crate) struct LatestHashWriter {
    parent: RegKey,
    prog_key: RegKey,
    ext: String,
    prog: String,
    sid: String,
    machine: String,
}
pub(crate) fn prepare_latest_acl_hash(ext: &str) -> Result<Option<LatestHashWriter>, Diagnostic> {
    let base = choice_path(ext)?;
    let Some(prog_key) = open_user(&format!(r"{base}\UserChoiceLatest\ProgId"), KEY_READ)? else {
        return Ok(None);
    };
    let Some(prog) = string_key(&prog_key, "ProgId") else {
        return Ok(None);
    };
    let parent = open_user(
        &format!(r"{base}\UserChoiceLatest"),
        KEY_QUERY_VALUE | KEY_SET_VALUE,
    )?
    .ok_or_else(|| Diagnostic::new("file association", DiagnosticKind::ConflictDetected))?;
    let machine = read(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\SQMClient",
        "MachineId",
    )
    .ok_or_else(|| Diagnostic::invalid("file association", "未找到 MachineId"))?;
    Ok(Some(LatestHashWriter {
        parent,
        prog_key,
        ext: ext.into(),
        prog,
        sid: user_sid_string()?,
        machine,
    }))
}
impl LatestHashWriter {
    pub(crate) fn finish(self) -> Result<(), Diagnostic> {
        let ts = timestamp(&self.prog_key, false)?;
        let input = build_canonical_input(
            &self.ext,
            &ts,
            self.machine.trim_matches(['{', '}']),
            &self.prog,
            &self.sid,
        );
        let hash = compute_latest_hash(&input);
        if string_key(&self.parent, "Hash").as_deref() != Some(hash.as_str()) {
            write(&self.parent, "Hash", &hash)?;
        }
        Ok(())
    }
}

pub(crate) fn repair_classic_acl_hash(ext: &str, re_lock: bool) -> Result<(), Diagnostic> {
    let base = choice_path(ext)?;
    let Some(key) = open_user(&format!(r"{base}\UserChoice"), KEY_READ)? else {
        return Ok(());
    };
    let (Some(prog), Some(hash)) = (string_key(&key, "ProgId"), string_key(&key, "Hash")) else {
        return Ok(());
    };
    let expected = compute_classic_hash(ext, &user_sid_string()?, &prog, &timestamp(&key, true)?);
    if hash != expected {
        // Classic UserChoice's Windows SetValue-only deny must remain intact. A fresh
        // association write is necessary only when an ACL edit crosses its hash minute.
        drop(key);
        set_file_association(ext, &prog, re_lock)?;
    }
    Ok(())
}

pub fn set_file_association(ext: &str, prog: &str, re_lock: bool) -> Result<(), Diagnostic> {
    let ext = normalize_extension(ext)
        .ok_or_else(|| Diagnostic::invalid("file association", "扩展名无效"))?;
    if !is_valid_prog_id(prog) {
        return Err(Diagnostic::invalid("file association", "ProgId 无效"));
    }
    if protected(&ext) {
        return Err(
            Diagnostic::new("file association", DiagnosticKind::AccessDenied)
                .detail("此类型受 Windows UCPD 内核保护，请使用系统默认应用设置修改"),
        );
    }
    let was_locked = acl_lock::is_ext_acl_locked(&ext);
    let result = (|| {
        acl_lock::unlock_user_choice_keys(&ext)?;
        let base = choice_path(&ext)?;
        let root = current_user_key()?;
        let sid = user_sid_string()?;
        let classic = format!(r"{base}\UserChoice");
        let latest = format!(r"{base}\UserChoiceLatest");
        let use_latest = detect_hash_version() == 1 || open(root.0, &latest, KEY_READ)?.is_some();
        delete(root.0, &classic)?;
        let k = create(root.0, &classic)?;
        let ts = timestamp(&k, true)?;
        write(&k, "ProgId", prog)?;
        write(&k, "Hash", &compute_classic_hash(&ext, &sid, prog, &ts))?;
        if use_latest {
            delete(root.0, &latest)?;
            let k = create(root.0, &latest)?;
            let pk = create(k.0, "ProgId")?;
            write(&pk, "ProgId", prog)?;
            let ts = timestamp(&pk, false)?;
            let machine = read(
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Microsoft\SQMClient",
                "MachineId",
            )
            .ok_or_else(|| Diagnostic::invalid("file association", "未找到 MachineId"))?;
            let canonical =
                build_canonical_input(&ext, &ts, machine.trim_matches(['{', '}']), prog, &sid);
            write(&k, "Hash", &compute_latest_hash(&canonical))?;
        }
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
        if !query_effective_assoc(&ext)
            .prog_id
            .eq_ignore_ascii_case(prog)
        {
            return Err(
                Diagnostic::new("file association", DiagnosticKind::Rejected)
                    .detail("Windows 已重置默认应用，请在系统设置中选择应用"),
            );
        }
        Ok(())
    })()
    .map_err(|e| deny(&ext, e));
    if re_lock || (result.is_err() && was_locked) {
        let lock = acl_lock::lock_user_choice_keys(&ext);
        if result.is_ok() {
            lock?;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vendors_are_detected() {
        assert_eq!(detect_hijack_vendor("kwps.Document", "", ""), "WPS/金山");
        assert_eq!(
            detect_hijack_vendor("", "", "C:\\BaiduNetdisk\\viewer.exe"),
            "百度网盘"
        );
        assert!(detect_hijack_vendor("AppX123", "照片", "").is_empty());
    }
    #[test]
    fn synthetic_live_association_acl_and_guard_round_trip() {
        const EXT: &str = ".msilt_unit_probe";
        const PROG: &str = "MSIToolkit.UnitProbe";
        let root = current_user_key().unwrap();
        let base = choice_path(EXT).unwrap();
        let classes = format!(r"Software\Classes\{PROG}");
        assert!(
            open(root.0, &base, KEY_READ).unwrap().is_none(),
            "probe extension already exists; refuse to overwrite"
        );
        assert!(
            open(root.0, &classes, KEY_READ).unwrap().is_none(),
            "probe class already exists; refuse to overwrite"
        );
        struct Cleanup {
            root: RegKey,
            base: String,
            classes: String,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = acl_lock::unlock_user_choice_keys(EXT);
                delete(self.root.0, &self.base).expect("clean synthetic FileExts key");
                delete(self.root.0, &self.classes).expect("clean synthetic Classes key");
                unsafe {
                    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
                }
            }
        }
        let cleanup = Cleanup {
            root,
            base,
            classes,
        };
        let exe = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32\\notepad.exe");
        let key = create(cleanup.root.0, &cleanup.classes).unwrap();
        write(&key, "", "MSI synthetic probe").unwrap();
        write(
            &create(key.0, "shell\\open\\command").unwrap(),
            "",
            &format!("\"{}\" \"%1\"", exe.display()),
        )
        .unwrap();
        set_file_association(EXT, PROG, false).unwrap();
        let current = query_effective_assoc(EXT);
        assert!(current.prog_id.eq_ignore_ascii_case(PROG));
        assert!(current.from_user_choice);
        assert!(list_candidates(EXT).iter().any(|c| c.is_current));
        let pk = open_user(
            &format!(r"{}\UserChoiceLatest\ProgId", cleanup.base),
            KEY_READ,
        )
        .unwrap();
        let assert_latest_valid = || {
            if let Some(pk) = &pk {
                let machine = read(
                    HKEY_LOCAL_MACHINE,
                    r"SOFTWARE\Microsoft\SQMClient",
                    "MachineId",
                )
                .unwrap();
                let canonical = build_canonical_input(
                    EXT,
                    &timestamp(pk, false).unwrap(),
                    machine.trim_matches(['{', '}']),
                    PROG,
                    &user_sid_string().unwrap(),
                );
                assert_eq!(
                    read_user(&format!(r"{}\UserChoiceLatest", cleanup.base), "Hash").unwrap(),
                    compute_latest_hash(&canonical)
                );
            }
        };
        let acl_before = acl_lock::ace_snapshot(&format!(r"{}\UserChoice", cleanup.base));
        assert!(acl_lock::lock_user_choice_keys(EXT).unwrap());
        assert_latest_valid();
        assert!(
            acl_lock::is_ext_acl_locked(EXT),
            "guard config did not retain the synthetic ACL lock"
        );
        assert!(open_user(&format!(r"{}\UserChoice", cleanup.base), KEY_SET_VALUE).is_err());
        acl_lock::unlock_user_choice_keys(EXT).unwrap();
        assert_latest_valid();
        assert!(!acl_lock::is_ext_acl_locked(EXT));
        assert_eq!(
            acl_lock::ace_snapshot(&format!(r"{}\UserChoice", cleanup.base)),
            acl_before,
            "unlock changed an existing Windows ACE"
        );
        let mut cfg = FileAssocGuardConfig {
            pinned: vec![FileAssocPinnedRule {
                ext: EXT.into(),
                prog_id: PROG.into(),
                app_name: "MSI synthetic probe".into(),
            }],
            ..Default::default()
        };
        // Delete only this synthetic association to simulate a hijacking process.
        delete(cleanup.root.0, &format!(r"{}\UserChoice", cleanup.base)).unwrap();
        delete(
            cleanup.root.0,
            &format!(r"{}\UserChoiceLatest", cleanup.base),
        )
        .unwrap();
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
        let outcome = super::super::enforce_locked_rules(&mut cfg, 1);
        assert!(outcome.changed);
        assert_eq!(outcome.restored, 1);
        assert_eq!(cfg.blocked_total, 1);
        assert!(cfg.recent_events[0].restored);
        let outcome = super::super::enforce_locked_rules(&mut cfg, 2);
        assert!(!outcome.changed);
        super::super::execute_action(
            &mut cfg,
            FileAssocAction::SetGuardConfig {
                enabled: true,
                acl_lock: false,
            },
            3,
        )
        .unwrap();
        assert!(!acl_lock::is_ext_acl_locked(EXT));
        assert_eq!(cfg.pinned.len(), 1);
        super::super::execute_action(
            &mut cfg,
            FileAssocAction::SetGuardConfig {
                enabled: true,
                acl_lock: true,
            },
            4,
        )
        .unwrap();
        assert!(acl_lock::is_ext_acl_locked(EXT));
        assert!(
            query_effective_assoc(EXT)
                .prog_id
                .eq_ignore_ascii_case(PROG)
        );
        super::super::execute_action(
            &mut cfg,
            FileAssocAction::SetGuardConfig {
                enabled: false,
                acl_lock: true,
            },
            5,
        )
        .unwrap();
        assert!(!acl_lock::is_ext_acl_locked(EXT));
        drop(cleanup);
        assert!(
            open_user(&choice_path(EXT).unwrap(), KEY_READ)
                .unwrap()
                .is_none()
        );
        assert!(open_user(&classes_path(), KEY_READ).unwrap().is_none());
        fn classes_path() -> String {
            format!(r"Software\Classes\{PROG}")
        }
    }
}
