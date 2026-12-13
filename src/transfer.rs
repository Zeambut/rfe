use crate::fs_ops;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct TransferSnapshot {
    pub is_move: bool,
    pub item_count: usize,
    pub current_file: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub speed_bps: f64,
    pub finished: bool,
    pub error: Option<String>,
    pub cancelled: bool,
    pub completed_moves: Vec<(PathBuf, PathBuf)>,
}

impl TransferSnapshot {
    pub fn ratio(&self) -> f32 {
        if self.bytes_total == 0 {
            if self.finished { 1.0 } else { 0.0 }
        } else {
            (self.bytes_done as f64 / self.bytes_total as f64).clamp(0.0, 1.0) as f32
        }
    }

    pub fn percent(&self) -> u32 {
        (self.ratio() * 100.0).round() as u32
    }

    pub fn speed_label(&self) -> String {
        if self.speed_bps <= 1.0 {
            return String::new();
        }
        format!("{}/s", fs_ops::format_bytes(self.speed_bps as u64))
    }
}

pub struct TransferJob {
    state: Arc<Mutex<TransferSnapshot>>,
    cancel_flag: Arc<AtomicBool>,
}

impl TransferJob {
    pub fn start(sources: Vec<PathBuf>, dest_dir: PathBuf, is_move: bool) -> Self {
        let initial = TransferSnapshot {
            is_move,
            item_count: sources.len(),
            current_file: "Calculating...".to_string(),
            bytes_done: 0,
            bytes_total: 0,
            speed_bps: 0.0,
            finished: false,
            error: None,
            cancelled: false,
            completed_moves: Vec::new(),
        };

        let state = Arc::new(Mutex::new(initial));
        let cancel_flag = Arc::new(AtomicBool::new(false));

        let state_bg = state.clone();
        let cancel_bg = cancel_flag.clone();

        thread::spawn(move || {
            run_transfer(sources, dest_dir, is_move, state_bg, cancel_bg);
        });

        Self { state, cancel_flag }
    }

    pub fn snapshot(&self) -> TransferSnapshot {
        self.state.lock().unwrap().clone()
    }

    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::Release);
    }
}

fn run_transfer(
    sources: Vec<PathBuf>,
    dest_dir: PathBuf,
    is_move: bool,
    state: Arc<Mutex<TransferSnapshot>>,
    cancel: Arc<AtomicBool>,
) {
    let total_bytes: u64 = sources.iter().map(|p| compute_size(p)).sum();
    if let Ok(mut s) = state.lock() {
        s.bytes_total = total_bytes;
    }

    let started = Instant::now();
    let mut bytes_done: u64 = 0;
    let mut last_ui_update = Instant::now();
    // Single reusable 4 MB buffer for the entire transfer job (minimizes syscalls & heap churn)
    let mut io_buf = vec![0u8; 4 * 1024 * 1024];

    for src in sources {
        if cancel.load(Ordering::Acquire) {
            if let Ok(mut s) = state.lock() {
                s.cancelled = true;
                s.finished = true;
            }
            return;
        }

        // Prevent moving/copying a folder into itself
        if src.is_dir() && dest_dir.starts_with(&src) {
            if let Ok(mut s) = state.lock() {
                s.error = Some("Cannot copy or move a folder into itself".to_string());
                s.finished = true;
            }
            return;
        }

        let Some(file_name) = src.file_name() else {
            continue;
        };
        let dest = fs_ops::unique_destination(&dest_dir, file_name.to_string_lossy().as_ref());

        if let Ok(mut s) = state.lock() {
            s.current_file = file_name.to_string_lossy().to_string();
        }

        // Fast atomic rename for same-volume move
        if is_move && fs::rename(&src, &dest).is_ok() {
            if let Ok(mut s) = state.lock() {
                s.completed_moves.push((src.clone(), dest.clone()));
            }
            bytes_done = bytes_done.saturating_add(compute_size(&dest));
            update_progress(&state, bytes_done, started);
            continue;
        }

        let res = if src.is_dir() {
            copy_dir_stream(
                &src,
                &dest,
                &state,
                &cancel,
                &mut bytes_done,
                started,
                &mut last_ui_update,
                &mut io_buf,
            )
        } else {
            copy_file_stream(
                &src,
                &dest,
                &state,
                &cancel,
                &mut bytes_done,
                started,
                &mut last_ui_update,
                &mut io_buf,
            )
        };

        if let Err(err) = res {
            if let Ok(mut s) = state.lock() {
                if cancel.load(Ordering::Acquire) {
                    s.cancelled = true;
                } else {
                    s.error = Some(err);
                }
                s.finished = true;
            }
            return;
        }

        if is_move {
            let cleanup = if src.is_dir() {
                fs::remove_dir_all(&src)
            } else {
                fs::remove_file(&src)
            };
            if let Err(e) = cleanup {
                if let Ok(mut s) = state.lock() {
                    s.error = Some(format!("Move cleanup failed: {}", e));
                    s.finished = true;
                }
                return;
            }
            if let Ok(mut s) = state.lock() {
                s.completed_moves.push((src.clone(), dest.clone()));
            }
        }
    }

    if let Ok(mut s) = state.lock() {
        s.bytes_done = s.bytes_total.max(bytes_done);
        s.finished = true;
    }
}

