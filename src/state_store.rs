use crate::fs_ops::ViewMode;
use gpui::{Rgba, rgb};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

// ============================================================
// 1. Color Tags (ala macOS Finder)
// ============================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorTag {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl ColorTag {
    pub const ALL: [ColorTag; 6] = [
        ColorTag::Red,
        ColorTag::Orange,
        ColorTag::Yellow,
        ColorTag::Green,
        ColorTag::Blue,
        ColorTag::Purple,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ColorTag::Red => "red",
            ColorTag::Orange => "orange",
            ColorTag::Yellow => "yellow",
            ColorTag::Green => "green",
            ColorTag::Blue => "blue",
            ColorTag::Purple => "purple",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        match s {
            "red" => Some(ColorTag::Red),
            "orange" => Some(ColorTag::Orange),
            "yellow" => Some(ColorTag::Yellow),
            "green" => Some(ColorTag::Green),
            "blue" => Some(ColorTag::Blue),
            "purple" => Some(ColorTag::Purple),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ColorTag::Red => "Red",
            ColorTag::Orange => "Orange",
            ColorTag::Yellow => "Yellow",
            ColorTag::Green => "Green",
            ColorTag::Blue => "Blue",
            ColorTag::Purple => "Purple",
        }
    }

    pub fn color(self) -> Rgba {
        match self {
            ColorTag::Red => rgb(0xef5350),
            ColorTag::Orange => rgb(0xff9800),
            ColorTag::Yellow => rgb(0xffd54f),
            ColorTag::Green => rgb(0x66bb6a),
            ColorTag::Blue => rgb(0x42a5f5),
            ColorTag::Purple => rgb(0xab47bc),
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("rfe"))
}

pub fn load_color_tags() -> HashMap<PathBuf, ColorTag> {
    let mut map = HashMap::new();
    let Some(path) = config_dir().map(|d| d.join("tags.txt")) else {
        return map;
    };
    let Ok(content) = fs::read_to_string(path) else {
        return map;
    };
    for line in content.lines() {
        if let Some((tag_key, path_str)) = line.split_once('|') {
            if let Some(tag) = ColorTag::from_key(tag_key.trim()) {
                let p = PathBuf::from(path_str.trim());
                if p.exists() {
                    map.insert(p, tag);
                }
            }
        }
    }
    map
}

pub fn save_color_tags(tags: &HashMap<PathBuf, ColorTag>) {
    let Some(dir) = config_dir() else { return };
    let _ = fs::create_dir_all(&dir);
    let mut lines: Vec<String> = tags
        .iter()
        .map(|(p, t)| format!("{}|{}", t.key(), p.display()))
        .collect();
    lines.sort();
    let _ = fs::write(dir.join("tags.txt"), lines.join("\n"));
}

// ============================================================
// 2. Session Restore (Tabs + View Mode + Details Pane)
// ============================================================

#[derive(Clone, Debug)]
pub struct SavedSession {
    pub tabs: Vec<String>,
    pub active_tab: usize,
    pub view_mode: ViewMode,
    pub show_details: bool,
}

pub fn load_session() -> Option<SavedSession> {
    let path = config_dir()?.join("session.txt");
    let content = fs::read_to_string(path).ok()?;
    let mut tabs = Vec::new();
    let mut active_tab = 0usize;
    let mut view_mode = ViewMode::List;
    let mut show_details = true;

    for line in content.lines() {
        let t = line.trim();
        if let Some(val) = t.strip_prefix("TAB:") {
            tabs.push(val.to_string());
        } else if let Some(val) = t.strip_prefix("ACTIVE:") {
            active_tab = val.parse().unwrap_or(0);
        } else if let Some(val) = t.strip_prefix("VIEW:") {
            view_mode = if val == "grid" {
                ViewMode::Grid
            } else {
                ViewMode::List
            };
        } else if let Some(val) = t.strip_prefix("DETAILS:") {
            show_details = val != "0";
        }
    }

    if tabs.is_empty() {
        return None;
    }
    if active_tab >= tabs.len() {
        active_tab = 0;
    }
    Some(SavedSession {
        tabs,
        active_tab,
        view_mode,
        show_details,
    })
}

