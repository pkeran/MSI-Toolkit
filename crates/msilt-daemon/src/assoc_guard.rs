use crate::{
    iocp::{Port, WAKE_ASSOC},
    security::Impersonation,
    win::{os_error, own, raw},
};
use std::{
    io,
    os::windows::io::OwnedHandle,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{Registry::*, SystemInformation::GetTickCount64, Threading::*},
    },
    core::w,
};

pub(crate) struct AssocWatcher {
    stop: Option<Arc<OwnedHandle>>,
    worker: Option<JoinHandle<()>>,
    pub(crate) suppression: Arc<AtomicU64>,
    port: Port,
    token: Arc<OwnedHandle>,
}
impl AssocWatcher {
    pub(crate) fn new(port: &Port, token: Arc<OwnedHandle>) -> Self {
        Self {
            stop: None,
            worker: None,
            suppression: Arc::default(),
            port: port.clone(),
            token,
        }
    }
    pub(crate) fn set_active(&mut self, active: bool) -> io::Result<()> {
        if !active {
            self.stop();
            return Ok(());
        }
        if self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return Ok(());
        }
        self.stop();
        let stop =
            Arc::new(unsafe { own(CreateEventW(None, true, false, None).map_err(os_error)?) });
        let thread_stop = stop.clone();
        let token = self.token.clone();
        let port = self.port.clone();
        let suppression = self.suppression.clone();
        let worker = thread::Builder::new()
            .name("msilt-assoc-watch".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                if let Err(e) = watch(&thread_stop, &token, &port, &suppression) {
                    eprintln!("msilt-daemon: association watcher: {e}");
                }
            })?;
        self.stop = Some(stop);
        self.worker = Some(worker);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(stop) = &self.stop {
            let _ = unsafe { SetEvent(raw(stop)) };
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.stop = None;
    }
}
impl Drop for AssocWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}
pub(crate) fn suppress(deadline: &AtomicU64) {
    deadline.store(
        unsafe { GetTickCount64() }.saturating_add(600),
        Ordering::Release,
    );
}

fn watch(
    stop: &OwnedHandle,
    token: &OwnedHandle,
    port: &Port,
    suppression: &AtomicU64,
) -> io::Result<()> {
    let _user = Impersonation::user(token)?;
    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
    let mut root = HKEY::default();
    unsafe { RegOpenCurrentUser(KEY_READ.0, &mut root) }
        .ok()
        .map_err(os_error)?;
    let root = Key(root);
    let mut key = HKEY::default();
    unsafe {
        RegOpenKeyExW(
            root.0,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts"),
            None,
            KEY_NOTIFY | KEY_READ,
            &mut key,
        )
    }
    .ok()
    .map_err(os_error)?;
    let key = Key(key);
    let event = unsafe { own(CreateEventW(None, false, false, None).map_err(os_error)?) };
    loop {
        unsafe {
            RegNotifyChangeKeyValue(
                key.0,
                true,
                REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_SECURITY,
                Some(raw(&event)),
                true,
            )
        }
        .ok()
        .map_err(os_error)?;
        let wake = unsafe { WaitForMultipleObjects(&[raw(stop), raw(&event)], false, INFINITE) };
        if wake == WAIT_OBJECT_0 {
            return Ok(());
        }
        if wake != WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
            return Err(io::Error::last_os_error());
        }
        if unsafe { WaitForSingleObject(raw(stop), 150) } != WAIT_TIMEOUT {
            return Ok(());
        }
        let now = unsafe { GetTickCount64() };
        let deadline = suppression.load(Ordering::Acquire);
        if deadline > now
            && unsafe { WaitForSingleObject(raw(stop), (deadline - now).min(600) as u32) }
                != WAIT_TIMEOUT
        {
            return Ok(());
        }
        port.post(WAKE_ASSOC)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inactive_watcher_allocates_no_kernel_handles_or_worker() {
        let port = Port::new().unwrap();
        let token = unsafe { own(CreateEventW(None, true, false, None).unwrap()) };
        let mut watcher = AssocWatcher::new(&port, Arc::new(token));
        watcher.set_active(false).unwrap();
        assert!(watcher.stop.is_none());
        assert!(watcher.worker.is_none());
    }
}
