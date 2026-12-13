use crate::fs_ops::{self, ArchiveFormat};
use crate::hash::{self, FileHashes};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

// ============================================================
// 1. Folder Size & Disk Usage Bar (Mini WizTree)
// ============================================================

#[derive(Clone, Debug, Default)]
pub struct FolderSizesSnapshot {
    pub sizes: HashMap<PathBuf, u64>,
    pub done: bool,
    pub version: u64,
}

pub struct FolderSizeJob {
    state: Arc<Mutex<FolderSizesSnapshot>>,
    cancel: Arc<AtomicBool>,
}

impl FolderSizeJob {
    pub fn start(folders: Vec<PathBuf>) -> Self {
        let state = Arc::new(Mutex::new(FolderSizesSnapshot::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let state_bg = state.clone();
        let cancel_bg = cancel.clone();

        thread::spawn(move || {
            for folder in folders {
                if cancel_bg.load(Ordering::Acquire) {
                    return;
                }
                let size = dir_size_cancellable(&folder, &cancel_bg);
                if cancel_bg.load(Ordering::Acquire) {
                    return;
                }
                if let Ok(mut s) = state_bg.lock() {
                    s.sizes.insert(folder, size);
                    s.version += 1;
                }
            }
            if let Ok(mut s) = state_bg.lock() {
                s.done = true;
                s.version += 1;
            }
        });

        Self { state, cancel }
    }

    pub fn snapshot(&self) -> FolderSizesSnapshot {
        self.state.lock().unwrap().clone()
    }
}

impl Drop for FolderSizeJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn dir_size_cancellable(root: &Path, cancel: &AtomicBool) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0usize;

    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Acquire) || visited > 120_000 {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            let p = entry.path();
            if let Ok(sym) = fs::symlink_metadata(&p) {
                if sym.file_type().is_symlink() {
                    continue;
                }
                if sym.is_dir() {
                    stack.push(p);
                } else {
                    total = total.saturating_add(sym.len());
                }
            }
        }
    }
    total
}

// ============================================================
// 2. Git Status Integration (Branch + Per-File Badges)
// ============================================================

#[derive(Clone, Debug, Default)]
pub struct GitStatusInfo {
    pub branch: Option<String>,
    pub file_badges: HashMap<PathBuf, &'static str>,
}

pub struct GitStatusJob {
    result: Arc<Mutex<Option<GitStatusInfo>>>,
    ready: Arc<AtomicBool>,
}

impl GitStatusJob {
    pub fn start(dir: PathBuf) -> Self {
        let result = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let res_bg = result.clone();
        let ready_bg = ready.clone();

        thread::spawn(move || {
            let info = query_git_status(&dir);
            if let Ok(mut r) = res_bg.lock() {
                *r = info;
            }
            ready_bg.store(true, Ordering::Release);
        });

        Self { result, ready }
    }

    pub fn take_if_ready(&self) -> Option<Option<GitStatusInfo>> {
        if self.ready.swap(false, Ordering::AcqRel) {
            self.result.lock().ok().map(|mut r| r.take())
        } else {
            None
        }
    }
}

fn run_git_hidden(dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(args).current_dir(dir);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn query_git_status(dir: &Path) -> Option<GitStatusInfo> {
    let top = run_git_hidden(dir, &["rev-parse", "--show-toplevel"])?;
    let repo_root = PathBuf::from(top.trim().replace('/', "\\"));

    let output = run_git_hidden(dir, &["status", "--porcelain=v1", "-b"])?;
    let mut info = GitStatusInfo::default();

    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            let branch = rest
                .split("...")
                .next()
                .unwrap_or(rest)
                .trim()
                .to_string();
            if !branch.is_empty() {
                info.branch = Some(branch);
            }
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let xy = &line[0..2];
        let raw_path = line[3..].trim();
        let rel = raw_path
            .split(" -> ")
            .last()
            .unwrap_or(raw_path)
            .trim_matches('"');

        let badge: &'static str = if xy == "??" {
            "U"
        } else if xy.contains('D') {
            "D"
        } else if xy.contains('A') {
            "A"
        } else if xy.contains('R') {
            "R"
        } else {
            "M"
        };

        let full = repo_root.join(rel.replace('/', "\\"));
        info.file_badges.insert(full.clone(), badge);

        // Also mark immediate parent folders inside repo as modified
        let mut cur = full.parent();
        while let Some(p) = cur {
            if !p.starts_with(&repo_root) || p == repo_root {
                break;
            }
            info.file_badges.entry(p.to_path_buf()).or_insert("M");
            cur = p.parent();
        }
    }

    Some(info)
}

