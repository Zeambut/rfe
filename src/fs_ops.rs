use crate::icons::Icon;
use chrono::{DateTime, Local};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Name,
    Modified,
    Kind,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    List,
    Grid,
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_readonly: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub extension: String,
    pub kind_label: String,
}

impl FileEntry {
    pub fn formatted_size(&self) -> String {
        if self.is_dir {
            return "-".to_string();
        }
        format_bytes(self.size)
    }

    pub fn formatted_modified(&self) -> String {
        match self.modified {
            Some(time) => {
                let dt: DateTime<Local> = time.into();
                dt.format("%Y-%m-%d %H:%M").to_string()
            }
            None => "-".to_string(),
        }
    }

    pub fn icon(&self) -> Icon {
        if self.is_dir {
            return Icon::Folder;
        }
        match self.extension.as_str() {
            "rs" | "toml" | "yaml" | "yml" | "json" | "js" | "jsx" | "ts" | "tsx" | "py"
            | "html" | "htm" | "css" | "scss" | "c" | "cpp" | "h" | "hpp" | "go" | "java"
            | "kt" | "sh" | "ps1" | "bat" | "cmd" | "sql" | "xml" => Icon::FileCode,
            "md" | "txt" | "log" | "pdf" | "csv" | "ini" | "cfg" | "conf" | "doc" | "docx" => {
                Icon::FileText
            }
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" => Icon::FileImage,
            "mp4" | "mkv" | "avi" | "mov" | "webm" => Icon::FileVideo,
            "mp3" | "wav" | "flac" | "ogg" | "m4a" => Icon::FileAudio,
            "zip" | "rar" | "7z" | "tar" | "gz" | "xz" => Icon::FileArchive,
            _ => Icon::File,
        }
    }

    pub fn is_image(&self) -> bool {
        if self.is_dir || self.size > 25 * 1024 * 1024 {
            return false;
        }
        matches!(
            self.extension.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico"
        )
    }

    pub fn is_video(&self) -> bool {
        !self.is_dir
            && matches!(
                self.extension.as_str(),
                "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "m4v"
            )
    }

    pub fn is_audio(&self) -> bool {
        !self.is_dir
            && matches!(
                self.extension.as_str(),
                "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "wma"
            )
    }

    pub fn is_archive(&self) -> bool {
        !self.is_dir
            && matches!(
                self.extension.as_str(),
                "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst"
            )
    }

    pub fn is_text_previewable(&self) -> bool {
        if self.is_dir || self.size > 128 * 1024 {
            return false;
        }
        matches!(
            self.extension.as_str(),
            "rs" | "toml"
                | "md"
                | "txt"
                | "json"
                | "yaml"
                | "yml"
                | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "py"
                | "html"
                | "htm"
                | "css"
                | "scss"
                | "c"
                | "cpp"
                | "h"
                | "hpp"
                | "go"
                | "java"
                | "kt"
                | "sh"
                | "ps1"
                | "bat"
                | "cmd"
                | "ini"
                | "cfg"
                | "conf"
                | "xml"
                | "csv"
                | "log"
                | "gitignore"
                | "env"
                | "lock"
                | "sql"
        )
    }
}

#[derive(Clone, Debug)]
pub struct QuickAccessItem {
    pub label: String,
    pub icon: Icon,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
    Remote,
    CdRom,
    RamDisk,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub letter: String,
    pub label: String,
    pub path: PathBuf,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub kind: DriveKind,
}

