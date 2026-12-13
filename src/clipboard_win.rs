use std::path::PathBuf;

/// Write file paths to the Windows OS clipboard in CF_HDROP format so users can
/// Ctrl+V directly into Windows Explorer, Desktop, Discord, WhatsApp, Chrome, etc.
pub fn set_clipboard_files(paths: &[PathBuf], is_cut: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, POINT};
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW,
            SetClipboardData,
        };
        use windows::Win32::System::Memory::{
            GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
        };
        use windows::Win32::System::Ole::CF_HDROP;
        use windows::Win32::UI::Shell::DROPFILES;
        use windows::core::PCWSTR;

        if paths.is_empty() {
            return Ok(());
        }

        // Build UTF-16 double-null-terminated file list
        let mut wide_list: Vec<u16> = Vec::new();
        for p in paths {
            wide_list.extend(p.as_os_str().encode_wide());
            wide_list.push(0);
        }
        wide_list.push(0);

        let drop_header_size = std::mem::size_of::<DROPFILES>();
        let total_bytes = drop_header_size + wide_list.len() * std::mem::size_of::<u16>();

        unsafe {
            OpenClipboard(None).map_err(|e| format!("OpenClipboard failed: {}", e))?;
            let _ = EmptyClipboard();

            let hmem: HGLOBAL = match GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes) {
                Ok(h) => h,
                Err(e) => {
                    let _ = CloseClipboard();
                    return Err(format!("GlobalAlloc failed: {}", e));
                }
            };

            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                let _ = CloseClipboard();
                return Err("GlobalLock failed".to_string());
            }

            let header = DROPFILES {
                pFiles: drop_header_size as u32,
                pt: POINT { x: 0, y: 0 },
                fNC: false.into(),
                fWide: true.into(),
            };
            std::ptr::copy_nonoverlapping(
                &header as *const DROPFILES as *const u8,
                ptr as *mut u8,
                drop_header_size,
            );
            std::ptr::copy_nonoverlapping(
                wide_list.as_ptr() as *const u8,
                (ptr as *mut u8).add(drop_header_size),
                wide_list.len() * 2,
            );
            let _ = GlobalUnlock(hmem);

            if SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hmem.0))).is_err() {
                let _ = GlobalFree(Some(hmem));
                let _ = CloseClipboard();
                return Err("SetClipboardData(CF_HDROP) failed".to_string());
            }

            // Set Preferred DropEffect (DROPEFFECT_COPY = 1, DROPEFFECT_MOVE = 2)
            let fmt_name: Vec<u16> = "Preferred DropEffect\0".encode_utf16().collect();
            let effect_fmt = RegisterClipboardFormatW(PCWSTR(fmt_name.as_ptr()));
            if effect_fmt != 0 {
                if let Ok(heff) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4) {
                    let eptr = GlobalLock(heff);
                    if !eptr.is_null() {
                        let effect: u32 = if is_cut { 2 } else { 1 };
                        std::ptr::copy_nonoverlapping(
                            &effect as *const u32 as *const c_void,
                            eptr,
                            4,
                        );
                        let _ = GlobalUnlock(heff);
                        if SetClipboardData(effect_fmt, Some(HANDLE(heff.0))).is_err() {
                            let _ = GlobalFree(Some(heff));
                        }
                    } else {
                        let _ = GlobalFree(Some(heff));
                    }
                }
            }

            let _ = CloseClipboard();
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (paths, is_cut);
        Ok(())
    }
}

/// Read file paths from the Windows OS clipboard (CF_HDROP) so users can
/// Ctrl+C in Windows Explorer / Desktop and Ctrl+V directly into RFE.
/// Returns Some((paths, is_cut)) if CF_HDROP is present.
pub fn get_clipboard_files() -> Option<(Vec<PathBuf>, bool)> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
            RegisterClipboardFormatW,
        };
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        use windows::Win32::System::Ole::CF_HDROP;
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
        use windows::core::PCWSTR;

        unsafe {
            if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_err() {
                return None;
            }
            if OpenClipboard(None).is_err() {
                return None;
            }

            let mut paths = Vec::new();
            let mut is_cut = false;

            if let Ok(handle) = GetClipboardData(CF_HDROP.0 as u32) {
                let hdrop = HDROP(handle.0);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None);
                    if len > 0 {
                        let mut buf = vec![0u16; (len + 1) as usize];
                        let written = DragQueryFileW(hdrop, i, Some(&mut buf));
                        if written > 0 {
                            let s = String::from_utf16_lossy(&buf[..written as usize]);
                            paths.push(PathBuf::from(s));
                        }
                    }
                }
            }

            let fmt_name: Vec<u16> = "Preferred DropEffect\0".encode_utf16().collect();
            let effect_fmt = RegisterClipboardFormatW(PCWSTR(fmt_name.as_ptr()));
            if effect_fmt != 0 {
                if let Ok(ehandle) = GetClipboardData(effect_fmt) {
                    let hmem = HGLOBAL(ehandle.0);
                    let ptr = GlobalLock(hmem);
                    if !ptr.is_null() {
                        let effect = *(ptr as *const u32);
                        is_cut = (effect & 2) != 0;
                        let _ = GlobalUnlock(hmem);
                    }
                }
            }

            let _ = CloseClipboard();

            if paths.is_empty() {
                None
            } else {
                Some((paths, is_cut))
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}