// ============================================================
// 3. Async File Hash Job (SHA-256 & MD5)
// ============================================================

pub struct HashJob {
    pub path: PathBuf,
    result: Arc<Mutex<Option<Result<FileHashes, String>>>>,
    ready: Arc<AtomicBool>,
}

impl HashJob {
    pub fn start(path: PathBuf) -> Self {
        let result = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let res_bg = result.clone();
        let ready_bg = ready.clone();
        let p_bg = path.clone();

        thread::spawn(move || {
            let r = hash::compute_file_hashes(&p_bg);
            if let Ok(mut guard) = res_bg.lock() {
                *guard = Some(r);
            }
            ready_bg.store(true, Ordering::Release);
        });

        Self {
            path,
            result,
            ready,
        }
    }

    pub fn take_if_ready(&self) -> Option<Result<FileHashes, String>> {
        if self.ready.swap(false, Ordering::AcqRel) {
            self.result.lock().ok().and_then(|mut g| g.take())
        } else {
            None
        }
    }
}

// ============================================================
// 7. Async Properties Extra Tabs (Sharing, Security ACL, Previous Versions)
// ============================================================

#[derive(Clone, Debug, Default)]
pub struct SecurityEntry {
    pub principal: String,
    pub full_control: bool,
    pub modify: bool,
    pub read_exec: bool,
    pub list_contents: bool,
    pub read: bool,
    pub write: bool,
    pub deny: bool,
}

#[derive(Clone, Debug, Default)]
pub struct PropertiesExtraInfo {
    pub loaded: bool,
    pub computer_name: String,
    pub share_name: Option<String>,
    pub network_path: Option<String>,
    pub owner: String,
    pub acl_entries: Vec<SecurityEntry>,
    pub previous_versions: Vec<String>,
}

pub struct PropertiesExtraJob {
    result: Arc<Mutex<Option<PropertiesExtraInfo>>>,
    ready: Arc<AtomicBool>,
}

impl PropertiesExtraJob {
    pub fn start(path: PathBuf) -> Self {
        let result = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let res_bg = result.clone();
        let ready_bg = ready.clone();

        thread::spawn(move || {
            let info = query_properties_extra(&path);
            if let Ok(mut g) = res_bg.lock() {
                *g = Some(info);
            }
            ready_bg.store(true, Ordering::Release);
        });

        Self { result, ready }
    }

    pub fn take_if_ready(&self) -> Option<PropertiesExtraInfo> {
        if self.ready.swap(false, Ordering::AcqRel) {
            self.result.lock().ok().and_then(|mut g| g.take())
        } else {
            None
        }
    }
}