impl DriveInfo {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.free_bytes)
    }

    pub fn used_ratio(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes() as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        }
    }

    pub fn icon(&self) -> Icon {
        match self.kind {
            DriveKind::Removable => Icon::Usb,
            _ => Icon::HardDrive,
        }
    }

    pub fn display_name(&self) -> String {
        if !self.label.is_empty() {
            return format!("{} ({})", self.label, self.letter);
        }
        let default_name = match self.kind {
            DriveKind::Fixed => "Local Disk",
            DriveKind::Removable => "USB Drive",
            DriveKind::Remote => "Network Drive",
            DriveKind::CdRom => "CD/DVD Drive",
            DriveKind::RamDisk => "RAM Disk",
            DriveKind::Unknown => "Drive",
        };
        format!("{} ({})", default_name, self.letter)
    }

    pub fn space_summary(&self) -> String {
        if self.total_bytes == 0 {
            match self.kind {
                DriveKind::Removable => "Removable disk".to_string(),
                DriveKind::CdRom => "Optical drive".to_string(),
                DriveKind::Remote => "Network location".to_string(),
                _ => "Ready".to_string(),
            }
        } else {
            format!(
                "{} free of {}",
                format_bytes(self.free_bytes),
                format_bytes(self.total_bytes)
            )
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableDevice {
    pub name: String,
    pub parse_path: String,
}

#[derive(Clone, Debug)]
pub enum ClipboardOp {
    Copy(Vec<PathBuf>),
    Cut(Vec<PathBuf>),
}

pub fn format_bytes_with_commas(bytes: u64) -> String {
    let s = bytes.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let grouped: String = out.chars().rev().collect();
    format!("{} ({} bytes)", format_bytes(bytes), grouped)
}

#[derive(Clone, Debug)]
pub struct ItemProperties {
    pub path: PathBuf,
    pub name: String,
    pub location: String,
    pub kind_label: String,
    pub is_dir: bool,
    pub size: u64,
    pub created: String,
    pub modified: String,
    pub accessed: String,
    pub readonly: bool,
    pub hidden: bool,
}

fn format_time_opt(t: Option<SystemTime>) -> String {
    match t {
        Some(time) => {
            let dt: DateTime<Local> = time.into();
            dt.format("%Y-%m-%d  %H:%M:%S").to_string()
        }
        None => "-".to_string(),
    }
}

pub fn read_item_properties(path: &Path) -> Result<ItemProperties, String> {
    let meta = fs::symlink_metadata(path)
        .or_else(|_| fs::metadata(path))
        .map_err(|e| format!("Cannot read properties: {}", e))?;

    let is_dir = meta.is_dir();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let location = path
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "-".to_string());

    let ext = if is_dir {
        String::new()
    } else {
        path.extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default()
    };
    let kind_label = if is_dir {
        "File folder".to_string()
    } else if ext.is_empty() {
        "File".to_string()
    } else {
        format!("{} File (.{})", ext, ext.to_lowercase())
    };

    let readonly = meta.permissions().readonly();
    let hidden = is_hidden_entry(&name, Some(&meta));

    Ok(ItemProperties {
        path: path.to_path_buf(),
        name,
        location,
        kind_label,
        is_dir,
        size: if is_dir { 0 } else { meta.len() },
        created: format_time_opt(meta.created().ok()),
        modified: format_time_opt(meta.modified().ok()),
        accessed: format_time_opt(meta.accessed().ok()),
        readonly,
        hidden,
    })
}

pub fn apply_item_attributes(path: &Path, readonly: bool, hidden: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
            FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW,
        };
        use windows::core::PCWSTR;

        let meta = fs::symlink_metadata(path).map_err(|e| format!("Metadata error: {}", e))?;
        let mut attrs = meta.file_attributes();

        if readonly {
            attrs |= FILE_ATTRIBUTE_READONLY.0;
        } else {
            attrs &= !FILE_ATTRIBUTE_READONLY.0;
        }
        if hidden {
            attrs |= FILE_ATTRIBUTE_HIDDEN.0;
        } else {
            attrs &= !FILE_ATTRIBUTE_HIDDEN.0;
        }
        if attrs == 0 {
            attrs = FILE_ATTRIBUTE_NORMAL.0;
        }

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs)) }
            .map_err(|e| format!("Failed to update attributes: {}", e))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (path, readonly, hidden);
        Ok(())
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn default_show_hidden() -> bool {
    #[cfg(target_os = "windows")]
    {
        if let Ok(key) = windows_registry::CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
        {
            if let Ok(val) = key.get_u32("Hidden") {
                return val == 1;
            }
        }
    }
    false
}

pub fn default_show_super_hidden() -> bool {
    #[cfg(target_os = "windows")]
    {
        if let Ok(key) = windows_registry::CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
        {
            if let Ok(val) = key.get_u32("ShowSuperHidden") {
                return val == 1;
            }
        }
    }
    false
}

pub fn initial_directory() -> PathBuf {
    if let Some(arg) = std::env::args().nth(1) {
        let p = PathBuf::from(arg);
        if p.is_dir() {
            return p;
        }
    }
    dirs::home_dir()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

pub fn quick_access_items() -> Vec<QuickAccessItem> {
    let mut items = Vec::new();
    let candidates: [(&str, Icon, Option<PathBuf>); 7] = [
        ("Home", Icon::Home, dirs::home_dir()),
        ("Desktop", Icon::Desktop, dirs::desktop_dir()),
        ("Documents", Icon::FileText, dirs::document_dir()),
        ("Downloads", Icon::Download, dirs::download_dir()),
        ("Pictures", Icon::FileImage, dirs::picture_dir()),
        ("Music", Icon::FileAudio, dirs::audio_dir()),
        ("Videos", Icon::FileVideo, dirs::video_dir()),
    ];

    for (label, icon, path_opt) in candidates {
        if let Some(path) = path_opt {
            if path.exists() {
                items.push(QuickAccessItem {
                    label: label.to_string(),
                    icon,
                    path,
                });
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let onedrive = std::env::var_os("OneDrive")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join("OneDrive")));
        if let Some(path) = onedrive {
            if path.exists() && !items.iter().any(|i| i.path == path) {
                items.push(QuickAccessItem {
                    label: "OneDrive".to_string(),
                    icon: Icon::Folder,
                    path,
                });
            }
        }
    }

    items
}

pub fn logical_drives_mask() -> u32 {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Storage::FileSystem::GetLogicalDrives;
        unsafe { GetLogicalDrives() }
    }
    #[cfg(not(target_os = "windows"))]
    {
        1
    }
}

