use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

pub struct ThumbnailManager {
    cache: Arc<Mutex<HashMap<PathBuf, PathBuf>>>,
    pending: Arc<Mutex<HashSet<PathBuf>>>,
    updated: Arc<AtomicBool>,
    tx: Sender<PathBuf>,
}

impl ThumbnailManager {
    pub fn new() -> Self {
        let cache = Arc::new(Mutex::new(HashMap::new()));
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let updated = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<PathBuf>();

        let cache_dir = std::env::temp_dir().join("rfe_thumbs");
        let _ = std::fs::create_dir_all(&cache_dir);

        let cache_bg = cache.clone();
        let pending_bg = pending.clone();
        let updated_bg = updated.clone();

        thread::spawn(move || {
            #[cfg(target_os = "windows")]
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
                );
            }

            while let Ok(video_path) = rx.recv() {
                let out_path = thumb_cache_path(&cache_dir, &video_path);
                let ok = if out_path.exists() {
                    true
                } else {
                    extract_shell_thumbnail(&video_path, &out_path)
                };

                if ok {
                    if let Ok(mut map) = cache_bg.lock() {
                        map.insert(video_path.clone(), out_path);
                    }
                    updated_bg.store(true, Ordering::Release);
                }

                if let Ok(mut p) = pending_bg.lock() {
                    p.remove(&video_path);
                }
            }

            #[cfg(target_os = "windows")]
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        });

        Self {
            cache,
            pending,
            updated,
            tx,
        }
    }

    pub fn get_or_request(&self, path: &Path) -> Option<PathBuf> {
        if let Ok(map) = self.cache.lock() {
            if let Some(found) = map.get(path) {
                return Some(found.clone());
            }
        }
        if let Ok(mut p) = self.pending.lock() {
            if p.insert(path.to_path_buf()) {
                let _ = self.tx.send(path.to_path_buf());
            }
        }
        None
    }

    pub fn take_updated(&self) -> bool {
        self.updated.swap(false, Ordering::AcqRel)
    }

    /// Clears in-memory thumbnail mappings and pending queue when changing folders
    /// so RAM does not accumulate across large media directories.
    pub fn clear_cache(&self) {
        if let Ok(mut map) = self.cache.lock() {
            map.clear();
            map.shrink_to_fit();
        }
        if let Ok(mut p) = self.pending.lock() {
            p.clear();
            p.shrink_to_fit();
        }
    }
}

/// Asks Windows to trim unused working-set RAM pages (equivalent to EmptyWorkingSet).
#[cfg(target_os = "windows")]
pub fn trim_process_memory() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn trim_process_memory() {}

fn thumb_cache_path(cache_dir: &Path, path: &Path) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(path) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            modified.hash(&mut hasher);
        }
    }
    cache_dir.join(format!("{:016x}.png", hasher.finish()))
}

#[cfg(target_os = "windows")]
fn extract_shell_thumbnail(src: &Path, dst_png: &Path) -> bool {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GetDIBits, GetObjectW,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
        SIIGBF_THUMBNAILONLY,
    };
    use windows::core::PCWSTR;

    let wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let factory: IShellItemImageFactory =
        match unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) } {
            Ok(f) => f,
            Err(_) => return false,
        };

    let size = SIZE { cx: 256, cy: 256 };
    // Try thumbnail first (for videos, SVG, PDF, Office docs), then fall back to native Windows Shell icon (for EXE, LNK, ZIP, etc.)
    let hbitmap = match unsafe {
        factory.GetImage(size, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK)
    }
    .or_else(|_| unsafe { factory.GetImage(size, SIIGBF_BIGGERSIZEOK) })
    {
        Ok(b) => b,
        Err(_) => return false,
    };

    let mut bmp = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            hbitmap.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut _ as *mut c_void),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        unsafe {
            let _ = DeleteObject(hbitmap.into());
        }
        return false;
    }

    let w = bmp.bmWidth as u32;
    let h = bmp.bmHeight as u32;

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bmp.bmWidth,
            biHeight: -bmp.bmHeight, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut pixels = vec![0u8; (w * h * 4) as usize];
    let hdc = unsafe { CreateCompatibleDC(None) };
    if hdc.is_invalid() {
        unsafe {
            let _ = DeleteObject(hbitmap.into());
        }
        return false;
    }

    let scanlines = unsafe {
        GetDIBits(
            hdc,
            hbitmap,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };

    unsafe {
        let _ = DeleteDC(hdc);
        let _ = DeleteObject(hbitmap.into());
    }

    if scanlines == 0 {
        return false;
    }

    // Convert BGRA -> RGBA. Only force opaque alpha if the entire bitmap has alpha == 0
    // (some video thumbnail codecs output 0 alpha for opaque frames, whereas shell icons use real alpha).
    let all_alpha_zero = pixels.chunks_exact(4).all(|px| px[3] == 0);
    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2);
        if all_alpha_zero {
            px[3] = 255;
        }
    }

    image::save_buffer(dst_png, &pixels, w, h, image::ColorType::Rgba8).is_ok()
}

#[cfg(not(target_os = "windows"))]
fn extract_shell_thumbnail(_src: &Path, _dst_png: &Path) -> bool {
    false
}