fn run_cmd_hidden(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn query_properties_extra(path: &Path) -> PropertiesExtraInfo {
    let computer_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "THIS-PC".to_string());
    let path_str = path.display().to_string();

    // 1. Security ACLs via icacls (fast native Windows binary, ~20ms)
    let mut acl_entries = Vec::new();
    if let Some(icacls_out) = run_cmd_hidden("icacls", &[&path_str]) {
        for (i, line) in icacls_out.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("Successfully processed") {
                continue;
            }
            let entry_part = if i == 0 {
                trimmed
                    .strip_prefix(&path_str)
                    .map(str::trim)
                    .unwrap_or(trimmed)
            } else {
                trimmed
            };
            if let Some((principal, perms)) = entry_part.split_once(':') {
                let p_name = principal.trim().to_string();
                let is_deny = perms.contains("(N)") || perms.contains("(DENY)");
                let full = perms.contains("(F)");
                let modify = full || perms.contains("(M)");
                let read_exec = modify || perms.contains("(RX)");
                let read = read_exec || perms.contains("(R)");
                let write = modify || perms.contains("(W)");
                let list_contents = read_exec || read;

                acl_entries.push(SecurityEntry {
                    principal: p_name,
                    full_control: full,
                    modify,
                    read_exec,
                    list_contents,
                    read,
                    write,
                    deny: is_deny,
                });
            }
        }
    }

    // 2. Owner, SMB Share status, and Volume Shadow Copies in one quick hidden PowerShell call
    let escaped = path_str.replace('\'', "''");
    let ps_script = format!(
        "$p = '{0}'; \
         $acl = Get-Acl -LiteralPath $p -ErrorAction SilentlyContinue; \
         Write-Output ('OWNER:' + $acl.Owner); \
         $sh = Get-SmbShare -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -eq $p }} | Select-Object -First 1; \
         if ($sh) {{ Write-Output ('SHARE:' + $sh.Name) }}; \
         $vss = Get-CimInstance Win32_ShadowCopy -ErrorAction SilentlyContinue | Select-Object -ExpandProperty InstallDate; \
         foreach ($v in $vss) {{ if ($v) {{ Write-Output ('VSS:' + $v.ToString('yyyy-MM-dd HH:mm')) }} }}",
        escaped
    );

    let mut owner = String::from("Unknown");
    let mut share_name: Option<String> = None;
    let mut previous_versions: Vec<String> = Vec::new();

    if let Some(ps_out) = run_cmd_hidden(
        "powershell",
        &["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_script],
    ) {
        for line in ps_out.lines() {
            let t = line.trim();
            if let Some(o) = t.strip_prefix("OWNER:") {
                if !o.trim().is_empty() {
                    owner = o.trim().to_string();
                }
            } else if let Some(s) = t.strip_prefix("SHARE:") {
                if !s.trim().is_empty() {
                    share_name = Some(s.trim().to_string());
                }
            } else if let Some(v) = t.strip_prefix("VSS:") {
                if !v.trim().is_empty() {
                    previous_versions.push(v.trim().to_string());
                }
            }
        }
    }

    let network_path = share_name
        .as_ref()
        .map(|s| format!(r"\\{}\{}", computer_name, s));

    PropertiesExtraInfo {
        loaded: true,
        computer_name,
        share_name,
        network_path,
        owner,
        acl_entries,
        previous_versions,
    }
}

// ============================================================
// 6. Async Folder Stats Job (for RFE Properties Dialog)
// ============================================================

#[derive(Clone, Debug, Default)]
pub struct FolderStatsSnapshot {
    pub total_bytes: u64,
    pub size_on_disk: u64,
    pub files: usize,
    pub folders: usize,
    pub done: bool,
    pub version: u64,
}

pub struct PropertiesSizeJob {
    state: Arc<Mutex<FolderStatsSnapshot>>,
    cancel: Arc<AtomicBool>,
}