pub fn list_drives_detailed() -> Vec<DriveInfo> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        };
        use windows::core::PCWSTR;

        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;
        const DRIVE_REMOTE: u32 = 4;
        const DRIVE_CDROM: u32 = 5;
        const DRIVE_RAMDISK: u32 = 6;

        let mask = unsafe { GetLogicalDrives() };
        let mut drives = Vec::new();
        for idx in 0..26u32 {
            if (mask & (1u32 << idx)) == 0 {
                continue;
            }
            let letter = (b'A' + idx as u8) as char;
            let root = format!("{}:\\", letter);
            let path = PathBuf::from(&root);
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();

            let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
            if dtype <= 1 {
                continue;
            }
            let kind = match dtype {
                DRIVE_REMOVABLE => DriveKind::Removable,
                DRIVE_FIXED => DriveKind::Fixed,
                DRIVE_REMOTE => DriveKind::Remote,
                DRIVE_CDROM => DriveKind::CdRom,
                DRIVE_RAMDISK => DriveKind::RamDisk,
                _ => DriveKind::Unknown,
            };

            let mut free_avail: u64 = 0;
            let mut total: u64 = 0;
            let mut total_free: u64 = 0;
            let _ = unsafe {
                GetDiskFreeSpaceExW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut free_avail),
                    Some(&mut total),
                    Some(&mut total_free),
                )
            };

            let mut vol_buf = [0u16; 261];
            let label = if unsafe {
                GetVolumeInformationW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut vol_buf),
                    None,
                    None,
                    None,
                    None,
                )
            }
            .is_ok()
            {
                let end = vol_buf.iter().position(|&c| c == 0).unwrap_or(0);
                String::from_utf16_lossy(&vol_buf[..end])
            } else {
                String::new()
            };

            drives.push(DriveInfo {
                letter: format!("{}:", letter),
                label,
                path,
                total_bytes: total,
                free_bytes: free_avail,
                kind,
            });
        }
        drives
    }
    #[cfg(not(target_os = "windows"))]
    {
        vec![DriveInfo {
            letter: "/".to_string(),
            label: "Root".to_string(),
            path: PathBuf::from("/"),
            total_bytes: 0,
            free_bytes: 0,
            kind: DriveKind::Fixed,
        }]
    }
}

pub fn eject_drive(letter: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let clean = letter.trim().trim_end_matches('\\');
        let script = format!(
            "$s = New-Object -ComObject Shell.Application; $d = $s.Namespace(17).ParseName('{}'); if ($d) {{ $d.InvokeVerb('Eject') }}",
            clean.replace('\'', "''")
        );
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to eject {}: {}", clean, e))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = letter;
        Err("Eject is only supported on Windows".to_string())
    }
}

/// Detect MTP / PTP portable devices (Android phones, iPhones, cameras) via Windows Shell Namespace(17) ("This PC").
pub fn list_portable_devices() -> Vec<PortableDevice> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let script = r#"
$sh = New-Object -ComObject Shell.Application
$pc = $sh.Namespace(17)
if ($pc) {
  foreach ($it in $pc.Items()) {
    $p = [string]$it.Path
    $n = [string]$it.Name
    if ($p -and $p.StartsWith('::') -and ($p -match 'usb#|wpdbusenum|\\\\\?\\')) {
      Write-Output ($n + "`t" + $p)
    }
  }
}
"#;
        let Ok(out) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            return Vec::new();
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut devices = Vec::new();
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((name, parse_path)) = trimmed.split_once('\t') {
                if !name.is_empty() && !parse_path.is_empty() {
                    devices.push(PortableDevice {
                        name: name.to_string(),
                        parse_path: parse_path.to_string(),
                    });
                }
            }
        }
        devices
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// List folders & files inside an MTP/PTP portable device via Windows Shell COM (`Shell.Application`).
pub fn list_portable_directory(
    device_name: &str,
    device_parse_path: &str,
    sub_path: &[String],
) -> Result<Vec<FileEntry>, String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        let esc_dev = device_parse_path.replace('\'', "''");
        let segs_ps = sub_path
            .iter()
            .map(|s| format!("'{}'", s.replace('\'', "''")))
            .collect::<Vec<_>>()
            .join(",");

        let script = format!(
            r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$sh = New-Object -ComObject Shell.Application
$pc = $sh.Namespace(17)
$target = $null
if ($pc) {{
  foreach ($it in $pc.Items()) {{
    if ([string]$it.Path -eq '{esc_dev}') {{
      $target = $it.GetFolder
      break
    }}
  }}
}}
if (-not $target) {{
  Write-Error "Device not found or disconnected"
  exit 1
}}
$segs = @({segs_ps})
foreach ($seg in $segs) {{
  if (-not $seg) {{ continue }}
  $next = $null
  foreach ($it in $target.Items()) {{
    if ([string]$it.Name -eq $seg) {{
      $next = $it.GetFolder
      break
    }}
  }}
  if (-not $next) {{
    Write-Error "Folder not found: $seg"
    exit 1
  }}
  $target = $next
}}
foreach ($it in $target.Items()) {{
  $isDir = if ($it.IsFolder) {{ '1' }} else {{ '0' }}
  $name = ([string]$it.Name) -replace "`t|`r|`n", ' '
  $size = 0
  try {{ $size = [int64]$it.Size }} catch {{ $size = 0 }}
  $kind = ([string]$it.Type) -replace "`t|`r|`n", ' '
  Write-Output "$isDir`t$name`t$size`t$kind"
}}
"#
        );

        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to read portable device: {}", e))?;

        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                "Device disconnected or locked (unlock your phone and choose File Transfer / MTP)"
                    .to_string()
            } else {
                err
            });
        }

        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut entries = Vec::new();
        for line in stdout.lines() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.is_empty() {
                continue;
            }
            let parts: Vec<&str> = trimmed.split('\t').collect();
            if parts.len() < 2 {
                continue;
            }
            let is_dir = parts[0] == "1";
            let name = parts[1].to_string();
            if name.is_empty() {
                continue;
            }
            let size = parts
                .get(2)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let raw_kind = parts.get(3).copied().unwrap_or("").trim();

            let extension = if is_dir {
                String::new()
            } else {
                Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_lowercase())
                    .unwrap_or_default()
            };
            let kind_label = if !raw_kind.is_empty() {
                raw_kind.to_string()
            } else if is_dir {
                "File folder".to_string()
            } else if extension.is_empty() {
                "File".to_string()
            } else {
                format!("{} File", extension.to_uppercase())
            };

            let mut virt = PathBuf::from(format!("mtp://{}", device_name));
            for seg in sub_path {
                virt.push(seg);
            }
            virt.push(&name);

            entries.push(FileEntry {
                name,
                path: virt,
                is_dir,
                is_hidden: false,
                is_readonly: false,
                size,
                modified: None,
                extension,
                kind_label,
            });
        }

        Ok(entries)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_name, device_parse_path, sub_path);
        Err("Portable devices are only supported on Windows".to_string())
    }
}

