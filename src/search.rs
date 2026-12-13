use crate::fs_ops::{self, FileEntry, SortColumn};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct SearchSnapshot {
    pub results: Vec<FileEntry>,
    pub scanned: usize,
    pub done: bool,
    pub version: u64,
}

pub struct SearchJob {
    state: Arc<Mutex<SearchSnapshot>>,
    cancel: Arc<AtomicBool>,
    scanned: Arc<AtomicUsize>,
    version: Arc<AtomicU64>,
}

impl SearchJob {
    pub fn start(
        roots: Vec<PathBuf>,
        query: String,
        show_hidden: bool,
        show_super_hidden: bool,
        sort_by: SortColumn,
        sort_asc: bool,
    ) -> Self {
        let state = Arc::new(Mutex::new(SearchSnapshot {
            results: Vec::new(),
            scanned: 0,
            done: false,
            version: 0,
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let scanned = Arc::new(AtomicUsize::new(0));
        let version = Arc::new(AtomicU64::new(0));

        let state_bg = state.clone();
        let cancel_bg = cancel.clone();
        let scanned_bg = scanned.clone();
        let version_bg = version.clone();

        thread::spawn(move || {
            run_parallel_search(
                roots,
                &query,
                show_hidden,
                show_super_hidden,
                sort_by,
                sort_asc,
                state_bg,
                cancel_bg,
                scanned_bg,
                version_bg,
            );
        });

        Self {
            state,
            cancel,
            scanned,
            version,
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn snapshot(&self) -> SearchSnapshot {
        let mut snap = self.state.lock().unwrap().clone();
        snap.scanned = self.scanned.load(Ordering::Relaxed);
        snap.version = self.version.load(Ordering::Acquire);
        snap
    }
}

impl Drop for SearchJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Debug, Clone)]
enum QueryToken {
    Text(String),
    Wildcard(String),
    Ext(String),
    Kind(KindFilter),
}

#[derive(Debug, Clone, Copy)]
enum KindFilter {
    Folder,
    Image,
    Video,
    Audio,
    Doc,
    Code,
    Archive,
}

fn parse_query(raw: &str) -> Vec<QueryToken> {
    let mut tokens = Vec::new();
    for part in raw.split_whitespace() {
        let lower = part.to_lowercase();
        if let Some(ext) = lower.strip_prefix("ext:") {
            let clean = ext.trim_start_matches('.');
            if !clean.is_empty() {
                tokens.push(QueryToken::Ext(clean.to_string()));
            }
        } else if let Some(kind) = lower.strip_prefix("kind:") {
            let kf = match kind {
                "folder" | "folders" | "dir" => Some(KindFilter::Folder),
                "image" | "images" | "picture" | "pictures" | "photo" | "photos" => {
                    Some(KindFilter::Image)
                }
                "video" | "videos" | "movie" | "movies" => Some(KindFilter::Video),
                "audio" | "music" | "song" | "songs" => Some(KindFilter::Audio),
                "doc" | "docs" | "document" | "documents" | "pdf" => Some(KindFilter::Doc),
                "code" | "src" | "source" => Some(KindFilter::Code),
                "archive" | "zip" | "compressed" => Some(KindFilter::Archive),
                _ => None,
            };
            if let Some(k) = kf {
                tokens.push(QueryToken::Kind(k));
            } else {
                tokens.push(QueryToken::Text(lower));
            }
        } else if lower.contains('*') || lower.contains('?') {
            tokens.push(QueryToken::Wildcard(lower));
        } else {
            tokens.push(QueryToken::Text(lower));
        }
    }
    tokens
}

fn matches_tokens(name_lower: &str, ext: &str, is_dir: bool, tokens: &[QueryToken]) -> bool {
    for tok in tokens {
        let ok = match tok {
            QueryToken::Text(sub) => name_lower.contains(sub.as_str()),
            QueryToken::Wildcard(pat) => wildcard_match(pat, name_lower),
            QueryToken::Ext(target_ext) => !is_dir && ext == target_ext.as_str(),
            QueryToken::Kind(kind) => match kind {
                KindFilter::Folder => is_dir,
                KindFilter::Image => {
                    !is_dir
                        && matches!(
                            ext,
                            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg"
                        )
                }
                KindFilter::Video => {
                    !is_dir
                        && matches!(ext, "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "m4v")
                }
                KindFilter::Audio => {
                    !is_dir
                        && matches!(ext, "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "wma")
                }
                KindFilter::Doc => {
                    !is_dir
                        && matches!(
                            ext,
                            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt"
                                | "md" | "csv" | "rtf"
                        )
                }
                KindFilter::Code => {
                    !is_dir
                        && matches!(
                            ext,
                            "rs" | "toml" | "json" | "yaml" | "yml" | "js" | "jsx" | "ts" | "tsx"
                                | "py" | "c" | "cpp" | "h" | "hpp" | "go" | "java" | "kt" | "html"
                                | "css" | "scss" | "sql" | "sh" | "ps1"
                        )
                }
                KindFilter::Archive => {
                    !is_dir && matches!(ext, "zip" | "rar" | "7z" | "tar" | "gz" | "xz")
                }
            },
        };
        if !ok {
            return false;
        }
    }
    true
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

struct WorkQueue {
    dirs: VecDeque<(PathBuf, usize)>,
    active_workers: usize,
    finished: bool,
}

#[allow(clippy::too_many_arguments)]
fn run_parallel_search(
    roots: Vec<PathBuf>,
    query: &str,
    show_hidden: bool,
    show_super_hidden: bool,
    sort_by: SortColumn,
    sort_asc: bool,
    state: Arc<Mutex<SearchSnapshot>>,
    cancel: Arc<AtomicBool>,
    scanned: Arc<AtomicUsize>,
    version: Arc<AtomicU64>,
) {
    const MAX_DEPTH: usize = 24;
    const MAX_RESULTS: usize = 1000;

    let tokens = Arc::new(parse_query(query));
    if tokens.is_empty() {
        if let Ok(mut s) = state.lock() {
            s.done = true;
        }
        version.fetch_add(1, Ordering::Release);
        return;
    }

    let num_workers = thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);

    let queue = Arc::new((
        Mutex::new(WorkQueue {
            dirs: roots.into_iter().map(|r| (r, 0)).collect(),
            active_workers: 0,
            finished: false,
        }),
        Condvar::new(),
    ));

    let found_count = Arc::new(AtomicUsize::new(0));
    let shared_results = Arc::new(Mutex::new(Vec::<FileEntry>::new()));
    let last_flush = Arc::new(Mutex::new(Instant::now()));

    let mut handles = Vec::with_capacity(num_workers);

    for _ in 0..num_workers {
        let q = queue.clone();
        let tokens_w = tokens.clone();
        let cancel_w = cancel.clone();
        let scanned_w = scanned.clone();
        let found_w = found_count.clone();
        let results_w = shared_results.clone();
        let state_w = state.clone();
        let version_w = version.clone();
        let last_flush_w = last_flush.clone();
        let sort_by_w = sort_by.clone();

        handles.push(thread::spawn(move || {
            let mut local_matches: Vec<FileEntry> = Vec::new();
            let mut local_subdirs: Vec<(PathBuf, usize)> = Vec::new();
            let mut local_scanned: usize = 0;

            loop {
                if cancel_w.load(Ordering::Relaxed)
                    || found_w.load(Ordering::Relaxed) >= MAX_RESULTS
                {
                    let (lock, cv) = &*q;
                    if let Ok(mut g) = lock.lock() {
                        g.finished = true;
                        cv.notify_all();
                    }
                    break;
                }

                // Pop next directory from shared work queue
                let next_dir = {
                    let (lock, cv) = &*q;
                    let mut g = lock.lock().unwrap();
                    loop {
                        if cancel_w.load(Ordering::Relaxed)
                            || found_w.load(Ordering::Relaxed) >= MAX_RESULTS
                        {
                            g.finished = true;
                            cv.notify_all();
                            return;
                        }
                        if let Some(item) = g.dirs.pop_front() {
                            g.active_workers += 1;
                            break Some(item);
                        }
                        if g.active_workers == 0 || g.finished {
                            g.finished = true;
                            cv.notify_all();
                            break None;
                        }
                        g = cv.wait(g).unwrap();
                    }
                };

                let Some((dir, depth)) = next_dir else {
                    break;
                };

                if let Ok(read_dir) = fs::read_dir(&dir) {
                    for entry_res in read_dir {
                        if cancel_w.load(Ordering::Relaxed)
                            || found_w.load(Ordering::Relaxed) >= MAX_RESULTS
                        {
                            break;
                        }
                        let Ok(entry) = entry_res else {
                            continue;
                        };
                        local_scanned += 1;

                        // ZERO-SYSCALL on Windows: DirEntry::file_type & DirEntry::metadata read
                        // directly from cached WIN32_FIND_DATAW (unlike fs::symlink_metadata!).
                        let Ok(ft) = entry.file_type() else {
                            continue;
                        };
                        let is_symlink = ft.is_symlink();
                        let is_dir = ft.is_dir();

                        let name = entry.file_name().to_string_lossy().to_string();

                        // Fast hidden/protected check using cached DirEntry::metadata (no extra syscall on Windows)
                        let cached_meta = entry.metadata().ok();
                        if !show_super_hidden && fs_ops::is_protected_os_entry(cached_meta.as_ref())
                        {
                            continue;
                        }
                        let is_hidden = fs_ops::is_hidden_entry(&name, cached_meta.as_ref());
                        if !show_hidden && is_hidden {
                            continue;
                        }

                        // Enqueue non-symlink subdirectories
                        if is_dir && !is_symlink && depth < MAX_DEPTH && !should_skip_noisy_name(&name)
                        {
                            local_subdirs.push((entry.path(), depth + 1));
                        }

                        // Match filename BEFORE constructing FileEntry
                        let ext = if is_dir {
                            String::new()
                        } else {
                            Path::new(&name)
                                .extension()
                                .map(|e| e.to_string_lossy().to_lowercase())
                                .unwrap_or_default()
                        };
                        let name_lower = name.to_lowercase();
                        if matches_tokens(&name_lower, &ext, is_dir, &tokens_w) {
                            let prev_found = found_w.fetch_add(1, Ordering::Relaxed);
                            if prev_found >= MAX_RESULTS {
                                break;
                            }
                            let is_readonly = cached_meta
                                .as_ref()
                                .map(|m| m.permissions().readonly())
                                .unwrap_or(false);
                            let size = if is_dir {
                                0
                            } else {
                                cached_meta.as_ref().map(|m| m.len()).unwrap_or(0)
                            };
                            let modified = cached_meta.as_ref().and_then(|m| m.modified().ok());
                            let kind_label = if is_dir {
                                "File folder".to_string()
                            } else if ext.is_empty() {
                                "File".to_string()
                            } else {
                                format!("{} File", ext.to_uppercase())
                            };
                            local_matches.push(FileEntry {
                                name,
                                path: entry.path(),
                                is_dir,
                                is_hidden,
                                is_readonly,
                                size,
                                modified,
                                extension: ext,
                                kind_label,
                            });
                        }
                    }
                }

                // Batch push discovered subdirs & mark worker idle
                {
                    let (lock, cv) = &*q;
                    let mut g = lock.lock().unwrap();
                    g.active_workers = g.active_workers.saturating_sub(1);
                    if !local_subdirs.is_empty() {
                        g.dirs.extend(local_subdirs.drain(..));
                        cv.notify_all();
                    } else if g.dirs.is_empty() && g.active_workers == 0 {
                        g.finished = true;
                        cv.notify_all();
                    }
                }

                // Flush scanned count atomically
                if local_scanned > 0 {
                    scanned_w.fetch_add(local_scanned, Ordering::Relaxed);
                    local_scanned = 0;
                }

                // Merge local matches into shared results
                let had_matches = !local_matches.is_empty();
                if had_matches {
                    if let Ok(mut res) = results_w.lock() {
                        res.append(&mut local_matches);
                    }
                }

                // Time-throttled UI snapshot flush (at most every 120ms)
                let should_flush = last_flush_w
                    .try_lock()
                    .map(|mut t| {
                        if t.elapsed().as_millis() >= 120 {
                            *t = Instant::now();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);

                if should_flush && !cancel_w.load(Ordering::Relaxed) {
                    if let Ok(res) = results_w.lock() {
                        let mut sorted = res.clone();
                        drop(res);
                        fs_ops::sort_entries(&mut sorted, &sort_by_w, sort_asc);
                        if let Ok(mut s) = state_w.lock() {
                            s.results = sorted;
                        }
                        version_w.fetch_add(1, Ordering::Release);
                    }
                }
            }
        }));
    }

    for h in handles {
        let _ = h.join();
    }

    if !cancel.load(Ordering::Acquire) {
        let mut final_res = shared_results
            .lock()
            .map(|mut r| std::mem::take(&mut *r))
            .unwrap_or_default();
        fs_ops::sort_entries(&mut final_res, &sort_by, sort_asc);
        if let Ok(mut s) = state.lock() {
            s.results = final_res;
            s.done = true;
        }
        version.fetch_add(1, Ordering::Release);
    }
}

fn should_skip_noisy_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("WinSxS")
        || name.eq_ignore_ascii_case("$Recycle.Bin")
        || name.eq_ignore_ascii_case("System Volume Information")
        || name.eq_ignore_ascii_case("node_modules")
        || name.eq_ignore_ascii_case(".git")
}