impl PropertiesSizeJob {
    pub fn start(root: PathBuf) -> Self {
        let state = Arc::new(Mutex::new(FolderStatsSnapshot::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let state_bg = state.clone();
        let cancel_bg = cancel.clone();

        thread::spawn(move || {
            let mut stack = vec![root];
            let mut total_bytes = 0u64;
            let mut size_on_disk = 0u64;
            let mut files = 0usize;
            let mut folders = 0usize;
            let mut visited = 0usize;

            while let Some(dir) = stack.pop() {
                if cancel_bg.load(Ordering::Acquire) {
                    return;
                }
                let Ok(rd) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in rd.flatten() {
                    if cancel_bg.load(Ordering::Acquire) {
                        return;
                    }
                    visited += 1;
                    let p = entry.path();
                    if let Ok(sym) = fs::symlink_metadata(&p) {
                        if sym.file_type().is_symlink() {
                            continue;
                        }
                        if sym.is_dir() {
                            folders += 1;
                            stack.push(p);
                        } else {
                            files += 1;
                            let len = sym.len();
                            total_bytes = total_bytes.saturating_add(len);
                            let alloc = if len == 0 { 0 } else { ((len + 4095) / 4096) * 4096 };
                            size_on_disk = size_on_disk.saturating_add(alloc);
                        }
                    }
                    if visited % 500 == 0 {
                        if let Ok(mut s) = state_bg.lock() {
                            s.total_bytes = total_bytes;
                            s.size_on_disk = size_on_disk;
                            s.files = files;
                            s.folders = folders;
                            s.version += 1;
                        }
                    }
                }
            }

            if let Ok(mut s) = state_bg.lock() {
                s.total_bytes = total_bytes;
                s.size_on_disk = size_on_disk;
                s.files = files;
                s.folders = folders;
                s.done = true;
                s.version += 1;
            }
        });

        Self { state, cancel }
    }

    pub fn snapshot(&self) -> FolderStatsSnapshot {
        self.state.lock().unwrap().clone()
    }
}

impl Drop for PropertiesSizeJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

// ============================================================
// 5. Async Background Archive Job (Compress & Extract)
// ============================================================

pub struct ArchiveJob {
    pub label: String,
    result: Arc<Mutex<Option<Result<PathBuf, String>>>>,
    ready: Arc<AtomicBool>,
}

impl ArchiveJob {
    pub fn compress(paths: Vec<PathBuf>, dest_dir: PathBuf, format: ArchiveFormat) -> Self {
        let label = format!("Compressing to .{}...", format.ext());
        let result = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let res_bg = result.clone();
        let ready_bg = ready.clone();

        thread::spawn(move || {
            let r = fs_ops::compress_items(&paths, &dest_dir, format);
            if let Ok(mut g) = res_bg.lock() {
                *g = Some(r);
            }
            ready_bg.store(true, Ordering::Release);
        });

        Self {
            label,
            result,
            ready,
        }
    }

    pub fn extract(archive_path: PathBuf) -> Self {
        let name = archive_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "archive".to_string());
        let label = format!("Extracting {}...", name);
        let result = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let res_bg = result.clone();
        let ready_bg = ready.clone();

        thread::spawn(move || {
            let r = fs_ops::extract_archive_here(&archive_path);
            if let Ok(mut g) = res_bg.lock() {
                *g = Some(r);
            }
            ready_bg.store(true, Ordering::Release);
        });

        Self {
            label,
            result,
            ready,
        }
    }

    pub fn take_if_ready(&self) -> Option<Result<PathBuf, String>> {
        if self.ready.swap(false, Ordering::AcqRel) {
            self.result.lock().ok().and_then(|mut g| g.take())
        } else {
            None
        }
    }
}

// ============================================================
// 4. Bulk / Batch Rename Planner
// ============================================================

#[derive(Clone, Debug)]
pub struct BulkRenameConfig {
    pub find: String,
    pub replace: String,
    pub prefix: String,
    pub suffix: String,
    pub numbering: bool,
}

impl Default for BulkRenameConfig {
    fn default() -> Self {
        Self {
            find: String::new(),
            replace: String::new(),
            prefix: String::new(),
            suffix: String::new(),
            numbering: true,
        }
    }
}

impl BulkRenameConfig {
    pub fn preview_name(&self, original: &str, index: usize) -> String {
        let p = Path::new(original);
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| original.to_string());
        let ext = p
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();