/// Copy a single file or folder from an MTP portable device to a local destination directory via Shell COM CopyHere.
pub fn extract_portable_item(
    device_parse_path: &str,
    sub_path: &[String],
    item_name: &str,
    dest_dir: &Path,
) -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;

        fs::create_dir_all(dest_dir)
            .map_err(|e| format!("Failed to create destination folder: {}", e))?;

        let esc_dev = device_parse_path.replace('\'', "''");
        let esc_item = item_name.replace('\'', "''");
        let esc_dest = dest_dir.to_string_lossy().replace('\'', "''");
        let segs_ps = sub_path
            .iter()
            .map(|s| format!("'{}'", s.replace('\'', "''")))
            .collect::<Vec<_>>()
            .join(",");

        let script = format!(
            r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$sh = New-Object -ComObject Shell.Application
$pc = $sh.Namespace(17)
$target = $null
if ($pc) {{
  foreach ($it in $pc.Items()) {{
    if ([string]$it.Path -eq '{esc_dev}') {{
      $target = $it.GetFolder
      break
    }}
  }}
}}
if (-not $target) {{ Write-Error "Device not found"; exit 1 }}
$segs = @({segs_ps})
foreach ($seg in $segs) {{
  if (-not $seg) {{ continue }}
  $next = $null
  foreach ($it in $target.Items()) {{
    if ([string]$it.Name -eq $seg) {{
      $next = $it.GetFolder
      break
    }}
  }}
  if (-not $next) {{ Write-Error "Folder not found"; exit 1 }}
  $target = $next
}}
$found = $null
foreach ($it in $target.Items()) {{
  if ([string]$it.Name -eq '{esc_item}') {{
    $found = $it
    break
  }}
}}
if (-not $found) {{ Write-Error "Item not found"; exit 1 }}
$dest = $sh.Namespace('{esc_dest}')
if (-not $dest) {{ Write-Error "Destination folder invalid"; exit 1 }}
$dest.CopyHere($found, 20)
"#
        );

        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to copy from device: {}", e))?;

        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                "Failed to copy item from portable device".to_string()
            } else {
                err
            });
        }

        let extracted = dest_dir.join(item_name);
        if extracted.exists() {
            Ok(extracted)
        } else {
            // Some MTP items don't include extension in Name until copied; try matching prefix
            if let Ok(rd) = fs::read_dir(dest_dir) {
                for ent in rd.flatten() {
                    let fname = ent.file_name().to_string_lossy().to_string();
                    if fname == item_name || fname.starts_with(&format!("{}.", item_name)) {
                        return Ok(ent.path());
                    }
                }
            }
            Ok(extracted)
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_parse_path, sub_path, item_name, dest_dir);
        Err("Portable devices are only supported on Windows".to_string())
    }
}

fn pins_file_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("rfe").join("pinned.txt"))
}

pub fn load_pinned_folders() -> Vec<PathBuf> {
    let Some(path) = pins_file_path() else {
        return Vec::new();
    };
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect()
}

