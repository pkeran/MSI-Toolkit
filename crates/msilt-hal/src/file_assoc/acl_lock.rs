//! Preserve every existing ACE while editing only the explicit current-user write lock.
use super::registry::{check, choice_path, open_user, wide};
use crate::{
    Diagnostic, DiagnosticKind,
    disabler::{RegKey, user_sid_string},
};
use windows::{
    Win32::{
        Foundation::*,
        Security::{Authorization::*, *},
        System::Registry::*,
    },
    core::PCWSTR,
};

const MASK: u32 = 0x0001_0006;
struct Allocation(HLOCAL);
impl Drop for Allocation {
    fn drop(&mut self) {
        unsafe {
            LocalFree(Some(self.0));
        }
    }
}

fn edit(key: &RegKey, lock: Option<bool>, criteria: u32) -> Result<bool, Diagnostic> {
    let sid_text = wide(&user_sid_string()?);
    let mut sid = PSID::default();
    unsafe { ConvertStringSidToSidW(PCWSTR(sid_text.as_ptr()), &mut sid) }
        .map_err(|e| Diagnostic::windows("file association ACL", e))?;
    let _sid = Allocation(HLOCAL(sid.0));
    let mut acl = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    check(unsafe {
        GetSecurityInfo(
            HANDLE(key.0.0),
            SE_REGISTRY_KEY,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut acl),
            None,
            Some(&mut sd),
        )
    })?;
    let _sd = Allocation(HLOCAL(sd.0));
    // A null DACL grants unrestricted access; do not convert it into a deny-only DACL.
    if acl.is_null() {
        return Ok(false);
    }
    let old = unsafe { *acl };
    let mut entries = Vec::new();
    let mut found = false;
    for i in 0..old.AceCount as u32 {
        let mut ptr = std::ptr::null_mut();
        unsafe { GetAce(acl, i, &mut ptr) }
            .map_err(|e| Diagnostic::windows("file association ACL", e))?;
        let header = unsafe { &*ptr.cast::<ACE_HEADER>() };
        let bytes =
            unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), header.AceSize as usize) };
        let explicit = header.AceType == 1
            && header.AceFlags & 0x10 == 0
            && bytes.len() >= 16
            && unsafe { EqualSid(PSID(ptr.cast::<u8>().add(8).cast()), sid) }.is_ok();
        let mask = if bytes.len() >= 8 {
            u32::from_le_bytes(bytes[4..8].try_into().unwrap())
        } else {
            0
        };
        let ours = explicit && mask & (0x10000 | KEY_CREATE_SUB_KEY.0) != 0;
        found |= if lock == Some(true) || criteria == MASK {
            explicit && mask & MASK == MASK
        } else {
            explicit && mask & criteria != 0
        };
        if !(ours && lock == Some(false)) {
            entries.push(bytes.to_vec());
        }
    }
    let Some(lock) = lock else {
        return Ok(found);
    };
    if lock == found {
        return Ok(found);
    }
    let size = size_of::<ACL>()
        + entries.iter().map(Vec::len).sum::<usize>()
        + if lock {
            8 + unsafe { GetLengthSid(sid) } as usize
        } else {
            0
        };
    let mut buffer = vec![0u32; size.div_ceil(4)];
    let new = buffer.as_mut_ptr().cast::<ACL>();
    unsafe { InitializeAcl(new, size as u32, ACE_REVISION(old.AclRevision as u32)) }
        .map_err(|e| Diagnostic::windows("file association ACL", e))?;
    if lock {
        unsafe {
            AddAccessDeniedAceEx(
                new,
                ACE_REVISION(old.AclRevision as u32),
                ACE_FLAGS(0),
                MASK,
                sid,
            )
        }
        .map_err(|e| Diagnostic::windows("file association ACL", e))?;
    }
    for entry in entries {
        unsafe {
            AddAce(
                new,
                ACE_REVISION(old.AclRevision as u32),
                u32::MAX,
                entry.as_ptr().cast(),
                entry.len() as u32,
            )
        }
        .map_err(|e| Diagnostic::windows("file association ACL", e))?;
    }
    check(unsafe {
        SetSecurityInfo(
            HANDLE(key.0.0),
            SE_REGISTRY_KEY,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(new),
            None,
        )
    })?;
    Ok(lock)
}