fn compute_size(path: &Path) -> u64 {
    if path.is_file() {
        return fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    let mut sum = 0u64;
    if let Ok(rd) = fs::read_dir(path) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                sum = sum.saturating_add(compute_size(&p));
            } else {
                sum = sum.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
            }
        }
    }
    sum
}

fn copy_dir_stream(
    src: &Path,
    dst: &Path,
    state: &Arc<Mutex<TransferSnapshot>>,
    cancel: &AtomicBool,
    bytes_done: &mut u64,
    started: Instant,
    last_ui_update: &mut Instant,
    io_buf: &mut [u8],
) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Failed to create {}: {}", dst.display(), e))?;
    let rd = fs::read_dir(src).map_err(|e| format!("Failed to read {}: {}", src.display(), e))?;
    for entry_res in rd {
        if cancel.load(Ordering::Acquire) {
            return Err("Cancelled".to_string());
        }
        let entry = entry_res.map_err(|e| e.to_string())?;
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_stream(&p, &target, state, cancel, bytes_done, started, last_ui_update, io_buf)?;
        } else {
            copy_file_stream(&p, &target, state, cancel, bytes_done, started, last_ui_update, io_buf)?;
        }
    }
    Ok(())
}

fn copy_file_stream(
    src: &Path,
    dst: &Path,
    state: &Arc<Mutex<TransferSnapshot>>,
    cancel: &AtomicBool,
    bytes_done: &mut u64,
    started: Instant,
    last_ui_update: &mut Instant,
    io_buf: &mut [u8],
) -> Result<(), String> {
    if let Ok(mut s) = state.lock() {
        if let Some(name) = src.file_name() {
            s.current_file = name.to_string_lossy().to_string();
        }
    }

    let mut reader = File::open(src).map_err(|e| format!("Open failed: {}", e))?;
    let src_len = reader.metadata().map(|m| m.len()).unwrap_or(0);
    let mut writer = File::create(dst).map_err(|e| format!("Create failed: {}", e))?;

    // Pre-allocate destination size on NTFS to reduce fragmentation and sustain NVMe write speed
    if src_len > 0 {
        let _ = writer.set_len(src_len);
    }

    loop {
        if cancel.load(Ordering::Acquire) {
            drop(writer);
            let _ = fs::remove_file(dst);
            return Err("Cancelled".to_string());
        }
        let n = reader.read(io_buf).map_err(|e| format!("Read failed: {}", e))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&io_buf[..n])
            .map_err(|e| format!("Write failed: {}", e))?;
        *bytes_done = bytes_done.saturating_add(n as u64);

        // Throttle progress mutex updates to ~20 Hz so transfer runs at full I/O speed
        if last_ui_update.elapsed() >= Duration::from_millis(50) {
            *last_ui_update = Instant::now();
            update_progress(state, *bytes_done, started);
        }
    }

    update_progress(state, *bytes_done, started);
    Ok(())
}

fn update_progress(state: &Arc<Mutex<TransferSnapshot>>, bytes_done: u64, started: Instant) {
    let elapsed = started.elapsed().as_secs_f64().max(0.05);
    let speed = bytes_done as f64 / elapsed;
    if let Ok(mut s) = state.lock() {
        s.bytes_done = bytes_done;
        s.speed_bps = speed;
    }
}