pub fn save_pinned_folders(pins: &[PathBuf]) {
    let Some(path) = pins_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body = pins
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let _ = fs::write(path, body);
}

pub fn read_directory(
    dir: &Path,
    show_hidden: bool,
    show_super_hidden: bool,
    sort_by: &SortColumn,
    sort_asc: bool,
) -> Result<Vec<FileEntry>, String> {
    let mut entries = Vec::new();
    let mut seen_names = std::collections::HashSet::new();

    collect_dir_entries(
        dir,
        show_hidden,
        show_super_hidden,
        "",
        &mut entries,
        &mut seen_names,
    )?;

    // On Windows, native File Explorer merges C:\Users\Public\Desktop into the user's Desktop
    #[cfg(target_os = "windows")]
    if let Some(user_desktop) = dirs::desktop_dir() {
        if dir == user_desktop {
            let public_desktop = PathBuf::from(r"C:\Users\Public\Desktop");
            if public_desktop.exists() && public_desktop != user_desktop {
                let _ = collect_dir_entries(
                    &public_desktop,
                    show_hidden,
                    show_super_hidden,
                    "",
                    &mut entries,
                    &mut seen_names,
                );
            }
        }
    }

    sort_entries(&mut entries, sort_by, sort_asc);
    Ok(entries)
}

pub fn sort_entries(entries: &mut [FileEntry], sort_by: &SortColumn, sort_asc: bool) {
    entries.sort_by(|a, b| {
        // Folders always come before files
        match (a.is_dir, b.is_dir) {
            (true, false) => return std::cmp::Ordering::Less,
            (false, true) => return std::cmp::Ordering::Greater,
            _ => {}
        }

        let ord = match sort_by {
            SortColumn::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortColumn::Size => a.size.cmp(&b.size),
            SortColumn::Kind => a.kind_label.cmp(&b.kind_label),
            SortColumn::Modified => a.modified.cmp(&b.modified),
        };

        if sort_asc { ord } else { ord.reverse() }
    });
}

fn collect_dir_entries(
    dir: &Path,
    show_hidden: bool,
    show_super_hidden: bool,
    filter_lower: &str,
    entries: &mut Vec<FileEntry>,
    seen_names: &mut std::collections::HashSet<String>,
) -> Result<(), String> {
    let read_dir = fs::read_dir(dir).map_err(|e| format!("Cannot read {}: {}", dir.display(), e))?;

    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let name_key = name.to_lowercase();
        if !seen_names.insert(name_key) {
            continue;
        }

        // Use symlink_metadata first so reparse points (like OneDrive) & junctions never fail,
        // and fall back to metadata() for resolved target info.
        let sym_meta = fs::symlink_metadata(&path).ok();
        let target_meta = entry.metadata().ok();
        let meta = target_meta.as_ref().or(sym_meta.as_ref());
        let attr_meta = sym_meta.as_ref().or(meta);

        let is_super_hidden = is_protected_os_entry(attr_meta);
        if is_super_hidden && !show_super_hidden {
            continue;
        }

        let is_hidden = is_hidden_entry(&name, attr_meta);

        if !show_hidden && is_hidden {
            continue;
        }

        if !filter_lower.is_empty() && !name.to_lowercase().contains(filter_lower) {
            continue;
        }

        let is_dir = meta.map(|m| m.is_dir()).unwrap_or(false);
        let is_readonly = meta.map(|m| m.permissions().readonly()).unwrap_or(false);
        let size = if is_dir {
            0
        } else {
            meta.map(|m| m.len()).unwrap_or(0)
        };
        let modified = meta.and_then(|m| m.modified().ok());
        let extension = if is_dir {
            String::new()
        } else {
            path.extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };

        let kind_label = if is_dir {
            "File folder".to_string()
        } else if extension.is_empty() {
            "File".to_string()
        } else {
            format!("{} File", extension.to_uppercase())
        };

        entries.push(FileEntry {
            name,
            path,
            is_dir,
            is_hidden,
            is_readonly,
            size,
            modified,
            extension,
            kind_label,
        });
    }

    Ok(())
}

pub fn is_protected_os_entry(meta: Option<&fs::Metadata>) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        if let Some(m) = meta {
            const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
            const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
            let attrs = m.file_attributes();
            // Protected operating system files in Windows have BOTH HIDDEN and SYSTEM flags
            // (e.g. NTUSER.DAT, desktop.ini, $Recycle.Bin, legacy junctions).
            return (attrs & FILE_ATTRIBUTE_HIDDEN) != 0 && (attrs & FILE_ATTRIBUTE_SYSTEM) != 0;
        }
        false
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = meta;
        false
    }
}

pub fn is_hidden_entry(name: &str, meta: Option<&fs::Metadata>) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = name;
        if let Some(m) = meta {
            const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
            // Match Windows File Explorer: only FILE_ATTRIBUTE_HIDDEN hides items.
            // Dot-files (.git, .vscode, .cargo) and SYSTEM-only folders are visible by default.
            return (m.file_attributes() & FILE_ATTRIBUTE_HIDDEN) != 0;
        }
        false
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = meta;
        name.starts_with('.')
    }
}

