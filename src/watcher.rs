use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

pub struct DirWatcher {
    stop_flag: Arc<AtomicBool>,
    dirty_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl DirWatcher {
    pub fn watch(dir: PathBuf) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let dirty_flag = Arc::new(AtomicBool::new(false));

        let stop_clone = stop_flag.clone();
        let dirty_clone = dirty_flag.clone();

        let handle = thread::spawn(move || {
            #[cfg(target_os = "windows")]
            watch_windows(&dir, &stop_clone, &dirty_clone);
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (dir, stop_clone, dirty_clone);
            }
        });

        Self {
            stop_flag,
            dirty_flag,
            handle: Some(handle),
        }
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty_flag.swap(false, Ordering::AcqRel)
    }
}

impl Drop for DirWatcher {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        // Thread exits within <= 400ms wait timeout; detach cleanly so UI never blocks
        let _ = self.handle.take();
    }
}

#[cfg(target_os = "windows")]
fn watch_windows(dir: &PathBuf, stop: &AtomicBool, dirty: &AtomicBool) {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
    use windows::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification, FindFirstChangeNotificationW,
        FindNextChangeNotification,
    };
    use windows::Win32::System::Threading::WaitForSingleObject;
    use windows::core::PCWSTR;

    let wide: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let flags = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;

    let Ok(handle) = (unsafe { FindFirstChangeNotificationW(PCWSTR(wide.as_ptr()), false, flags) })
    else {
        return;
    };
    if handle == INVALID_HANDLE_VALUE {
        return;
    }

    while !stop.load(Ordering::Acquire) {
        let wait = unsafe { WaitForSingleObject(handle, 400) };
        if wait == WAIT_OBJECT_0 {
            dirty.store(true, Ordering::Release);
            if unsafe { FindNextChangeNotification(handle) }.is_err() {
                break;
            }
        }
    }

    let _ = unsafe { FindCloseChangeNotification(handle) };
}