        // If Find is empty and Replace is filled, replace the entire base name!
        let mut base = if !self.find.is_empty() {
            stem.replace(&self.find, &self.replace)
        } else if !self.replace.is_empty() {
            self.replace.clone()
        } else {
            stem
        };

        if !self.prefix.is_empty() {
            base = format!("{}{}", self.prefix, base);
        }
        if !self.suffix.is_empty() {
            base = format!("{}{}", base, self.suffix);
        }
        if self.numbering {
            base = format!("{}_{:03}", base, index + 1);
        }

        format!("{}{}", base, ext)
    }
}

// ============================================================
// 5. Async MTP / Portable Devices Scanner (Android / iPhone / Camera)
// ============================================================

pub struct PortableDevicesJob {
    result: Arc<Mutex<Option<Vec<fs_ops::PortableDevice>>>>,
    ready: Arc<AtomicBool>,
}

impl PortableDevicesJob {
    pub fn spawn() -> Self {
        let result = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let res_bg = result.clone();
        let ready_bg = ready.clone();

        thread::spawn(move || {
            let devices = fs_ops::list_portable_devices();
            if let Ok(mut g) = res_bg.lock() {
                *g = Some(devices);
            }
            ready_bg.store(true, Ordering::Release);
        });

        Self { result, ready }
    }

    pub fn take_if_ready(&self) -> Option<Vec<fs_ops::PortableDevice>> {
        if self.ready.swap(false, Ordering::AcqRel) {
            self.result.lock().ok().and_then(|mut g| g.take())
        } else {
            None
        }
    }
}

pub struct PortableListJob {
    pub version: u64,
    result: Arc<Mutex<Option<Result<Vec<fs_ops::FileEntry>, String>>>>,
    ready: Arc<AtomicBool>,
}

impl PortableListJob {
    pub fn spawn(
        version: u64,
        device_name: String,
        parse_path: String,
        sub_path: Vec<String>,
    ) -> Self {
        let result = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let res_bg = result.clone();
        let ready_bg = ready.clone();

        thread::spawn(move || {
            let r = fs_ops::list_portable_directory(&device_name, &parse_path, &sub_path);
            if let Ok(mut g) = res_bg.lock() {
                *g = Some(r);
            }
            ready_bg.store(true, Ordering::Release);
        });

        Self {
            version,
            result,
            ready,
        }
    }

    pub fn take_if_ready(&self) -> Option<Result<Vec<fs_ops::FileEntry>, String>> {
        if self.ready.swap(false, Ordering::AcqRel) {
            self.result.lock().ok().and_then(|mut g| g.take())
        } else {
            None
        }
    }
}

pub struct PortableExtractJob {
    pub open_after: bool,
    pub item_name: String,
    result: Arc<Mutex<Option<Result<PathBuf, String>>>>,
    ready: Arc<AtomicBool>,
}

impl PortableExtractJob {
    pub fn spawn(
        parse_path: String,
        sub_path: Vec<String>,
        item_name: String,
        dest_dir: PathBuf,
        open_after: bool,
    ) -> Self {
        let result = Arc::new(Mutex::new(None));
        let ready = Arc::new(AtomicBool::new(false));
        let res_bg = result.clone();
        let ready_bg = ready.clone();
        let name_bg = item_name.clone();

        thread::spawn(move || {
            let r = fs_ops::extract_portable_item(&parse_path, &sub_path, &name_bg, &dest_dir);
            if let Ok(mut g) = res_bg.lock() {
                *g = Some(r);
            }
            ready_bg.store(true, Ordering::Release);
        });

        Self {
            open_after,
            item_name,
            result,
            ready,
        }
    }

    pub fn take_if_ready(&self) -> Option<Result<PathBuf, String>> {
        if self.ready.swap(false, Ordering::AcqRel) {
            self.result.lock().ok().and_then(|mut g| g.take())
        } else {
            None
        }
    }
}