pub fn path_breadcrumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let mut crumbs = Vec::new();
    let mut acc = PathBuf::new();

    for comp in path.components() {
        acc.push(comp.as_os_str());
        let label = match comp {
            std::path::Component::Prefix(p) => p.as_os_str().to_string_lossy().to_string(),
            std::path::Component::RootDir => {
                if crumbs.is_empty() {
                    "/".to_string()
                } else {
                    continue;
                }
            }
            std::path::Component::Normal(n) => n.to_string_lossy().to_string(),
            _ => continue,
        };
        crumbs.push((label, acc.clone()));
    }

    if crumbs.is_empty() {
        crumbs.push((path.display().to_string(), path.to_path_buf()));
    }
    crumbs
}

pub fn read_text_preview(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let slice = if bytes.len() > 8192 {
        &bytes[..8192]
    } else {
        &bytes[..]
    };
    let text = String::from_utf8_lossy(slice);
    let lines: Vec<&str> = text.lines().take(60).collect();
    Some(lines.join("\n"))
}

pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Folder name cannot be empty".to_string());
    }
    let target = parent.join(trimmed);
    fs::create_dir(&target).map_err(|e| format!("Failed to create folder: {}", e))?;
    Ok(target)
}

pub fn create_file(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("File name cannot be empty".to_string());
    }
    let target = parent.join(trimmed);
    if target.exists() {
        return Err("A file or folder with that name already exists".to_string());
    }
    fs::File::create(&target).map_err(|e| format!("Failed to create file: {}", e))?;
    Ok(target)
}

pub fn rename_item(old_path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("New name cannot be empty".to_string());
    }
    let parent = old_path
        .parent()
        .ok_or_else(|| "Cannot rename root directory".to_string())?;
    let new_path = parent.join(trimmed);
    if new_path.exists() {
        return Err("Target name already exists".to_string());
    }
    fs::rename(old_path, &new_path).map_err(|e| format!("Rename failed: {}", e))?;
    Ok(new_path)
}

pub fn delete_many_to_trash(paths: &[PathBuf]) -> Result<(), String> {
    trash::delete_all(paths).map_err(|e| format!("Failed to move to Recycle Bin: {}", e))
}

pub fn unique_destination(dest_dir: &Path, name: &str) -> PathBuf {
    let candidate = dest_dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();

    for i in 1..1000 {
        let next = dest_dir.join(format!("{} ({}){}", stem, i, ext));
        if !next.exists() {
            return next;
        }
    }
    dest_dir.join(format!("{}_copy{}", stem, ext))
}

pub fn open_with_system(path: &Path) -> Result<(), String> {
    open::that(path).map_err(|e| format!("Failed to open {}: {}", path.display(), e))
}

pub fn open_with_dialog(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32.exe")
            .arg("shell32.dll,OpenAs_RunDLL")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open 'Open with' dialog: {}", e))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        open_with_system(path)
    }
}

pub fn open_in_terminal(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args([
                "/C",
                "start",
                "powershell",
                "-NoExit",
                "-Command",
                &format!("Set-Location -LiteralPath '{}'", dir.display()),
            ])
            .spawn()
            .map_err(|e| format!("Failed to launch terminal: {}", e))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dir;
        Err("Terminal launch not configured for this OS".to_string())
    }
}

pub fn open_in_new_window(dir: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Cannot find rfe.exe: {}", e))?;
    std::process::Command::new(exe)
        .arg(dir)
        .spawn()
        .map_err(|e| format!("Failed to open new window: {}", e))?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    SevenZip,
    Tar,
    TarGz,
    TarBz2,
    TarZst,
}

impl ArchiveFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ArchiveFormat::Zip => "zip",
            ArchiveFormat::SevenZip => "7z",
            ArchiveFormat::Tar => "tar",
            ArchiveFormat::TarGz => "tar.gz",
            ArchiveFormat::TarBz2 => "tar.bz2",
            ArchiveFormat::TarZst => "tar.zst",
        }
    }
}

fn find_7z_exe() -> Option<&'static str> {
    let candidates = [
        r"C:\Program Files\7-Zip\7z.exe",
        r"C:\Program Files (x86)\7-Zip\7z.exe",
    ];
    candidates.into_iter().find(|p| Path::new(p).exists())
}

fn run_hidden_command(program: &str, args: &[String], cwd: Option<&Path>) -> Result<(), String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed to run {}: {}", program, e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("{} exited with error", program)
        } else {
            err
        });
    }
    Ok(())
}