fn keys(ext: &str) -> Result<Vec<String>, Diagnostic> {
    let base = choice_path(ext)?;
    Ok(
        ["UserChoice", "UserChoiceLatest", "UserChoiceLatest\\ProgId"]
            .map(|s| format!("{base}\\{s}"))
            .to_vec(),
    )
}
pub fn lock_user_choice_keys(ext: &str) -> Result<bool, Diagnostic> {
    let mut any = false;
    let mut all = true;
    for path in keys(ext)? {
        if let Some(key) = open_user(&path, REG_SAM_FLAGS(0x20000))? {
            any = true;
            all &= edit(&key, None, MASK)?;
        }
    }
    if any && all {
        return Ok(true);
    }
    if is_ext_acl_locked(ext) {
        unlock_user_choice_keys(ext)?;
    }
    // Parent ACL propagation changes the ProgId child's timestamp. Retain the granted
    // value handle so its latest hash can be refreshed after all surgical ACL edits.
    let writer = match super::registry::prepare_latest_acl_hash(ext) {
        Ok(writer) => writer,
        Err(e) if e.kind == DiagnosticKind::AccessDenied => {
            super::registry::note_access_denied(ext);
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    let mut locked = false;
    for path in keys(ext)? {
        match open_user(&path, REG_SAM_FLAGS(0x0006_0000))
            .and_then(|k| k.map(|k| edit(&k, Some(true), MASK)).transpose())
        {
            Ok(Some(v)) => locked |= v,
            Ok(None) => {}
            Err(e) if e.kind == DiagnosticKind::AccessDenied => {
                super::registry::note_access_denied(ext);
                let _ = unlock_user_choice_keys(ext);
                return Ok(false);
            }
            Err(e) => {
                let _ = unlock_user_choice_keys(ext);
                return Err(e);
            }
        }
    }
    let refresh: Result<(),Diagnostic> = (|| {
        if let Some(writer) = writer {
            writer.finish()?;
        }
        if locked {
            super::registry::repair_classic_acl_hash(ext, true)?;
        }
        Ok(())
    })();
    if let Err(e) = refresh {
        let _ = unlock_user_choice_keys(ext);
        if e.kind == DiagnosticKind::AccessDenied {
            super::registry::note_access_denied(ext);
            return Ok(false);
        }
        return Err(e);
    }
    Ok(locked)
}
pub fn unlock_user_choice_keys(ext: &str) -> Result<(), Diagnostic> {
    let mut error = None;
    let mut changed = false;
    for path in keys(ext)? {
        let result = (|| {
            let Some(key) = open_user(&path, REG_SAM_FLAGS(0x0002_0000))? else {
                return Ok(());
            };
            if !edit(&key, None, 0x10000 | KEY_CREATE_SUB_KEY.0)? {
                return Ok(());
            }
            let key = open_user(&path, REG_SAM_FLAGS(0x0006_0000))?.ok_or_else(|| {
                Diagnostic::new("file association ACL", DiagnosticKind::ConflictDetected)
            })?;
            edit(&key, Some(false), 0x10000 | KEY_CREATE_SUB_KEY.0)?;
            changed = true;
            Ok(())
        })();
        if let Err(e) = result {
            error.get_or_insert(e);
        }
    }
    if changed && error.is_none() {
        if let Some(writer) = super::registry::prepare_latest_acl_hash(ext)? {
            writer.finish()?;
        }
        super::registry::repair_classic_acl_hash(ext, false)?;
    }
    error.map_or(Ok(()), Err)
}
pub fn is_ext_acl_locked(ext: &str) -> bool {
    let Ok(base) = choice_path(ext) else {
        return false;
    };
    for name in ["UserChoiceLatest", "UserChoice"] {
        if let Ok(Some(k)) = open_user(&format!("{base}\\{name}"), REG_SAM_FLAGS(0x20000)) {
            return edit(&k, None, 0x10000).unwrap_or(false);
        }
    }
    false
}
pub fn unlock_all_known_locks(exts: &[String]) {
    for ext in exts {
        let _ = unlock_user_choice_keys(ext);
    }
}

#[cfg(test)]
pub(super) fn ace_snapshot(path: &str) -> Vec<Vec<u8>> {
    let key = open_user(path, REG_SAM_FLAGS(0x20000)).unwrap().unwrap();
    let mut acl = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    check(unsafe {
        GetSecurityInfo(
            HANDLE(key.0.0),
            SE_REGISTRY_KEY,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut acl),
            None,
            Some(&mut sd),
        )
    })
    .unwrap();
    let _sd = Allocation(HLOCAL(sd.0));
    let mut entries = Vec::new();
    for i in 0..unsafe { (*acl).AceCount } as u32 {
        let mut ptr = std::ptr::null_mut();
        unsafe { GetAce(acl, i, &mut ptr) }.unwrap();
        let n = unsafe { (*ptr.cast::<ACE_HEADER>()).AceSize };
        entries.push(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), n as usize) }.to_vec());
    }
    entries
}