pub fn save_session(tabs: &[String], active_tab: usize, view_mode: ViewMode, show_details: bool) {
    let Some(dir) = config_dir() else { return };
    let _ = fs::create_dir_all(&dir);
    let mut lines = Vec::new();
    lines.push(format!("ACTIVE:{}", active_tab));
    lines.push(format!(
        "VIEW:{}",
        match view_mode {
            ViewMode::List => "list",
            ViewMode::Grid => "grid",
        }
    ));
    lines.push(format!("DETAILS:{}", if show_details { "1" } else { "0" }));
    for t in tabs {
        lines.push(format!("TAB:{}", t));
    }
    let _ = fs::write(dir.join("session.txt"), lines.join("\n"));
}

// ============================================================
// 3. Recycle Bin (via trash::os_limited)
// ============================================================

#[derive(Clone, Debug)]
pub struct RecycleItem {
    pub id: std::ffi::OsString,
    pub name: String,
    pub original_parent: PathBuf,
    pub deleted_at: String,
}

pub fn list_recycle_bin() -> Result<Vec<RecycleItem>, String> {
    #[cfg(target_os = "windows")]
    {
        use chrono::{DateTime, Local};
        let raw = trash::os_limited::list()
            .map_err(|e| format!("Cannot read Recycle Bin: {}", e))?;
        let mut items: Vec<(i64, RecycleItem)> = raw
            .into_iter()
            .map(|it| {
                let ts = it.time_deleted;
                let dt_str = DateTime::from_timestamp(ts, 0)
                    .map(|u| {
                        let local: DateTime<Local> = u.into();
                        local.format("%Y-%m-%d %H:%M").to_string()
                    })
                    .unwrap_or_else(|| "-".to_string());
                (
                    ts,
                    RecycleItem {
                        id: it.id,
                        name: it.name.to_string_lossy().to_string(),
                        original_parent: it.original_parent,
                        deleted_at: dt_str,
                    },
                )
            })
            .collect();
        items.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(items.into_iter().map(|(_, r)| r).collect())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(Vec::new())
    }
}

pub fn restore_recycle_item(target_id: &std::ffi::OsStr) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let all = trash::os_limited::list().map_err(|e| e.to_string())?;
        let matched: Vec<_> = all.into_iter().filter(|it| it.id == target_id).collect();
        if matched.is_empty() {
            return Err("Item not found in Recycle Bin".to_string());
        }
        trash::os_limited::restore_all(matched)
            .map_err(|e| format!("Restore failed: {}", e))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = target_id;
        Ok(())
    }
}

pub fn purge_recycle_item(target_id: &std::ffi::OsStr) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let all = trash::os_limited::list().map_err(|e| e.to_string())?;
        let matched: Vec<_> = all.into_iter().filter(|it| it.id == target_id).collect();
        if matched.is_empty() {
            return Err("Item not found in Recycle Bin".to_string());
        }
        trash::os_limited::purge_all(matched)
            .map_err(|e| format!("Delete permanently failed: {}", e))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = target_id;
        Ok(())
    }
}

pub fn empty_recycle_bin() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::Shell::{
            SHEmptyRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND,
        };
        let hr = unsafe {
            SHEmptyRecycleBinW(
                None,
                None,
                SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
            )
        };
        if hr.is_ok() {
            return Ok(());
        }
        // Fallback to trash crate if native Shell API returned an error
        let all = trash::os_limited::list().map_err(|e| e.to_string())?;
        if all.is_empty() {
            return Ok(());
        }
        trash::os_limited::purge_all(all)
            .map_err(|e| format!("Failed to empty Recycle Bin: {}", e))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(())
    }
}

pub fn serialize_path_opt(p: &Path) -> String {
    p.display().to_string()
}