pub fn compress_items(
    paths: &[PathBuf],
    dest_dir: &Path,
    format: ArchiveFormat,
) -> Result<PathBuf, String> {
    if paths.is_empty() {
        return Err("No items selected".to_string());
    }
    let base_name = paths[0]
        .file_stem()
        .or_else(|| paths[0].file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Archive".to_string());
    let out_path = unique_destination(dest_dir, &format!("{}.{}", base_name, format.ext()));

    // Prefer 7z.exe for .7z if installed (fastest + best compression)
    if format == ArchiveFormat::SevenZip {
        if let Some(seven_z) = find_7z_exe() {
            let mut args = vec!["a".to_string(), out_path.display().to_string()];
            for p in paths {
                args.push(p.display().to_string());
            }
            run_hidden_command(seven_z, &args, Some(dest_dir))?;
            return Ok(out_path);
        }
    }

    // Native Windows 11 bsdtar (libarchive) supports .zip, .7z, .tar, .tar.gz, .tar.bz2, .tar.zst
    let mut args = vec![
        "-a".to_string(),
        "-c".to_string(),
        "-f".to_string(),
        out_path.display().to_string(),
    ];
    for p in paths {
        if let Some(name) = p.file_name() {
            args.push(name.to_string_lossy().to_string());
        }
    }
    run_hidden_command("tar", &args, Some(dest_dir))?;
    Ok(out_path)
}

pub fn extract_archive_here(archive_path: &Path) -> Result<PathBuf, String> {
    let parent = archive_path
        .parent()
        .ok_or_else(|| "Invalid archive path".to_string())?;

    // Strip compound extensions like .tar.gz / .tar.bz2 / .tar.zst cleanly
    let file_name = archive_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Extracted".to_string());
    let lower = file_name.to_lowercase();
    let stem = if lower.ends_with(".tar.gz")
        || lower.ends_with(".tar.xz")
    {
        file_name[..file_name.len() - 7].to_string()
    } else if lower.ends_with(".tar.bz2") || lower.ends_with(".tar.zst") {
        file_name[..file_name.len() - 8].to_string()
    } else {
        archive_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Extracted".to_string())
    };

    let out_dir = unique_destination(parent, &stem);
    fs::create_dir_all(&out_dir).map_err(|e| format!("Failed to create folder: {}", e))?;

    let ext = archive_path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    if matches!(ext.as_str(), "7z" | "rar") {
        if let Some(seven_z) = find_7z_exe() {
            let args = vec![
                "x".to_string(),
                "-y".to_string(),
                format!("-o{}", out_dir.display()),
                archive_path.display().to_string(),
            ];
            run_hidden_command(seven_z, &args, Some(parent))?;
            return Ok(out_dir);
        }
    }

    let args = vec![
        "-x".to_string(),
        "-f".to_string(),
        archive_path.display().to_string(),
        "-C".to_string(),
        out_dir.display().to_string(),
    ];
    run_hidden_command("tar", &args, Some(parent))?;
    Ok(out_dir)
}

fn run_hidden_output(program: &str, args: &[String]) -> Result<String, String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed to run {}: {}", program, e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("{} failed", program)
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn list_archive_directory(
    archive_path: &Path,
    inner_dir: &str,
    sort_by: &SortColumn,
    sort_asc: bool,
) -> Result<Vec<FileEntry>, String> {
    // Raw entries: (normalized_forward_slash_path, is_dir, size)
    let raw: Vec<(String, bool, u64)> = if let Some(seven_z) = find_7z_exe() {
        let out = run_hidden_output(
            seven_z,
            &[
                "l".to_string(),
                "-slt".to_string(),
                archive_path.display().to_string(),
            ],
        )?;
        parse_7z_slt(&out)
    } else {
        let out = run_hidden_output(
            "tar",
            &["-tf".to_string(), archive_path.display().to_string()],
        )?;
        out.lines()
            .filter_map(|line| {
                let trimmed = line.trim().replace('\\', "/");
                if trimmed.is_empty() {
                    return None;
                }
                let is_dir = trimmed.ends_with('/');
                let clean = trimmed.trim_matches('/').to_string();
                if clean.is_empty() {
                    None
                } else {
                    Some((clean, is_dir, 0u64))
                }
            })
            .collect()
    };

    let prefix = inner_dir.trim_matches('/').replace('\\', "/");
    let mut children: std::collections::HashMap<String, (bool, u64)> =
        std::collections::HashMap::new();

    for (entry_path, is_dir, size) in raw {
        let norm = entry_path.trim_matches('/').replace('\\', "/");
        if norm.is_empty() {
            continue;
        }
        let rest = if prefix.is_empty() {
            norm.as_str()
        } else if let Some(r) = norm.strip_prefix(&format!("{}/", prefix)) {
            r
        } else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }

        if let Some((first, _)) = rest.split_once('/') {
            // Synthesize intermediate folder
            children
                .entry(first.to_string())
                .and_modify(|e| e.0 = true)
                .or_insert((true, 0));
        } else {
            children
                .entry(rest.to_string())
                .and_modify(|e| {
                    if is_dir {
                        e.0 = true;
                    } else {
                        e.1 = size;
                    }
                })
                .or_insert((is_dir, size));
        }
    }

    let mut entries: Vec<FileEntry> = children
        .into_iter()
        .map(|(name, (is_dir, size))| {
            let inner_full = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", prefix, name)
            };
            let extension = if is_dir {
                String::new()
            } else {
                Path::new(&name)
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default()
            };
            let kind_label = if is_dir {
                "File folder".to_string()
            } else if extension.is_empty() {
                "File".to_string()
            } else {
                format!("{} File", extension.to_uppercase())
            };

            FileEntry {
                name,
                // Store relative inner archive path in `path` for virtual archive entries
                path: PathBuf::from(inner_full),
                is_dir,
                is_hidden: false,
                is_readonly: true,
                size,
                modified: None,
                extension,
                kind_label,
            }
        })
        .collect();

    sort_entries(&mut entries, sort_by, sort_asc);
    Ok(entries)
}

fn parse_7z_slt(output: &str) -> Vec<(String, bool, u64)> {
    let mut results = Vec::new();
    let mut in_entries = false;
    let mut cur_path: Option<String> = None;
    let mut cur_is_dir = false;
    let mut cur_size: u64 = 0;

    let flush = |results: &mut Vec<(String, bool, u64)>,
                 cur_path: &mut Option<String>,
                 cur_is_dir: &mut bool,
                 cur_size: &mut u64| {
        if let Some(p) = cur_path.take() {
            let clean = p.replace('\\', "/").trim_matches('/').to_string();
            if !clean.is_empty() {
                results.push((clean, *cur_is_dir, *cur_size));
            }
        }
        *cur_is_dir = false;
        *cur_size = 0;
    };

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed == "----------" {
            in_entries = true;
            continue;
        }
        if !in_entries {
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut results, &mut cur_path, &mut cur_is_dir, &mut cur_size);
            continue;
        }
        if let Some(val) = trimmed.strip_prefix("Path = ") {
            cur_path = Some(val.to_string());
        } else if let Some(val) = trimmed.strip_prefix("Folder = ") {
            cur_is_dir = val == "+";
        } else if let Some(val) = trimmed.strip_prefix("Size = ") {
            cur_size = val.parse::<u64>().unwrap_or(0);
        }
    }
    flush(&mut results, &mut cur_path, &mut cur_is_dir, &mut cur_size);
    results
}

pub fn extract_single_from_archive(archive_path: &Path, inner_path: &str) -> Result<PathBuf, String> {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    archive_path.hash(&mut hasher);
    inner_path.hash(&mut hasher);
    let temp_dir = std::env::temp_dir()
        .join("rfe_archive_open")
        .join(format!("{:016x}", hasher.finish()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("Temp dir error: {}", e))?;

    let clean_inner = inner_path.trim_matches('/').replace('\\', "/");

    if let Some(seven_z) = find_7z_exe() {
        let args = vec![
            "e".to_string(),
            "-y".to_string(),
            format!("-o{}", temp_dir.display()),
            archive_path.display().to_string(),
            clean_inner.clone(),
        ];
        run_hidden_command(seven_z, &args, None)?;
        let file_name = Path::new(&clean_inner)
            .file_name()
            .ok_or_else(|| "Invalid inner file".to_string())?;
        let extracted = temp_dir.join(file_name);
        if extracted.exists() {
            return Ok(extracted);
        }
    }

    let args = vec![
        "-x".to_string(),
        "-f".to_string(),
        archive_path.display().to_string(),
        "-C".to_string(),
        temp_dir.display().to_string(),
        clean_inner.clone(),
    ];
    run_hidden_command("tar", &args, None)?;
    let extracted = temp_dir.join(clean_inner.replace('/', "\\"));
    if extracted.exists() {
        Ok(extracted)
    } else {
        Err("Failed to extract file from archive".to_string())
    }
}

pub fn create_shortcut(target: &Path) -> Result<PathBuf, String> {
    let parent = target
        .parent()
        .ok_or_else(|| "Cannot create shortcut here".to_string())?;
    let name = target
        .file_stem()
        .or_else(|| target.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Shortcut".to_string());
    let lnk_path = unique_destination(parent, &format!("{} - Shortcut.lnk", name));

    let lnk = lnk_path.display().to_string().replace('\'', "''");
    let tgt = target.display().to_string().replace('\'', "''");
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut('{}'); $s.TargetPath = '{}'; $s.Save()",
        lnk, tgt
    );
    std::thread::spawn(move || {
        let _ = run_powershell_hidden(&script);
    });
    Ok(lnk_path)
}

pub fn open_git_bash(dir: &Path) -> Result<(), String> {
    let candidates = [
        r"C:\Program Files\Git\git-bash.exe",
        r"C:\Program Files (x86)\Git\git-bash.exe",
    ];
    for bin in candidates {
        if Path::new(bin).exists() {
            std::process::Command::new(bin)
                .arg(format!("--cd={}", dir.display()))
                .spawn()
                .map_err(|e| format!("Failed to launch Git Bash: {}", e))?;
            return Ok(());
        }
    }
    Err("Git Bash not installed".to_string())
}

fn run_powershell_hidden(script: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("PowerShell error: {}", e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Operation failed".to_string()
        } else {
            err
        });
    }
    Ok(())
}
