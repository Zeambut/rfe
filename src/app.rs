use crate::clipboard_win;
use crate::extras::{
    ArchiveJob, BulkRenameConfig, FolderSizeJob, FolderSizesSnapshot, FolderStatsSnapshot,
    GitStatusInfo, GitStatusJob, HashJob, PortableDevicesJob, PortableExtractJob, PortableListJob,
    PropertiesExtraInfo, PropertiesExtraJob, PropertiesSizeJob,
};
use crate::fs_ops::{
    self, ArchiveFormat, ClipboardOp, DriveInfo, DriveKind, FileEntry, ItemProperties,
    PortableDevice, QuickAccessItem, SortColumn, ViewMode,
};
use crate::hash::FileHashes;
use crate::icons::Icon;
use crate::search::SearchJob;
use crate::state_store::{self, ColorTag, RecycleItem};
use crate::theme::Theme;
use crate::thumbnails::ThumbnailManager;
use crate::transfer::{TransferJob, TransferSnapshot};
use crate::watcher::DirWatcher;
use gpui::{
    AnyElement, AppContext, ClickEvent, ClipboardItem, Context, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ObjectFit,
    ParentElement, Pixels, Point, Render, Rgba, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, Window, div, img, px,
};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

fn rfe_brand_logo_path() -> PathBuf {
    static LOGO_PATH: OnceLock<PathBuf> = OnceLock::new();
    LOGO_PATH
        .get_or_init(|| {
            let bytes = include_bytes!("../assets/rfe_logo.png");
            let dir = std::env::temp_dir().join("rfe_thumbs");
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join("rfe_brand_logo.png");
            let needs_write = std::fs::metadata(&path)
                .map(|m| m.len() != bytes.len() as u64)
                .unwrap_or(true);
            if needs_write {
                let _ = std::fs::write(&path, bytes);
            }
            path
        })
        .clone()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TabLocation {
    Folder(PathBuf),
    Archive {
        archive_path: PathBuf,
        inner_dir: String,
    },
    Portable {
        device_name: String,
        parse_path: String,
        sub_path: Vec<String>,
    },
    ThisPc,
    RecycleBin,
    TagFilter(ColorTag),
}

impl TabLocation {
    fn serialize(&self) -> String {
        match self {
            TabLocation::ThisPc | TabLocation::Portable { .. } => "THISPC".to_string(),
            TabLocation::RecycleBin => "RECYCLEBIN".to_string(),
            TabLocation::TagFilter(t) => format!("TAG:{}", t.key()),
            TabLocation::Folder(p) => format!("DIR:{}", state_store::serialize_path_opt(p)),
            TabLocation::Archive { archive_path, .. } => {
                format!("DIR:{}", state_store::serialize_path_opt(archive_path.parent().unwrap_or(archive_path)))
            }
        }
    }

    fn deserialize(s: &str) -> Option<Self> {
        if s == "THISPC" {
            Some(TabLocation::ThisPc)
        } else if s == "RECYCLEBIN" {
            Some(TabLocation::RecycleBin)
        } else if let Some(k) = s.strip_prefix("TAG:") {
            ColorTag::from_key(k).map(TabLocation::TagFilter)
        } else if let Some(d) = s.strip_prefix("DIR:") {
            let p = PathBuf::from(d);
            if p.is_dir() {
                Some(TabLocation::Folder(p))
            } else {
                None
            }
        } else {
            None
        }
    }
}

#[derive(Clone, Debug)]
enum UndoAction {
    Rename(Vec<(PathBuf, PathBuf)>),
    Move(Vec<(PathBuf, PathBuf)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum InputMode {
    None,
    Filter,
    GoToPath,
    NewFolder,
    NewFile,
    Rename,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BulkRenameField {
    Find,
    Replace,
    Prefix,
    Suffix,
}

#[derive(Clone, Debug)]
struct BulkRenameModalState {
    targets: Vec<(PathBuf, String)>,
    config: BulkRenameConfig,
    active_field: BulkRenameField,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PropertiesTab {
    General,
    Sharing,
    Security,
    PreviousVersions,
    Customize,
    Checksum,
}

#[derive(Clone, Debug)]
struct PropertiesModalState {
    props: ItemProperties,
    name_input: String,
    editing_name: bool,
    readonly: bool,
    hidden: bool,
    tab: PropertiesTab,
    folder_stats: FolderStatsSnapshot,
    extra: PropertiesExtraInfo,
    selected_acl_idx: usize,
    customize_template: &'static str,
    apply_to_subfolders: bool,
}

#[derive(Clone, Debug)]
enum HashDisplay {
    Calculating(PathBuf),
    Ready(PathBuf, String, String),
    Error(PathBuf, String),
}

#[derive(Clone, Debug)]
struct StatusMessage {
    text: String,
    is_error: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThisPcSubmenu {
    View,
    SortBy,
    GroupBy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThisPcSort {
    Name,
    FreeSpace,
    TotalSize,
}

#[derive(Clone, Debug)]
struct ContextMenuState {
    position: Point<Pixels>,
    target_index: Option<usize>,
    show_more: bool,
    compress_submenu: bool,
    compress_extra: bool,
    this_pc_submenu: Option<ThisPcSubmenu>,
}

#[derive(Clone, Debug)]
struct DraggedFiles {
    paths: Vec<PathBuf>,
    label: String,
}

struct DragBadge {
    label: String,
}

impl Render for DragBadge {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(Theme::bg_toolbar())
            .border_1()
            .border_color(Theme::accent())
            .text_xs()
            .text_color(Theme::text_primary())
            .child(self.label.clone())
    }
}

#[derive(Clone, Debug)]
struct ExplorerTab {
    location: TabLocation,
    history_back: Vec<TabLocation>,
    history_forward: Vec<TabLocation>,
    selected_indices: BTreeSet<usize>,
    primary_index: Option<usize>,
    selection_anchor: Option<usize>,
    filter_query: String,
}

impl ExplorerTab {
    fn new(location: TabLocation) -> Self {
        Self {
            location,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            selected_indices: BTreeSet::new(),
            primary_index: None,
            selection_anchor: None,
            filter_query: String::new(),
        }
    }

    fn title(&self) -> String {
        match &self.location {
            TabLocation::ThisPc => "This PC".to_string(),
            TabLocation::RecycleBin => "Recycle Bin".to_string(),
            TabLocation::TagFilter(t) => format!("Tag: {}", t.label()),
            TabLocation::Folder(path) => path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.display().to_string()),
            TabLocation::Archive {
                archive_path,
                inner_dir,
            } => {
                if !inner_dir.is_empty() {
                    inner_dir
                        .rsplit('/')
                        .next()
                        .unwrap_or(inner_dir)
                        .to_string()
                } else {
                    archive_path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "Archive".to_string())
                }
            }
            TabLocation::Portable {
                device_name,
                sub_path,
                ..
            } => sub_path
                .last()
                .cloned()
                .unwrap_or_else(|| device_name.clone()),
        }
    }

    fn current_dir(&self) -> Option<&PathBuf> {
        match &self.location {
            TabLocation::Folder(p) => Some(p),
            TabLocation::Archive { .. }
            | TabLocation::Portable { .. }
            | TabLocation::ThisPc
            | TabLocation::RecycleBin
            | TabLocation::TagFilter(_) => None,
        }
    }

    fn clear_selection(&mut self) {
        self.selected_indices.clear();
        self.primary_index = None;
        self.selection_anchor = None;
    }

    fn select_single(&mut self, idx: usize) {
        self.selected_indices.clear();
        self.selected_indices.insert(idx);
        self.primary_index = Some(idx);
        self.selection_anchor = Some(idx);
    }
}

pub struct RfeApp {
    focus_handle: FocusHandle,
    tabs: Vec<ExplorerTab>,
    active_tab: usize,
    entries: Vec<FileEntry>,
    quick_access: Vec<QuickAccessItem>,
    pinned_folders: Vec<PathBuf>,
    drives_detailed: Vec<DriveInfo>,
    sort_by: SortColumn,
    sort_asc: bool,
    show_hidden: bool,
    show_super_hidden: bool,
    show_details: bool,
    view_mode: ViewMode,
    input_mode: InputMode,
    input_buffer: String,
    clipboard: Option<ClipboardOp>,
    preview_text: Option<String>,
    status_message: Option<StatusMessage>,
    context_menu: Option<ContextMenuState>,
    watcher: Option<DirWatcher>,
    thumbnails: ThumbnailManager,
    active_transfer: Option<TransferJob>,
    transfer_snapshot: Option<TransferSnapshot>,
    active_search: Option<SearchJob>,
    search_version: u64,
    search_scanned: usize,
    search_running: bool,
    // 1. Dual-Pane Split View
    split_view: bool,
    secondary_dir: PathBuf,
    secondary_entries: Vec<FileEntry>,
    secondary_selected: Option<usize>,
    // 2. Folder Size Calculator (toggleable via Sizes button)
    show_folder_sizes: bool,
    folder_size_job: Option<FolderSizeJob>,
    folder_sizes: FolderSizesSnapshot,
    // 3. Quick Look (Spacebar)
    quick_look_open: bool,
    // 4. Bulk / Batch Rename
    bulk_rename: Option<BulkRenameModalState>,
    // 5. Instant File Hash (SHA-256 & MD5)
    hash_job: Option<HashJob>,
    hash_display: Option<HashDisplay>,
    // 6. Git Status Badge
    git_job: Option<GitStatusJob>,
    git_status: Option<GitStatusInfo>,
    // 7. Async Archive Job (Compress / Extract without UI freeze)
    archive_job: Option<ArchiveJob>,
    // 8. Custom RFE Dark Fluent Properties Modal
    properties_modal: Option<PropertiesModalState>,
    properties_size_job: Option<PropertiesSizeJob>,
    properties_extra_job: Option<PropertiesExtraJob>,
    // 9. Undo stack, Color Tags, and Recycle Bin
    undo_stack: Vec<UndoAction>,
    color_tags: HashMap<PathBuf, ColorTag>,
    recycle_items: Vec<RecycleItem>,
    // 10. This PC view options & USB/MTP hot-plug tracking
    this_pc_sort: ThisPcSort,
    this_pc_sort_asc: bool,
    this_pc_group_by: bool,
    last_drives_mask: u32,
    portable_devices: Vec<PortableDevice>,
    portable_job: Option<PortableDevicesJob>,
    last_portable_scan: Instant,
    portable_list_job: Option<PortableListJob>,
    portable_list_version: u64,
    portable_extract_job: Option<PortableExtractJob>,
}

impl Focusable for RfeApp {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl RfeApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let has_cli_arg = std::env::args().nth(1).is_some();
        let (initial_tabs, initial_active, initial_view, initial_details) = if has_cli_arg {
            (
                vec![ExplorerTab::new(TabLocation::Folder(
                    fs_ops::initial_directory(),
                ))],
                0,
                ViewMode::List,
                true,
            )
        } else if let Some(sess) = state_store::load_session() {
            let restored: Vec<ExplorerTab> = sess
                .tabs
                .iter()
                .filter_map(|s| TabLocation::deserialize(s))
                .map(ExplorerTab::new)
                .collect();
            if restored.is_empty() {
                (
                    vec![ExplorerTab::new(TabLocation::Folder(
                        fs_ops::initial_directory(),
                    ))],
                    0,
                    sess.view_mode,
                    sess.show_details,
                )
            } else {
                let act = sess.active_tab.min(restored.len() - 1);
                (restored, act, sess.view_mode, sess.show_details)
            }
        } else {
            (
                vec![ExplorerTab::new(TabLocation::Folder(
                    fs_ops::initial_directory(),
                ))],
                0,
                ViewMode::List,
                true,
            )
        };

        let mut app = Self {
            focus_handle,
            tabs: initial_tabs,
            active_tab: initial_active,
            entries: Vec::new(),
            quick_access: fs_ops::quick_access_items(),
            pinned_folders: fs_ops::load_pinned_folders(),
            drives_detailed: fs_ops::list_drives_detailed(),
            sort_by: SortColumn::Name,
            sort_asc: true,
            show_hidden: fs_ops::default_show_hidden(),
            show_super_hidden: fs_ops::default_show_super_hidden(),
            show_details: initial_details,
            view_mode: initial_view,
            input_mode: InputMode::None,
            input_buffer: String::new(),
            clipboard: None,
            preview_text: None,
            status_message: None,
            context_menu: None,
            watcher: None,
            thumbnails: ThumbnailManager::new(),
            active_transfer: None,
            transfer_snapshot: None,
            active_search: None,
            search_version: 0,
            search_scanned: 0,
            search_running: false,
            split_view: false,
            secondary_dir: fs_ops::initial_directory(),
            secondary_entries: Vec::new(),
            secondary_selected: None,
            show_folder_sizes: false,
            folder_size_job: None,
            folder_sizes: FolderSizesSnapshot::default(),
            quick_look_open: false,
            bulk_rename: None,
            hash_job: None,
            hash_display: None,
            git_job: None,
            git_status: None,
            archive_job: None,
            properties_modal: None,
            properties_size_job: None,
            properties_extra_job: None,
            undo_stack: Vec::new(),
            color_tags: state_store::load_color_tags(),
            recycle_items: Vec::new(),
            this_pc_sort: ThisPcSort::Name,
            this_pc_sort_asc: true,
            this_pc_group_by: true,
            last_drives_mask: fs_ops::logical_drives_mask(),
            portable_devices: Vec::new(),
            portable_job: Some(PortableDevicesJob::spawn()),
            last_portable_scan: Instant::now(),
            portable_list_job: None,
            portable_list_version: 0,
            portable_extract_job: None,
        };
        app.reload_entries();
        app.reload_secondary();
        app.reset_watcher();

        // Background ticker: polls real-time DirWatcher, video thumbnail cache, and transfer progress
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let keep_going = weak.update(cx, |this, cx| {
                this.poll_background_events(cx);
            });
            if keep_going.is_err() {
                break;
            }
        })
        .detach();

        // Auto-trim working-set RAM when window loses focus / is minimized
        cx.observe_window_activation(window, |_this, window, _cx| {
            if !window.is_window_active() {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(250));
                    crate::thumbnails::trim_process_memory();
                });
            }
        })
        .detach();

        // One-shot post-startup memory trim after initial GPU/UI allocations settle
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(2500));
            crate::thumbnails::trim_process_memory();
        });

        app
    }

    fn poll_background_events(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;

        // 1. Real-time file watcher auto-refresh (only when not actively displaying search results)
        if self.tab().filter_query.trim().is_empty() {
            if let Some(watcher) = &self.watcher {
                if watcher.take_dirty() {
                    self.reload_entries();
                    changed = true;
                }
            }
        }

        // 1b. Async streaming background search
        if let Some(job) = &self.active_search {
            let snap = job.snapshot();
            if snap.version != self.search_version {
                self.search_version = snap.version;
                self.search_scanned = snap.scanned;
                self.search_running = !snap.done;
                self.entries = snap.results;
                if self.tab().selected_indices.is_empty() && !self.entries.is_empty() {
                    self.tab_mut().select_single(0);
                    self.update_preview();
                }
                if snap.done {
                    self.active_search = None;
                }
                changed = true;
            }
        }

        // 2. Async native video thumbnails ready
        if self.thumbnails.take_updated() {
            changed = true;
        }

        // 3. Background Copy/Move transfer progress
        if let Some(job) = &self.active_transfer {
            let snap = job.snapshot();
            let done = snap.finished;
            self.transfer_snapshot = Some(snap.clone());
            changed = true;

            if done {
                self.active_transfer = None;
                self.transfer_snapshot = None;
                if let Some(err) = snap.error {
                    self.set_error(err);
                } else if snap.cancelled {
                    self.set_info("Transfer cancelled");
                } else {
                    if snap.is_move && !snap.completed_moves.is_empty() {
                        self.undo_stack.push(UndoAction::Move(snap.completed_moves));
                    }
                    let verb = if snap.is_move { "Moved" } else { "Copied" };
                    self.set_info(format!(
                        "{} {} {}",
                        verb,
                        snap.item_count,
                        if snap.item_count == 1 { "item" } else { "items" }
                    ));
                }
                self.drives_detailed = fs_ops::list_drives_detailed();
                self.reload_entries();
                if self.split_view {
                    self.reload_secondary();
                }
            }
        }

        // 4. Folder size calculator (Mini WizTree)
        if let Some(job) = &self.folder_size_job {
            let snap = job.snapshot();
            if snap.version != self.folder_sizes.version {
                let done = snap.done;
                self.folder_sizes = snap;
                if done {
                    self.folder_size_job = None;
                }
                changed = true;
            }
        }

        // 5. Git status background check
        if let Some(job) = &self.git_job {
            if let Some(res) = job.take_if_ready() {
                self.git_status = res;
                self.git_job = None;
                changed = true;
            }
        }

        // 6. Instant file hash (SHA-256 & MD5)
        if let Some(job) = &self.hash_job {
            if let Some(res) = job.take_if_ready() {
                let path = job.path.clone();
                self.hash_display = Some(match res {
                    Ok(FileHashes { sha256, md5 }) => HashDisplay::Ready(path, sha256, md5),
                    Err(e) => HashDisplay::Error(path, e),
                });
                self.hash_job = None;
                changed = true;
            }
        }

        // 7. Async background archive compress/extract
        if let Some(job) = &self.archive_job {
            if let Some(res) = job.take_if_ready() {
                self.archive_job = None;
                match res {
                    Ok(out) => {
                        self.set_info(format!(
                            "Finished: {}",
                            out.file_name().unwrap_or_default().to_string_lossy()
                        ));
                        self.reload_entries();
                        if self.split_view {
                            self.reload_secondary();
                        }
                    }
                    Err(e) => self.set_error(e),
                }
                changed = true;
            }
        }

        // 8. Custom Properties Modal live folder size & file/folder count
        if let Some(job) = &self.properties_size_job {
            let snap = job.snapshot();
            if let Some(modal) = &mut self.properties_modal {
                if snap.version != modal.folder_stats.version {
                    let done = snap.done;
                    modal.folder_stats = snap;
                    if done {
                        self.properties_size_job = None;
                    }
                    changed = true;
                }
            } else {
                self.properties_size_job = None;
            }
        }

        // 8b. Custom Properties Modal Sharing / Security / Previous Versions data
        if let Some(job) = &self.properties_extra_job {
            if let Some(info) = job.take_if_ready() {
                if let Some(modal) = &mut self.properties_modal {
                    modal.extra = info;
                }
                self.properties_extra_job = None;
                changed = true;
            }
        }

        // 9. Hot-plug USB / Drive auto-detection (instant Win32 bitmask check)
        let current_mask = fs_ops::logical_drives_mask();
        if current_mask != self.last_drives_mask {
            self.last_drives_mask = current_mask;
            self.drives_detailed = fs_ops::list_drives_detailed();
            if self.portable_job.is_none() {
                self.portable_job = Some(PortableDevicesJob::spawn());
                self.last_portable_scan = Instant::now();
            }
            if let Some(cur_dir) = self.tab().current_dir() {
                if !cur_dir.exists() {
                    self.navigate_to_location(TabLocation::ThisPc, false);
                    self.set_info("Drive disconnected");
                }
            }
            changed = true;
        }

        // 10. MTP / Portable devices (Android / iPhone / Camera) background scan
        if let Some(job) = &self.portable_job {
            if let Some(devices) = job.take_if_ready() {
                self.portable_job = None;
                if devices != self.portable_devices {
                    self.portable_devices = devices;
                    changed = true;
                }
            }
        } else if self.tab().location == TabLocation::ThisPc
            && self.last_portable_scan.elapsed() >= Duration::from_secs(4)
        {
            self.portable_job = Some(PortableDevicesJob::spawn());
            self.last_portable_scan = Instant::now();
        }

        // 10b. Async MTP directory listing
        if let Some(job) = &self.portable_list_job {
            if let Some(res) = job.take_if_ready() {
                let ver = job.version;
                self.portable_list_job = None;
                if ver == self.portable_list_version
                    && matches!(self.tab().location, TabLocation::Portable { .. })
                {
                    match res {
                        Ok(mut entries) => {
                            let sort_by = self.sort_by.clone();
                            let asc = self.sort_asc;
                            entries.sort_by(|a, b| {
                                let dir_ord = b.is_dir.cmp(&a.is_dir);
                                if dir_ord != std::cmp::Ordering::Equal {
                                    return dir_ord;
                                }
                                let ord = match sort_by {
                                    SortColumn::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                                    SortColumn::Size => a.size.cmp(&b.size),
                                    SortColumn::Kind => a.kind_label.to_lowercase().cmp(&b.kind_label.to_lowercase()),
                                    SortColumn::Modified => a.modified.cmp(&b.modified),
                                };
                                if asc { ord } else { ord.reverse() }
                            });
                            self.entries = entries;
                            if !self.entries.is_empty() {
                                self.tab_mut().select_single(0);
                            } else {
                                self.tab_mut().clear_selection();
                            }
                            self.status_message = None;
                        }
                        Err(err) => {
                            self.entries.clear();
                            self.tab_mut().clear_selection();
                            self.set_error(err);
                        }
                    }
                    changed = true;
                }
            }
        }

        // 10c. Async MTP file open / copy to Downloads
        if let Some(job) = &self.portable_extract_job {
            if let Some(res) = job.take_if_ready() {
                let open_after = job.open_after;
                let item_name = job.item_name.clone();
                self.portable_extract_job = None;
                match res {
                    Ok(path) => {
                        if open_after {
                            if let Err(err) = fs_ops::open_with_system(&path) {
                                self.set_error(err);
                            } else {
                                self.set_info(format!("Opened {}", item_name));
                            }
                        } else {
                            self.set_info(format!("Copied {} to {}", item_name, path.parent().map(|p| p.display().to_string()).unwrap_or_default()));
                        }
                    }
                    Err(err) => self.set_error(err),
                }
                changed = true;
            }
        }

        if changed {
            cx.notify();
        }
    }

    fn reset_watcher(&mut self) {
        self.watcher = self.tab().current_dir().cloned().map(DirWatcher::watch);
    }

    fn tab(&self) -> &ExplorerTab {
        &self.tabs[self.active_tab]
    }

    fn tab_mut(&mut self) -> &mut ExplorerTab {
        &mut self.tabs[self.active_tab]
    }

    fn persist_session(&self) {
        let tabs: Vec<String> = self.tabs.iter().map(|t| t.location.serialize()).collect();
        state_store::save_session(&tabs, self.active_tab, self.view_mode, self.show_details);
    }

    fn perform_undo(&mut self) {
        let Some(action) = self.undo_stack.pop() else {
            self.set_info("Nothing to undo");
            return;
        };
        match action {
            UndoAction::Rename(pairs) => {
                let mut undone = 0usize;
                for (old_path, new_path) in pairs.into_iter().rev() {
                    if new_path.exists() && !old_path.exists() {
                        if std::fs::rename(&new_path, &old_path).is_ok() {
                            undone += 1;
                        }
                    }
                }
                self.set_info(format!("Undid rename ({} items)", undone));
                self.reload_entries();
            }
            UndoAction::Move(pairs) => {
                let mut undone = 0usize;
                for (orig_path, dest_path) in pairs.into_iter().rev() {
                    if dest_path.exists() && !orig_path.exists() {
                        if std::fs::rename(&dest_path, &orig_path).is_ok() {
                            undone += 1;
                        }
                    }
                }
                self.set_info(format!("Undid move ({} items)", undone));
                self.reload_entries();
                if self.split_view {
                    self.reload_secondary();
                }
            }
        }
    }

    fn set_color_tag_for_selected(&mut self, tag: Option<ColorTag>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        for p in paths {
            match tag {
                Some(t) => {
                    self.color_tags.insert(p, t);
                }
                None => {
                    self.color_tags.remove(&p);
                }
            }
        }
        state_store::save_color_tags(&self.color_tags);
        if matches!(self.tab().location, TabLocation::TagFilter(_)) {
            self.reload_entries();
        }
    }

    fn add_tab(&mut self, loc: Option<TabLocation>) {
        let location = loc.unwrap_or_else(|| self.tab().location.clone());
        self.tabs.push(ExplorerTab::new(location));
        self.active_tab = self.tabs.len() - 1;
        self.input_mode = InputMode::None;
        self.input_buffer.clear();
        self.context_menu = None;
        self.reload_entries();
        self.reset_watcher();
        self.persist_session();
    }

    fn switch_tab(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active_tab {
            self.active_tab = index;
            self.input_mode = InputMode::None;
            self.input_buffer.clear();
            self.context_menu = None;
            self.reload_entries();
            self.reset_watcher();
            self.persist_session();
        }
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        } else if index < self.active_tab {
            self.active_tab -= 1;
        }
        self.context_menu = None;
        self.reload_entries();
        self.reset_watcher();
        self.persist_session();
    }

    fn reload_secondary(&mut self) {
        if let Ok(entries) = fs_ops::read_directory(
            &self.secondary_dir,
            self.show_hidden,
            self.show_super_hidden,
            &self.sort_by,
            self.sort_asc,
        ) {
            self.secondary_entries = entries;
            if self
                .secondary_selected
                .is_some_and(|i| i >= self.secondary_entries.len())
            {
                self.secondary_selected = None;
            }
        }
    }

    fn start_folder_size_scan(&mut self) {
        self.folder_size_job = None;
        self.folder_sizes = FolderSizesSnapshot::default();
        if !self.show_folder_sizes {
            return;
        }
        let folders: Vec<PathBuf> = self
            .entries
            .iter()
            .filter(|e| e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        if !folders.is_empty() {
            self.folder_size_job = Some(FolderSizeJob::start(folders));
        }
    }

    fn start_git_status_check(&mut self) {
        self.git_job = None;
        self.git_status = None;
        if let Some(dir) = self.tab().current_dir().cloned() {
            self.git_job = Some(GitStatusJob::start(dir));
        }
    }

    fn open_properties_modal(&mut self, path: PathBuf) {
        self.context_menu = None;
        self.properties_size_job = None;
        self.properties_extra_job = None;
        match fs_ops::read_item_properties(&path) {
            Ok(props) => {
                if props.is_dir {
                    self.properties_size_job = Some(PropertiesSizeJob::start(path.clone()));
                }
                self.properties_extra_job = Some(PropertiesExtraJob::start(path));
                self.properties_modal = Some(PropertiesModalState {
                    name_input: props.name.clone(),
                    editing_name: false,
                    readonly: props.readonly,
                    hidden: props.hidden,
                    tab: PropertiesTab::General,
                    folder_stats: FolderStatsSnapshot::default(),
                    extra: PropertiesExtraInfo::default(),
                    selected_acl_idx: 0,
                    customize_template: "General items",
                    apply_to_subfolders: false,
                    props,
                });
            }
            Err(err) => self.set_error(err),
        }
    }

    fn close_properties_modal(&mut self) {
        self.properties_modal = None;
        self.properties_size_job = None;
        self.properties_extra_job = None;
    }

    fn apply_properties_modal(&mut self, close_after: bool) {
        let Some(mut modal) = self.properties_modal.clone() else {
            return;
        };

        let mut current_path = modal.props.path.clone();
        let trimmed_name = modal.name_input.trim().to_string();

        if !trimmed_name.is_empty() && trimmed_name != modal.props.name {
            let old_p = current_path.clone();
            match fs_ops::rename_item(&current_path, &trimmed_name) {
                Ok(new_path) => {
                    self.undo_stack
                        .push(UndoAction::Rename(vec![(old_p, new_path.clone())]));
                    current_path = new_path;
                    modal.props.path = current_path.clone();
                    modal.props.name = trimmed_name;
                }
                Err(err) => {
                    self.set_error(err);
                    return;
                }
            }
        }

        if modal.readonly != modal.props.readonly || modal.hidden != modal.props.hidden {
            if let Err(err) =
                fs_ops::apply_item_attributes(&current_path, modal.readonly, modal.hidden)
            {
                self.set_error(err);
                return;
            }
            modal.props.readonly = modal.readonly;
            modal.props.hidden = modal.hidden;
        }

        self.set_info("Updated properties");
        self.reload_entries();

        if close_after {
            self.close_properties_modal();
        } else {
            modal.editing_name = false;
            self.properties_modal = Some(modal);
        }
    }

    fn start_compress(&mut self, paths: Vec<PathBuf>, dest_dir: PathBuf, fmt: ArchiveFormat) {
        if self.archive_job.is_some() {
            self.set_error("An archive operation is already running");
            return;
        }
        let job = ArchiveJob::compress(paths, dest_dir, fmt);
        self.set_info(job.label.clone());
        self.archive_job = Some(job);
    }

    fn start_extract(&mut self, archive_path: PathBuf) {
        if self.archive_job.is_some() {
            self.set_error("An archive operation is already running");
            return;
        }
        let job = ArchiveJob::extract(archive_path);
        self.set_info(job.label.clone());
        self.archive_job = Some(job);
    }

    fn start_hash_for_selected(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        if entry.is_dir {
            self.set_error("Cannot hash a folder - select a file");
            return;
        }
        self.hash_display = Some(HashDisplay::Calculating(entry.path.clone()));
        self.hash_job = Some(HashJob::start(entry.path));
    }

    fn open_bulk_rename(&mut self) {
        let targets: Vec<(PathBuf, String)> = self
            .selected_entries()
            .into_iter()
            .map(|e| (e.path.clone(), e.name.clone()))
            .collect();
        if targets.is_empty() {
            return;
        }
        self.context_menu = None;
        self.bulk_rename = Some(BulkRenameModalState {
            targets,
            config: BulkRenameConfig::default(),
            active_field: BulkRenameField::Replace,
        });
    }

    fn apply_bulk_rename(&mut self) {
        let Some(modal) = self.bulk_rename.take() else {
            return;
        };
        let mut renamed_pairs = Vec::new();
        let mut errors = 0usize;
        for (i, (old_path, orig_name)) in modal.targets.iter().enumerate() {
            let new_name = modal.config.preview_name(orig_name, i);
            if new_name != *orig_name && !new_name.trim().is_empty() {
                match fs_ops::rename_item(old_path, &new_name) {
                    Ok(new_path) => renamed_pairs.push((old_path.clone(), new_path)),
                    Err(_) => errors += 1,
                }
            }
        }
        let renamed_count = renamed_pairs.len();
        if !renamed_pairs.is_empty() {
            self.undo_stack.push(UndoAction::Rename(renamed_pairs));
        }
        if errors > 0 {
            self.set_error(format!(
                "Renamed {} items ({} skipped/failed)",
                renamed_count, errors
            ));
        } else {
            self.set_info(format!("Renamed {} items", renamed_count));
        }
        self.reload_entries();
    }

    fn cancel_active_search(&mut self) {
        if let Some(job) = self.active_search.take() {
            job.cancel();
        }
        self.search_running = false;
        self.search_scanned = 0;
        self.search_version = 0;
    }

    fn reload_entries(&mut self) {
        self.cancel_active_search();

        let filter_query = self.tab().filter_query.trim().to_string();
        if !filter_query.is_empty() {
            let roots: Vec<PathBuf> = match &self.tab().location {
                TabLocation::ThisPc
                | TabLocation::RecycleBin
                | TabLocation::TagFilter(_)
                | TabLocation::Portable { .. } => self
                    .drives_detailed
                    .iter()
                    .map(|d| d.path.clone())
                    .collect(),
                TabLocation::Folder(dir) => vec![dir.clone()],
                TabLocation::Archive { archive_path, .. } => archive_path
                    .parent()
                    .map(|p| vec![p.to_path_buf()])
                    .unwrap_or_default(),
            };
            self.entries.clear();
            self.tab_mut().clear_selection();
            self.preview_text = None;
            self.search_running = true;
            self.search_scanned = 0;
            self.search_version = 0;
            self.active_search = Some(SearchJob::start(
                roots,
                filter_query,
                self.show_hidden,
                self.show_super_hidden,
                self.sort_by.clone(),
                self.sort_asc,
            ));
            return;
        }

        match self.tab().location.clone() {
            TabLocation::RecycleBin => {
                self.entries.clear();
                match state_store::list_recycle_bin() {
                    Ok(items) => self.recycle_items = items,
                    Err(e) => self.set_error(e),
                }
                self.preview_text = None;
                self.git_status = None;
                return;
            }
            TabLocation::TagFilter(tag) => {
                let mut tagged_entries = Vec::new();
                for (path, t) in &self.color_tags {
                    if *t != tag || !path.exists() {
                        continue;
                    }
                    let meta = std::fs::symlink_metadata(path).ok();
                    let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.display().to_string());
                    let ext = if is_dir {
                        String::new()
                    } else {
                        path.extension()
                            .map(|e| e.to_string_lossy().to_lowercase())
                            .unwrap_or_default()
                    };
                    let kind_label = if is_dir {
                        "File folder".to_string()
                    } else if ext.is_empty() {
                        "File".to_string()
                    } else {
                        format!("{} File", ext.to_uppercase())
                    };
                    tagged_entries.push(FileEntry {
                        name,
                        path: path.clone(),
                        is_dir,
                        is_hidden: false,
                        is_readonly: meta
                            .as_ref()
                            .map(|m| m.permissions().readonly())
                            .unwrap_or(false),
                        size: if is_dir {
                            0
                        } else {
                            meta.as_ref().map(|m| m.len()).unwrap_or(0)
                        },
                        modified: meta.and_then(|m| m.modified().ok()),
                        extension: ext,
                        kind_label,
                    });
                }
                fs_ops::sort_entries(&mut tagged_entries, &self.sort_by, self.sort_asc);
                self.entries = tagged_entries;
                if !self.entries.is_empty() {
                    self.tab_mut().select_single(0);
                    self.update_preview();
                } else {
                    self.tab_mut().clear_selection();
                    self.preview_text = None;
                }
                self.git_status = None;
                return;
            }
            TabLocation::Archive {
                archive_path,
                inner_dir,
            } => {
                match fs_ops::list_archive_directory(
                    &archive_path,
                    &inner_dir,
                    &self.sort_by,
                    self.sort_asc,
                ) {
                    Ok(entries) => {
                        self.entries = entries;
                        if !self.entries.is_empty() {
                            self.tab_mut().select_single(0);
                        } else {
                            self.tab_mut().clear_selection();
                        }
                        self.preview_text = None;
                        self.git_status = None;
                    }
                    Err(err) => self.set_error(err),
                }
                return;
            }
            TabLocation::Portable {
                device_name,
                parse_path,
                sub_path,
            } => {
                self.portable_list_version = self.portable_list_version.wrapping_add(1);
                let ver = self.portable_list_version;
                self.entries.clear();
                self.tab_mut().clear_selection();
                self.preview_text = None;
                self.git_status = None;
                self.set_info(format!("Loading {}...", device_name));
                self.portable_list_job = Some(PortableListJob::spawn(
                    ver,
                    device_name,
                    parse_path,
                    sub_path,
                ));
                return;
            }
            TabLocation::ThisPc | TabLocation::Folder(_) => {}
        }

        let Some(current_dir) = self.tab().current_dir().cloned() else {
            self.entries.clear();
            self.drives_detailed = fs_ops::list_drives_detailed();
            self.preview_text = None;
            return;
        };

        let prev_selected_paths: Vec<PathBuf> = self
            .selected_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect();

        match fs_ops::read_directory(
            &current_dir,
            self.show_hidden,
            self.show_super_hidden,
            &self.sort_by,
            self.sort_asc,
        ) {
            Ok(entries) => {
                self.entries = entries;
                let mut new_sel = BTreeSet::new();
                for prev in prev_selected_paths {
                    if let Some(pos) = self.entries.iter().position(|e| e.path == prev) {
                        new_sel.insert(pos);
                    }
                }
                if new_sel.is_empty() && !self.entries.is_empty() {
                    new_sel.insert(0);
                }
                let first = new_sel.iter().next().copied();
                let tab = self.tab_mut();
                tab.selected_indices = new_sel;
                tab.primary_index = first;
                if tab.selection_anchor.is_none() {
                    tab.selection_anchor = first;
                }
                self.update_preview();
                self.start_folder_size_scan();
                self.start_git_status_check();
            }
            Err(err) => {
                self.set_error(err);
            }
        }
    }

    fn navigate_to_location(&mut self, loc: TabLocation, record_history: bool) {
        if let TabLocation::Folder(ref path) = loc {
            if !path.is_dir() {
                self.set_error(format!("Not a directory: {}", path.display()));
                return;
            }
        }
        let current = self.tab().location.clone();
        let location_changed = current != loc;
        if record_history && location_changed {
            let tab = self.tab_mut();
            tab.history_back.push(current);
            tab.history_forward.clear();
        }
        if location_changed {
            self.thumbnails.clear_cache();
        }
        let tab = self.tab_mut();
        tab.location = loc;
        tab.filter_query.clear();
        tab.clear_selection();
        self.status_message = None;
        self.context_menu = None;
        self.reload_entries();
        self.reset_watcher();
        self.persist_session();
        if location_changed {
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(120));
                crate::thumbnails::trim_process_memory();
            });
        }
    }

    fn navigate_to(&mut self, path: PathBuf, record_history: bool) {
        self.navigate_to_location(TabLocation::Folder(path), record_history);
    }

    fn go_back(&mut self) {
        let prev = self.tab_mut().history_back.pop();
        if let Some(prev_loc) = prev {
            let current = self.tab().location.clone();
            self.tab_mut().history_forward.push(current);
            self.navigate_to_location(prev_loc, false);
        }
    }

    fn go_forward(&mut self) {
        let next = self.tab_mut().history_forward.pop();
        if let Some(next_loc) = next {
            let current = self.tab().location.clone();
            self.tab_mut().history_back.push(current);
            self.navigate_to_location(next_loc, false);
        }
    }

    fn go_up(&mut self) {
        match self.tab().location.clone() {
            TabLocation::ThisPc | TabLocation::RecycleBin | TabLocation::TagFilter(_) => {}
            TabLocation::Folder(p) => {
                if let Some(parent) = p.parent().map(|pp| pp.to_path_buf()) {
                    self.navigate_to(parent, true);
                } else {
                    self.navigate_to_location(TabLocation::ThisPc, true);
                }
            }
            TabLocation::Archive {
                archive_path,
                inner_dir,
            } => {
                if inner_dir.is_empty() {
                    if let Some(parent) = archive_path.parent().map(|p| p.to_path_buf()) {
                        self.navigate_to(parent, true);
                    }
                } else {
                    let next_inner = match inner_dir.rsplit_once('/') {
                        Some((parent_inner, _)) => parent_inner.to_string(),
                        None => String::new(),
                    };
                    self.navigate_to_location(
                        TabLocation::Archive {
                            archive_path,
                            inner_dir: next_inner,
                        },
                        true,
                    );
                }
            }
            TabLocation::Portable {
                device_name,
                parse_path,
                mut sub_path,
            } => {
                if sub_path.is_empty() {
                    self.navigate_to_location(TabLocation::ThisPc, true);
                } else {
                    sub_path.pop();
                    self.navigate_to_location(
                        TabLocation::Portable {
                            device_name,
                            parse_path,
                            sub_path,
                        },
                        true,
                    );
                }
            }
        }
    }

    fn selected_entry(&self) -> Option<&FileEntry> {
        self.tab()
            .primary_index
            .and_then(|idx| self.entries.get(idx))
            .or_else(|| {
                self.tab()
                    .selected_indices
                    .iter()
                    .next()
                    .and_then(|&idx| self.entries.get(idx))
            })
    }

    fn selected_entries(&self) -> Vec<&FileEntry> {
        self.tab()
            .selected_indices
            .iter()
            .filter_map(|&idx| self.entries.get(idx))
            .collect()
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect()
    }

    fn handle_item_click(&mut self, idx: usize, event: &ClickEvent) {
        if idx >= self.entries.len() {
            return;
        }
        self.context_menu = None;
        let mods = event.modifiers();

        if mods.shift {
            let anchor = self.tab().selection_anchor.unwrap_or(idx);
            let (start, end) = if anchor <= idx {
                (anchor, idx)
            } else {
                (idx, anchor)
            };
            let tab = self.tab_mut();
            if !mods.control {
                tab.selected_indices.clear();
            }
            for i in start..=end {
                tab.selected_indices.insert(i);
            }
            tab.primary_index = Some(idx);
        } else if mods.control {
            let tab = self.tab_mut();
            if tab.selected_indices.contains(&idx) {
                tab.selected_indices.remove(&idx);
                if tab.primary_index == Some(idx) {
                    tab.primary_index = tab.selected_indices.iter().next().copied();
                }
            } else {
                tab.selected_indices.insert(idx);
                tab.primary_index = Some(idx);
                tab.selection_anchor = Some(idx);
            }
        } else {
            self.tab_mut().select_single(idx);
            if event.click_count() >= 2 {
                self.open_selected();
                return;
            }
        }
        self.update_preview();
    }

    fn select_all(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let len = self.entries.len();
        let tab = self.tab_mut();
        tab.selected_indices = (0..len).collect();
        tab.primary_index = Some(0);
        tab.selection_anchor = Some(0);
        self.update_preview();
    }

    fn open_selected(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };

        if let TabLocation::Portable {
            device_name,
            parse_path,
            mut sub_path,
        } = self.tab().location.clone()
        {
            if entry.is_dir {
                sub_path.push(entry.name.clone());
                self.navigate_to_location(
                    TabLocation::Portable {
                        device_name,
                        parse_path,
                        sub_path,
                    },
                    true,
                );
            } else {
                let cache_dir = std::env::temp_dir().join("rfe_mtp_cache");
                self.set_info(format!("Opening {} from {}...", entry.name, device_name));
                self.portable_extract_job = Some(PortableExtractJob::spawn(
                    parse_path,
                    sub_path,
                    entry.name.clone(),
                    cache_dir,
                    true,
                ));
            }
            return;
        }

        if let TabLocation::Archive { archive_path, .. } = self.tab().location.clone() {
            let inner = entry.path.to_string_lossy().replace('\\', "/");
            if entry.is_dir {
                self.navigate_to_location(
                    TabLocation::Archive {
                        archive_path,
                        inner_dir: inner,
                    },
                    true,
                );
            } else {
                match fs_ops::extract_single_from_archive(&archive_path, &inner) {
                    Ok(extracted) => {
                        if let Err(err) = fs_ops::open_with_system(&extracted) {
                            self.set_error(err);
                        } else {
                            self.set_info(format!("Opened {}", entry.name));
                        }
                    }
                    Err(err) => self.set_error(err),
                }
            }
            return;
        }

        if entry.is_dir {
            self.navigate_to(entry.path, true);
        } else if entry.is_archive() {
            self.navigate_to_location(
                TabLocation::Archive {
                    archive_path: entry.path,
                    inner_dir: String::new(),
                },
                true,
            );
        } else if let Err(err) = fs_ops::open_with_system(&entry.path) {
            self.set_error(err);
        } else {
            self.set_info(format!("Opened {}", entry.name));
        }
    }

    fn update_preview(&mut self) {
        self.preview_text = self.selected_entry().and_then(|entry| {
            if entry.is_text_previewable() {
                fs_ops::read_text_preview(&entry.path)
            } else {
                None
            }
        });
    }

    fn set_info(&mut self, msg: impl Into<String>) {
        self.status_message = Some(StatusMessage {
            text: msg.into(),
            is_error: false,
        });
    }

    fn set_error(&mut self, msg: impl Into<String>) {
        self.status_message = Some(StatusMessage {
            text: msg.into(),
            is_error: true,
        });
    }

    fn toggle_sort(&mut self, col: SortColumn) {
        if self.sort_by == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_by = col;
            self.sort_asc = true;
        }
        self.reload_entries();
    }

    fn is_pinned(&self, path: &PathBuf) -> bool {
        self.pinned_folders.contains(path)
    }

    fn toggle_pin(&mut self, path: PathBuf) {
        if !path.is_dir() {
            return;
        }
        if let Some(pos) = self.pinned_folders.iter().position(|p| p == &path) {
            self.pinned_folders.remove(pos);
            self.set_info("Unpinned from Quick access");
        } else {
            self.pinned_folders.push(path);
            self.set_info("Pinned to Quick access");
        }
        fs_ops::save_pinned_folders(&self.pinned_folders);
    }

    fn start_input(
        &mut self,
        mode: InputMode,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.input_mode = mode;
        self.input_buffer = initial;
        self.focus_handle.focus(window, cx);
    }

    fn cancel_input(&mut self) {
        if self.input_mode == InputMode::Filter {
            self.tab_mut().filter_query.clear();
            self.reload_entries();
        }
        self.input_mode = InputMode::None;
        self.input_buffer.clear();
    }

    fn commit_input(&mut self) {
        let value = self.input_buffer.trim().to_string();
        let mode = self.input_mode.clone();
        self.input_mode = InputMode::None;
        self.input_buffer.clear();

        let current_dir = self.tab().current_dir().cloned();

        match mode {
            InputMode::None => {}
            InputMode::Filter => {
                self.tab_mut().filter_query = value;
                self.reload_entries();
            }
            InputMode::GoToPath => {
                if value.eq_ignore_ascii_case("This PC") {
                    self.navigate_to_location(TabLocation::ThisPc, true);
                } else if !value.is_empty() {
                    let target = PathBuf::from(&value);
                    if target.is_dir() {
                        self.navigate_to(target, true);
                    } else {
                        self.set_error(format!("Windows can't find '{}'", value));
                    }
                }
            }
            InputMode::NewFolder => {
                let Some(dir) = current_dir else { return };
                match fs_ops::create_folder(&dir, &value) {
                    Ok(created) => {
                        self.set_info(format!("Created folder {}", value));
                        self.reload_entries();
                        if let Some(pos) = self.entries.iter().position(|e| e.path == created) {
                            self.tab_mut().select_single(pos);
                            self.update_preview();
                        }
                    }
                    Err(err) => self.set_error(err),
                }
            }
            InputMode::NewFile => {
                let Some(dir) = current_dir else { return };
                match fs_ops::create_file(&dir, &value) {
                    Ok(created) => {
                        self.set_info(format!("Created file {}", value));
                        self.reload_entries();
                        if let Some(pos) = self.entries.iter().position(|e| e.path == created) {
                            self.tab_mut().select_single(pos);
                            self.update_preview();
                        }
                    }
                    Err(err) => self.set_error(err),
                }
            }
            InputMode::Rename => {
                if let Some(entry) = self.selected_entry().cloned() {
                    let old_p = entry.path.clone();
                    match fs_ops::rename_item(&entry.path, &value) {
                        Ok(renamed) => {
                            self.undo_stack
                                .push(UndoAction::Rename(vec![(old_p, renamed.clone())]));
                            self.set_info(format!("Renamed {} to {}", entry.name, value));
                            self.reload_entries();
                            if let Some(pos) = self.entries.iter().position(|e| e.path == renamed) {
                                self.tab_mut().select_single(pos);
                                self.update_preview();
                            }
                        }
                        Err(err) => self.set_error(err),
                    }
                }
            }
        }
    }

    fn copy_selected(&mut self) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        let _ = clipboard_win::set_clipboard_files(&paths, false);
        self.clipboard = Some(ClipboardOp::Copy(paths));
        self.set_info(format!(
            "Copied {} {}",
            n,
            if n == 1 { "item" } else { "items" }
        ));
    }

    fn cut_selected(&mut self) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        let _ = clipboard_win::set_clipboard_files(&paths, true);
        self.clipboard = Some(ClipboardOp::Cut(paths));
        self.set_info(format!(
            "Cut {} {}",
            n,
            if n == 1 { "item" } else { "items" }
        ));
    }

    fn start_transfer(&mut self, sources: Vec<PathBuf>, dest_dir: PathBuf, is_move: bool) {
        if sources.is_empty() || !dest_dir.is_dir() {
            return;
        }
        if self.active_transfer.is_some() {
            self.set_error("Another file transfer is already in progress");
            return;
        }
        // Filter out no-op moves into the same parent directory
        let filtered: Vec<PathBuf> = if is_move {
            sources
                .into_iter()
                .filter(|s| s.parent() != Some(dest_dir.as_path()) && s != &dest_dir)
                .collect()
        } else {
            sources
        };
        if filtered.is_empty() {
            return;
        }

        let job = TransferJob::start(filtered, dest_dir, is_move);
        self.transfer_snapshot = Some(job.snapshot());
        self.active_transfer = Some(job);
    }

    fn paste_clipboard(&mut self) {
        let Some(dest_dir) = self.tab().current_dir().cloned() else {
            self.set_error("Open a folder to paste items");
            return;
        };
        // Check Windows OS clipboard (CF_HDROP) first so files copied from Explorer/Desktop paste directly!
        if let Some((os_paths, is_cut)) = clipboard_win::get_clipboard_files() {
            if is_cut {
                self.clipboard = None;
            }
            self.start_transfer(os_paths, dest_dir, is_cut);
            return;
        }
        let Some(op) = self.clipboard.clone() else {
            self.set_error("Clipboard is empty");
            return;
        };
        match op {
            ClipboardOp::Copy(paths) => self.start_transfer(paths, dest_dir, false),
            ClipboardOp::Cut(paths) => {
                self.clipboard = None;
                self.start_transfer(paths, dest_dir, true);
            }
        }
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        self.set_info(format!(
            "Moving {} {} to Recycle Bin...",
            n,
            if n == 1 { "item" } else { "items" }
        ));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fs_ops::delete_many_to_trash(&paths) })
                .await;

            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.set_info(format!(
                            "Moved {} {} to Recycle Bin",
                            n,
                            if n == 1 { "item" } else { "items" }
                        ));
                        this.reload_entries();
                    }
                    Err(err) => this.set_error(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn drag_payload_for(&self, idx: usize) -> DraggedFiles {
        let paths = if self.tab().selected_indices.contains(&idx) {
            self.selected_paths()
        } else if let Some(e) = self.entries.get(idx) {
            vec![e.path.clone()]
        } else {
            Vec::new()
        };
        let label = if paths.len() == 1 {
            paths[0]
                .file_name()
                .map(|n| format!("Move {}", n.to_string_lossy()))
                .unwrap_or_else(|| "Move 1 item".to_string())
        } else {
            format!("Move {} items", paths.len())
        };
        DraggedFiles { paths, label }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;

        // Handle keyboard inside custom Properties Modal
        if let Some(modal) = &mut self.properties_modal {
            match key {
                "escape" => {
                    self.close_properties_modal();
                    cx.notify();
                    return;
                }
                "enter" => {
                    self.apply_properties_modal(true);
                    cx.notify();
                    return;
                }
                "backspace" if modal.editing_name => {
                    modal.name_input.pop();
                    cx.notify();
                    return;
                }
                _ => {
                    if modal.editing_name && !mods.control && !mods.alt && !mods.platform {
                        let text_input = event
                            .keystroke
                            .key_char
                            .as_deref()
                            .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control()))
                            .or_else(|| {
                                if key == "space" {
                                    Some(" ")
                                } else if key.chars().count() == 1
                                    && !key.chars().any(|c| c.is_control())
                                {
                                    Some(key)
                                } else {
                                    None
                                }
                            });
                        if let Some(ch) = text_input {
                            modal.name_input.push_str(ch);
                            cx.notify();
                        }
                    }
                    return;
                }
            }
        }

        // Close Quick Look with Esc / Space
        if self.quick_look_open {
            if key == "escape" || key == "space" {
                self.quick_look_open = false;
                cx.notify();
            }
            return;
        }

        // Typing inside Bulk Rename Modal
        if let Some(modal) = &mut self.bulk_rename {
            match key {
                "escape" => {
                    self.bulk_rename = None;
                    cx.notify();
                    return;
                }
                "enter" => {
                    self.apply_bulk_rename();
                    cx.notify();
                    return;
                }
                "tab" => {
                    modal.active_field = match modal.active_field {
                        BulkRenameField::Replace => BulkRenameField::Find,
                        BulkRenameField::Find => BulkRenameField::Prefix,
                        BulkRenameField::Prefix => BulkRenameField::Suffix,
                        BulkRenameField::Suffix => BulkRenameField::Replace,
                    };
                    cx.notify();
                    return;
                }
                "backspace" => {
                    let field = match modal.active_field {
                        BulkRenameField::Find => &mut modal.config.find,
                        BulkRenameField::Replace => &mut modal.config.replace,
                        BulkRenameField::Prefix => &mut modal.config.prefix,
                        BulkRenameField::Suffix => &mut modal.config.suffix,
                    };
                    field.pop();
                    cx.notify();
                    return;
                }
                _ => {
                    if !mods.control && !mods.alt && !mods.platform {
                        let text_input = event
                            .keystroke
                            .key_char
                            .as_deref()
                            .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control()))
                            .or_else(|| {
                                if key == "space" {
                                    Some(" ")
                                } else if key.chars().count() == 1
                                    && !key.chars().any(|c| c.is_control())
                                {
                                    Some(key)
                                } else {
                                    None
                                }
                            });
                        if let Some(ch) = text_input {
                            let field = match modal.active_field {
                                BulkRenameField::Find => &mut modal.config.find,
                                BulkRenameField::Replace => &mut modal.config.replace,
                                BulkRenameField::Prefix => &mut modal.config.prefix,
                                BulkRenameField::Suffix => &mut modal.config.suffix,
                            };
                            field.push_str(ch);
                            cx.notify();
                        }
                    }
                    return;
                }
            }
        }

        if self.context_menu.is_some() && key == "escape" {
            self.context_menu = None;
            cx.notify();
            return;
        }

        if self.input_mode != InputMode::None {
            match key {
                "escape" => {
                    self.cancel_input();
                    cx.notify();
                    return;
                }
                "enter" => {
                    self.commit_input();
                    cx.notify();
                    return;
                }
                "backspace" => {
                    self.input_buffer.pop();
                    cx.notify();
                    return;
                }
                _ => {
                    if !mods.control && !mods.alt && !mods.platform {
                        let text_input = event
                            .keystroke
                            .key_char
                            .as_deref()
                            .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control()))
                            .or_else(|| {
                                if key == "space" {
                                    Some(" ")
                                } else if key.chars().count() == 1
                                    && !key.chars().any(|c| c.is_control())
                                {
                                    Some(key)
                                } else {
                                    None
                                }
                            });

                        if let Some(ch) = text_input {
                            self.input_buffer.push_str(ch);
                            cx.notify();
                            return;
                        }
                    }
                }
            }
            return;
        }

        if mods.alt {
            match key {
                "left" => {
                    self.go_back();
                    cx.notify();
                    return;
                }
                "right" => {
                    self.go_forward();
                    cx.notify();
                    return;
                }
                "up" => {
                    self.go_up();
                    cx.notify();
                    return;
                }
                "p" => {
                    self.show_details = !self.show_details;
                    self.persist_session();
                    cx.notify();
                    return;
                }
                "enter" => {
                    if self.tab().location == TabLocation::ThisPc {
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", "ms-settings:about"])
                            .spawn();
                    } else if let Some(entry) = self.selected_entry().cloned() {
                        if !matches!(
                            self.tab().location,
                            TabLocation::Archive { .. } | TabLocation::Portable { .. }
                        ) {
                            self.open_properties_modal(entry.path);
                            cx.notify();
                        }
                    }
                    return;
                }
                _ => {}
            }
        }

        if mods.control && mods.shift && key == "c" {
            if let Some(entry) = self.selected_entry() {
                let path_str = format!("\"{}\"", entry.path.display());
                cx.write_to_clipboard(ClipboardItem::new_string(path_str));
                self.set_info("Copied path to clipboard");
                cx.notify();
            }
            return;
        }

        if mods.control {
            match key {
                "z" => {
                    self.perform_undo();
                    cx.notify();
                    return;
                }
                "a" => {
                    self.select_all();
                    cx.notify();
                    return;
                }
                "t" => {
                    self.add_tab(None);
                    cx.notify();
                    return;
                }
                "w" => {
                    let idx = self.active_tab;
                    self.close_tab(idx);
                    cx.notify();
                    return;
                }
                "f" => {
                    let q = self.tab().filter_query.clone();
                    self.start_input(InputMode::Filter, q, window, cx);
                    cx.notify();
                    return;
                }
                "l" => {
                    let p = match &self.tab().location {
                        TabLocation::ThisPc => "This PC".to_string(),
                        TabLocation::RecycleBin => "Recycle Bin".to_string(),
                        TabLocation::TagFilter(t) => format!("Tag: {}", t.label()),
                        TabLocation::Folder(dir) => dir.display().to_string(),
                        TabLocation::Archive { archive_path, .. } => {
                            archive_path.display().to_string()
                        }
                        TabLocation::Portable {
                            device_name,
                            sub_path,
                            ..
                        } => {
                            if sub_path.is_empty() {
                                format!("This PC\\{}", device_name)
                            } else {
                                format!("This PC\\{}\\{}", device_name, sub_path.join("\\"))
                            }
                        }
                    };
                    self.start_input(InputMode::GoToPath, p, window, cx);
                    cx.notify();
                    return;
                }
                "h" => {
                    self.show_hidden = !self.show_hidden;
                    self.reload_entries();
                    cx.notify();
                    return;
                }
                "c" => {
                    self.copy_selected();
                    cx.notify();
                    return;
                }
                "x" => {
                    self.cut_selected();
                    cx.notify();
                    return;
                }
                "v" => {
                    self.paste_clipboard();
                    cx.notify();
                    return;
                }
                "n" => {
                    if self.tab().current_dir().is_some() {
                        self.start_input(InputMode::NewFolder, String::new(), window, cx);
                        cx.notify();
                    }
                    return;
                }
                _ => {}
            }
        }

        match key {
            "up" => {
                if !self.entries.is_empty() {
                    let next = match self.tab().primary_index {
                        Some(i) if i > 0 => i - 1,
                        _ => 0,
                    };
                    self.tab_mut().select_single(next);
                    self.update_preview();
                    cx.notify();
                }
            }
            "down" => {
                if !self.entries.is_empty() {
                    let next = match self.tab().primary_index {
                        Some(i) if i + 1 < self.entries.len() => i + 1,
                        Some(i) => i,
                        None => 0,
                    };
                    self.tab_mut().select_single(next);
                    self.update_preview();
                    cx.notify();
                }
            }
            "enter" => {
                self.open_selected();
                cx.notify();
            }
            "backspace" => {
                self.go_up();
                cx.notify();
            }
            "space" => {
                if self.selected_entry().is_some() {
                    self.quick_look_open = true;
                    cx.notify();
                }
            }
            "f3" => {
                self.split_view = !self.split_view;
                if self.split_view {
                    if let Some(dir) = self.tab().current_dir().cloned() {
                        self.secondary_dir = dir;
                    }
                    self.reload_secondary();
                }
                cx.notify();
            }
            "f5" => {
                self.drives_detailed = fs_ops::list_drives_detailed();
                self.reload_entries();
                if self.split_view {
                    self.reload_secondary();
                }
                self.set_info("Refreshed");
                cx.notify();
            }
            "f2" => {
                if self.tab().selected_indices.len() > 1 {
                    self.open_bulk_rename();
                    cx.notify();
                } else if let Some(entry) = self.selected_entry() {
                    let name = entry.name.clone();
                    self.start_input(InputMode::Rename, name, window, cx);
                    cx.notify();
                }
            }
            "delete" => {
                self.delete_selected(cx);
                cx.notify();
            }
            _ => {}
        }
    }

    fn icon_color_for_entry(entry: &FileEntry) -> Rgba {
        if entry.is_dir {
            if entry.is_hidden {
                Theme::folder_hidden()
            } else {
                Theme::folder()
            }
        } else if entry.is_hidden {
            Theme::icon_muted()
        } else {
            Theme::icon_default()
        }
    }

    fn thumbnail_path_for(&self, entry: &FileEntry) -> Option<PathBuf> {
        if entry.is_dir
            || matches!(
                self.tab().location,
                TabLocation::Archive { .. } | TabLocation::Portable { .. }
            )
        {
            return None;
        }
        if entry.is_image() {
            Some(entry.path.clone())
        } else {
            self.thumbnails.get_or_request(&entry.path)
        }
    }

    // 1. RFE Top Bento Dock (Brand + Pill Tabs + View Switches)
    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let in_folder = self.tab().current_dir().is_some();

        let mut tabs_cluster = div()
            .flex()
            .items_center()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(4.0))
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .pr(px(10.0))
                    .mr(px(4.0))
                    .border_r_1()
                    .border_color(Theme::border())
                    .child(
                        img(rfe_brand_logo_path())
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(5.0))
                            .object_fit(ObjectFit::Cover),
                    ),
            );

        let tab_count = self.tabs.len();
        for (i, tab) in self.tabs.iter().enumerate() {
            let is_active = i == self.active_tab;
            let title = tab.title();
            let tab_icon = match tab.location {
                TabLocation::ThisPc => Icon::Desktop.render(13.0, Theme::accent()),
                TabLocation::RecycleBin => Icon::Trash.render(13.0, Theme::icon_default()),
                TabLocation::TagFilter(t) => Icon::Pin.render(13.0, t.color()),
                TabLocation::Folder(_) => Icon::Folder.render(13.0, Theme::folder()),
                TabLocation::Archive { .. } => Icon::FileArchive.render(13.0, Theme::accent()),
                TabLocation::Portable { .. } => Icon::Smartphone.render(13.0, Theme::accent()),
            };

            let mut tab_el = div()
                .id(SharedString::from(format!("tab-{}", i)))
                .flex()
                .items_center()
                .justify_between()
                .h(px(28.0))
                .w(px(164.0))
                .px(px(9.0))
                .gap(px(6.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(if is_active {
                    Theme::border()
                } else {
                    Theme::bg_card()
                })
                .bg(if is_active {
                    Theme::bg_active_tab()
                } else {
                    Theme::bg_card()
                })
                .hover(|s| {
                    s.bg(if is_active {
                        Theme::bg_active_tab()
                    } else {
                        Theme::bg_hover_subtle()
                    })
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.switch_tab(i);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(tab_icon)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_xs()
                                .font_weight(if is_active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_active {
                                    Theme::text_primary()
                                } else {
                                    Theme::text_secondary()
                                })
                                .child(title),
                        ),
                );

            if tab_count > 1 {
                tab_el = tab_el.child(
                    div()
                        .id(SharedString::from(format!("tab-close-{}", i)))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(Theme::bg_hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_tab(i);
                            cx.notify();
                        }))
                        .child(Icon::Close.render(10.0, Theme::text_muted())),
                );
            }

            tabs_cluster = tabs_cluster.child(tab_el);
        }

        tabs_cluster = tabs_cluster.child(
            div()
                .id("new-tab-btn")
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(7.0))
                .hover(|s| s.bg(Theme::bg_hover()))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.add_tab(None);
                    cx.notify();
                }))
                .child(Icon::Plus.render(13.0, Theme::text_secondary())),
        );

        let view_toggles = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(self.cmd_text_btn(
                "cmd-split",
                Icon::Columns,
                "Split",
                true,
                self.split_view,
                cx.listener(|this, _, _, cx| {
                    this.split_view = !this.split_view;
                    if this.split_view {
                        if let Some(dir) = this.tab().current_dir().cloned() {
                            this.secondary_dir = dir;
                        }
                        this.reload_secondary();
                    }
                    cx.notify();
                }),
            ))
            .child(self.cmd_text_btn(
                "cmd-sizes",
                Icon::BarChart,
                "Sizes",
                in_folder,
                self.show_folder_sizes,
                cx.listener(|this, _, _, cx| {
                    this.show_folder_sizes = !this.show_folder_sizes;
                    this.start_folder_size_scan();
                    cx.notify();
                }),
            ))
            .child(self.cmd_text_btn(
                "cmd-hidden",
                if self.show_hidden { Icon::Eye } else { Icon::EyeOff },
                "Hidden",
                true,
                self.show_hidden,
                cx.listener(|this, _, _, cx| {
                    this.show_hidden = !this.show_hidden;
                    this.reload_entries();
                    cx.notify();
                }),
            ))
            .child(self.cmd_text_btn(
                "cmd-details",
                Icon::PanelRight,
                "Inspector",
                true,
                self.show_details,
                cx.listener(|this, _, _, cx| {
                    this.show_details = !this.show_details;
                    this.persist_session();
                    cx.notify();
                }),
            ));

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(42.0))
            .w_full()
            .px(px(10.0))
            .gap(px(10.0))
            .rounded(px(12.0))
            .bg(Theme::bg_card())
            .border_1()
            .border_color(Theme::border())
            .child(tabs_cluster)
            .child(view_toggles)
    }

    // 2. Windows 11 Navigation + Address Bar + Search Box
    fn render_nav_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let can_back = !self.tab().history_back.is_empty();
        let can_fwd = !self.tab().history_forward.is_empty();
        let can_up = matches!(
            self.tab().location,
            TabLocation::Folder(_) | TabLocation::Archive { .. } | TabLocation::Portable { .. }
        );

        let address_bar: AnyElement = if self.input_mode == InputMode::GoToPath {
            div()
                .flex()
                .items_center()
                .flex_1()
                .h_full()
                .px(px(12.0))
                .gap(px(8.0))
                .rounded(px(11.0))
                .bg(Theme::bg_input())
                .border_1()
                .border_color(Theme::accent())
                .child(Icon::Folder.render(14.0, Theme::folder()))
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(Theme::text_primary())
                        .overflow_hidden()
                        .child(format!("{}|", self.input_buffer)),
                )
                .child(
                    div()
                        .id("addr-go")
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(Theme::accent())
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::text_on_accent())
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.commit_input();
                            cx.notify();
                        }))
                        .child("Go"),
                )
                .into_any_element()
        } else {
            let mut trail = div()
                .flex()
                .items_center()
                .flex_1()
                .gap(px(1.0))
                .overflow_hidden();

            match &self.tab().location {
                TabLocation::RecycleBin => {
                    trail = trail.child(
                        div()
                            .px(px(6.0))
                            .py(px(3.0))
                            .text_xs()
                            .text_color(Theme::text_primary())
                            .child("Recycle Bin"),
                    );
                }
                TabLocation::TagFilter(t) => {
                    trail = trail.child(
                        div()
                            .px(px(6.0))
                            .py(px(3.0))
                            .text_xs()
                            .text_color(t.color())
                            .child(format!("Tag: {}", t.label())),
                    );
                }
                TabLocation::ThisPc => {
                    trail = trail.child(
                        div()
                            .px(px(6.0))
                            .py(px(3.0))
                            .text_xs()
                            .text_color(Theme::text_primary())
                            .child("This PC"),
                    );
                }
                TabLocation::Folder(dir) => {
                    let crumbs = fs_ops::path_breadcrumbs(dir);
                    for (i, (label, path)) in crumbs.into_iter().enumerate() {
                        if i > 0 {
                            trail = trail.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .px(px(2.0))
                                    .child(Icon::ChevronRight.render(12.0, Theme::text_muted())),
                            );
                        }
                        let nav_path = path.clone();
                        let drop_path = path.clone();
                        trail = trail.child(
                            div()
                                .id(SharedString::from(format!("crumb-{}", i)))
                                .px(px(6.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(Theme::bg_address())
                                .text_xs()
                                .text_color(Theme::text_primary())
                                .hover(|s| s.bg(Theme::bg_hover()))
                                .drag_over::<DraggedFiles>(|s, _, _, _| {
                                    s.bg(Theme::bg_selected()).border_color(Theme::accent())
                                })
                                .on_drop(cx.listener(move |this, drag: &DraggedFiles, _, cx| {
                                    this.start_transfer(drag.paths.clone(), drop_path.clone(), true);
                                    cx.notify();
                                }))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.navigate_to(nav_path.clone(), true);
                                    cx.notify();
                                }))
                                .child(label),
                        );
                    }
                }
                TabLocation::Archive {
                    archive_path,
                    inner_dir,
                } => {
                    let crumbs = fs_ops::path_breadcrumbs(archive_path);
                    let mut idx_counter = 0usize;
                    for (label, path) in crumbs {
                        if idx_counter > 0 {
                            trail = trail.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .px(px(2.0))
                                    .child(Icon::ChevronRight.render(12.0, Theme::text_muted())),
                            );
                        }
                        let is_archive_root = &path == archive_path;
                        let nav_loc = if is_archive_root {
                            TabLocation::Archive {
                                archive_path: archive_path.clone(),
                                inner_dir: String::new(),
                            }
                        } else {
                            TabLocation::Folder(path)
                        };
                        trail = trail.child(
                            div()
                                .id(SharedString::from(format!("acrumb-{}", idx_counter)))
                                .px(px(6.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .text_xs()
                                .text_color(if is_archive_root {
                                    Theme::accent()
                                } else {
                                    Theme::text_primary()
                                })
                                .hover(|s| s.bg(Theme::bg_hover()))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.navigate_to_location(nav_loc.clone(), true);
                                    cx.notify();
                                }))
                                .child(label),
                        );
                        idx_counter += 1;
                    }
                    if !inner_dir.is_empty() {
                        let mut acc = String::new();
                        for seg in inner_dir.split('/').filter(|s| !s.is_empty()) {
                            if !acc.is_empty() {
                                acc.push('/');
                            }
                            acc.push_str(seg);
                            let target_inner = acc.clone();
                            let ap = archive_path.clone();
                            trail = trail
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .px(px(2.0))
                                        .child(Icon::ChevronRight.render(12.0, Theme::text_muted())),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("acrumb-{}", idx_counter)))
                                        .px(px(6.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .text_xs()
                                        .text_color(Theme::text_primary())
                                        .hover(|s| s.bg(Theme::bg_hover()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.navigate_to_location(
                                                TabLocation::Archive {
                                                    archive_path: ap.clone(),
                                                    inner_dir: target_inner.clone(),
                                                },
                                                true,
                                            );
                                            cx.notify();
                                        }))
                                        .child(seg.to_string()),
                                );
                            idx_counter += 1;
                        }
                    }
                }
                TabLocation::Portable {
                    device_name,
                    parse_path,
                    sub_path,
                } => {
                    trail = trail.child(
                        div()
                            .id("crumb-mtp-pc")
                            .px(px(6.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.navigate_to_location(TabLocation::ThisPc, true);
                                cx.notify();
                            }))
                            .child("This PC"),
                    );
                    trail = trail.child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(2.0))
                            .child(Icon::ChevronRight.render(12.0, Theme::text_muted())),
                    );
                    let dn_root = device_name.clone();
                    let pp_root = parse_path.clone();
                    trail = trail.child(
                        div()
                            .id("crumb-mtp-root")
                            .px(px(6.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .text_xs()
                            .text_color(Theme::text_primary())
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate_to_location(
                                    TabLocation::Portable {
                                        device_name: dn_root.clone(),
                                        parse_path: pp_root.clone(),
                                        sub_path: Vec::new(),
                                    },
                                    true,
                                );
                                cx.notify();
                            }))
                            .child(device_name.clone()),
                    );
                    for (idx, seg) in sub_path.iter().enumerate() {
                        trail = trail.child(
                            div()
                                .flex()
                                .items_center()
                                .px(px(2.0))
                                .child(Icon::ChevronRight.render(12.0, Theme::text_muted())),
                        );
                        let dn = device_name.clone();
                        let pp = parse_path.clone();
                        let target_sub: Vec<String> = sub_path[..=idx].to_vec();
                        trail = trail.child(
                            div()
                                .id(SharedString::from(format!("crumb-mtp-{}", idx)))
                                .px(px(6.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .text_xs()
                                .text_color(Theme::text_primary())
                                .hover(|s| s.bg(Theme::bg_hover()))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.navigate_to_location(
                                        TabLocation::Portable {
                                            device_name: dn.clone(),
                                            parse_path: pp.clone(),
                                            sub_path: target_sub.clone(),
                                        },
                                        true,
                                    );
                                    cx.notify();
                                }))
                                .child(seg.clone()),
                        );
                    }
                }
            }

            let leading = match self.tab().location {
                TabLocation::ThisPc => Icon::Desktop.render(14.0, Theme::accent()),
                TabLocation::RecycleBin => Icon::Trash.render(14.0, Theme::icon_default()),
                TabLocation::TagFilter(t) => Icon::Pin.render(14.0, t.color()),
                TabLocation::Folder(_) => Icon::Folder.render(14.0, Theme::folder()),
                TabLocation::Archive { .. } => Icon::FileArchive.render(14.0, Theme::accent()),
                TabLocation::Portable { .. } => Icon::Smartphone.render(14.0, Theme::accent()),
            };

            div()
                .id("address-bar-click")
                .flex()
                .items_center()
                .flex_1()
                .h_full()
                .px(px(12.0))
                .gap(px(8.0))
                .rounded(px(11.0))
                .bg(Theme::bg_card())
                .border_1()
                .border_color(Theme::border())
                .child(leading)
                .child(trail)
                .child(
                    div()
                        .id("edit-path-btn")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(Theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            let p = match &this.tab().location {
                                TabLocation::ThisPc => "This PC".to_string(),
                                TabLocation::RecycleBin => "Recycle Bin".to_string(),
                                TabLocation::TagFilter(t) => format!("Tag: {}", t.label()),
                                TabLocation::Folder(d) => d.display().to_string(),
                                TabLocation::Archive { archive_path, .. } => {
                                    archive_path.display().to_string()
                                }
                                TabLocation::Portable {
                                    device_name,
                                    sub_path,
                                    ..
                                } => {
                                    if sub_path.is_empty() {
                                        format!("This PC\\{}", device_name)
                                    } else {
                                        format!("This PC\\{}\\{}", device_name, sub_path.join("\\"))
                                    }
                                }
                            };
                            this.start_input(InputMode::GoToPath, p, window, cx);
                            cx.notify();
                        }))
                        .child(Icon::Pencil.render(12.0, Theme::text_muted())),
                )
                .into_any_element()
        };

        let search_active = self.input_mode == InputMode::Filter;
        let has_query = !self.tab().filter_query.is_empty();
        let search_text = if search_active {
            format!("{}|", self.input_buffer)
        } else if has_query {
            self.tab().filter_query.clone()
        } else {
            format!("Search {}", self.tab().title())
        };

        let mut search_box = div()
            .id("win-search-box")
            .flex()
            .items_center()
            .w(px(230.0))
            .h_full()
            .px(px(12.0))
            .gap(px(6.0))
            .rounded(px(11.0))
            .bg(if search_active {
                Theme::bg_input()
            } else {
                Theme::bg_card()
            })
            .border_1()
            .border_color(if search_active {
                Theme::accent()
            } else {
                Theme::border()
            })
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                if this.input_mode != InputMode::Filter {
                    let q = this.tab().filter_query.clone();
                    this.start_input(InputMode::Filter, q, window, cx);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .overflow_hidden()
                    .text_color(if search_active || has_query {
                        Theme::text_primary()
                    } else {
                        Theme::text_muted()
                    })
                    .child(search_text),
            );

        if search_active || has_query {
            search_box = search_box.child(
                div()
                    .id("win-search-clear")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(Theme::bg_hover()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.input_mode = InputMode::None;
                        this.input_buffer.clear();
                        this.tab_mut().filter_query.clear();
                        this.reload_entries();
                        cx.notify();
                    }))
                    .child(Icon::Close.render(11.0, Theme::text_muted())),
            );
        }

        let search_box = search_box.child(
            div()
                .id("win-search-submit")
                .flex()
                .items_center()
                .justify_center()
                .w(px(20.0))
                .h(px(20.0))
                .rounded(px(4.0))
                .hover(|s| s.bg(Theme::bg_hover()))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    if this.input_mode == InputMode::Filter {
                        this.commit_input();
                    } else {
                        let q = this.tab().filter_query.clone();
                        this.start_input(InputMode::Filter, q, window, cx);
                    }
                    cx.notify();
                }))
                .child(Icon::Search.render(
                    13.0,
                    if search_active {
                        Theme::accent()
                    } else {
                        Theme::text_muted()
                    },
                )),
        );

        let in_folder = self.tab().current_dir().is_some();
        let has_sel = !self.tab().selected_indices.is_empty();
        let single_sel = self.tab().selected_indices.len() == 1;
        let has_clip = self.clipboard.is_some() || clipboard_win::get_clipboard_files().is_some();

        let nav_pill = div()
            .flex()
            .items_center()
            .h_full()
            .px(px(6.0))
            .gap(px(2.0))
            .rounded(px(11.0))
            .bg(Theme::bg_card())
            .border_1()
            .border_color(Theme::border())
            .child(self.nav_icon_btn("nav-back", Icon::ArrowLeft, can_back, cx.listener(|this, _, _, cx| {
                this.go_back();
                cx.notify();
            })))
            .child(self.nav_icon_btn("nav-fwd", Icon::ArrowRight, can_fwd, cx.listener(|this, _, _, cx| {
                this.go_forward();
                cx.notify();
            })))
            .child(self.nav_icon_btn("nav-up", Icon::ArrowUp, can_up, cx.listener(|this, _, _, cx| {
                this.go_up();
                cx.notify();
            })))
            .child(self.nav_icon_btn("nav-refresh", Icon::Refresh, true, cx.listener(|this, _, _, cx| {
                this.drives_detailed = fs_ops::list_drives_detailed();
                this.reload_entries();
                this.set_info("Refreshed");
                cx.notify();
            })));

        let action_pill = div()
            .flex()
            .items_center()
            .h_full()
            .px(px(6.0))
            .gap(px(2.0))
            .rounded(px(11.0))
            .bg(Theme::bg_card())
            .border_1()
            .border_color(Theme::border())
            .child(self.nav_icon_btn("cmd-new-folder", Icon::FolderPlus, in_folder, cx.listener(|this, _, window, cx| {
                this.start_input(InputMode::NewFolder, String::new(), window, cx);
                cx.notify();
            })))
            .child(self.nav_icon_btn("cmd-new-file", Icon::FilePlus, in_folder, cx.listener(|this, _, window, cx| {
                this.start_input(InputMode::NewFile, String::new(), window, cx);
                cx.notify();
            })))
            .child(self.cmd_divider())
            .child(self.nav_icon_btn("cmd-cut", Icon::Scissors, has_sel, cx.listener(|this, _, _, cx| {
                this.cut_selected();
                cx.notify();
            })))
            .child(self.nav_icon_btn("cmd-copy", Icon::Copy, has_sel, cx.listener(|this, _, _, cx| {
                this.copy_selected();
                cx.notify();
            })))
            .child(self.nav_icon_btn("cmd-paste", Icon::Clipboard, in_folder && has_clip, cx.listener(|this, _, _, cx| {
                this.paste_clipboard();
                cx.notify();
            })))
            .child(self.nav_icon_btn("cmd-rename", Icon::Pencil, single_sel || self.tab().selected_indices.len() > 1, cx.listener(|this, _, window, cx| {
                if this.tab().selected_indices.len() > 1 {
                    this.open_bulk_rename();
                } else if let Some(entry) = this.selected_entry() {
                    let name = entry.name.clone();
                    this.start_input(InputMode::Rename, name, window, cx);
                }
                cx.notify();
            })))
            .child(self.nav_icon_btn("cmd-delete", Icon::Trash, has_sel, cx.listener(|this, _, _, cx| {
                this.delete_selected(cx);
                cx.notify();
            })))
            .child(self.cmd_divider())
            .child(self.nav_icon_btn("cmd-term", Icon::Terminal, in_folder, cx.listener(|this, _, _, cx| {
                if let Some(dir) = this.tab().current_dir().cloned() {
                    if let Err(err) = fs_ops::open_in_terminal(&dir) {
                        this.set_error(err);
                    } else {
                        this.set_info("Opened PowerShell");
                    }
                    cx.notify();
                }
            })));

        div()
            .flex()
            .items_center()
            .h(px(40.0))
            .w_full()
            .gap(px(8.0))
            .child(nav_pill)
            .child(address_bar)
            .child(action_pill)
            .child(search_box)
    }

    fn cmd_text_btn(
        &self,
        id: &'static str,
        icon: Icon,
        label: &'static str,
        enabled: bool,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let fg = if !enabled {
            Theme::text_disabled()
        } else if active {
            Theme::accent()
        } else {
            Theme::text_primary()
        };

        let base = div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(30.0))
            .px(px(9.0))
            .rounded(px(5.0))
            .bg(if active {
                Theme::bg_selected()
            } else {
                Theme::bg_commandbar()
            });

        if enabled {
            base.hover(|s| s.bg(Theme::bg_hover()))
                .cursor_pointer()
                .on_click(on_click)
                .child(icon.render(14.0, fg))
                .child(div().text_xs().text_color(fg).child(label))
        } else {
            base.child(icon.render(14.0, fg))
                .child(div().text_xs().text_color(fg).child(label))
        }
    }

    fn nav_icon_btn(
        &self,
        id: &'static str,
        icon: Icon,
        enabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let base = div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .w(px(30.0))
            .h(px(30.0))
            .rounded(px(5.0));

        if enabled {
            base.hover(|s| s.bg(Theme::bg_hover()))
                .cursor_pointer()
                .on_click(on_click)
                .child(icon.render(14.0, Theme::icon_default()))
        } else {
            base.child(icon.render(14.0, Theme::text_disabled()))
        }
    }

    fn cmd_divider(&self) -> impl IntoElement {
        div()
            .w(px(1.0))
            .h(px(18.0))
            .mx(px(4.0))
            .bg(Theme::border())
    }

    fn render_action_input_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let prompt = match self.input_mode {
            InputMode::NewFolder => "New folder name:",
            InputMode::NewFile => "New file name:",
            InputMode::Rename => "Rename to:",
            _ => return div().into_any_element(),
        };

        div()
            .flex()
            .items_center()
            .h(px(38.0))
            .px(px(14.0))
            .gap(px(10.0))
            .bg(Theme::bg_toolbar())
            .border_b_1()
            .border_color(Theme::accent())
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(Theme::accent())
                    .child(prompt),
            )
            .child(
                div()
                    .flex_1()
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(Theme::bg_input())
                    .border_1()
                    .border_color(Theme::accent())
                    .text_xs()
                    .text_color(Theme::text_primary())
                    .child(format!("{}|", self.input_buffer)),
            )
            .child(
                div()
                    .id("inline-ok")
                    .px(px(12.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(Theme::accent())
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(Theme::text_on_accent())
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.commit_input();
                        cx.notify();
                    }))
                    .child("OK"),
            )
            .child(
                div()
                    .id("inline-cancel")
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(Theme::bg_hover())
                    .text_xs()
                    .text_color(Theme::text_secondary())
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_input();
                        cx.notify();
                    }))
                    .child("Cancel"),
            )
            .into_any_element()
    }

    // 4. Windows 11 Left Navigation Pane (Quick Access + Pinned + This PC + Drives, all Drop targets!)
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current_loc = &self.tab().location;

        let mut quick_list = div().flex().flex_col().gap(px(2.0));
        for (i, item) in self.quick_access.iter().enumerate() {
            let active = current_loc == &TabLocation::Folder(item.path.clone());
            let target = item.path.clone();
            quick_list = quick_list.child(self.sidebar_folder_row(
                SharedString::from(format!("qa-{}", i)),
                item.icon,
                item.label.clone(),
                target,
                active,
                false,
                cx,
            ));
        }

        // User-pinned folders
        for (i, pin_path) in self.pinned_folders.iter().enumerate() {
            let active = current_loc == &TabLocation::Folder(pin_path.clone());
            let label = pin_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| pin_path.display().to_string());
            quick_list = quick_list.child(self.sidebar_folder_row(
                SharedString::from(format!("pin-{}", i)),
                Icon::Pin,
                label,
                pin_path.clone(),
                active,
                true,
                cx,
            ));
        }

        let this_pc_active = current_loc == &TabLocation::ThisPc;
        let this_pc_row = div()
            .id("nav-this-pc")
            .flex()
            .items_center()
            .h(px(32.0))
            .pr(px(10.0))
            .rounded(px(5.0))
            .bg(if this_pc_active {
                Theme::bg_selected()
            } else {
                Theme::bg_sidebar()
            })
            .hover(|s| {
                s.bg(if this_pc_active {
                    Theme::bg_selected()
                } else {
                    Theme::bg_hover()
                })
            })
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.navigate_to_location(TabLocation::ThisPc, true);
                cx.notify();
            }))
            .child(
                div()
                    .w(px(3.0))
                    .h(px(16.0))
                    .mr(px(9.0))
                    .rounded(px(99.0))
                    .bg(if this_pc_active {
                        Theme::accent()
                    } else {
                        Theme::bg_sidebar()
                    }),
            )
            .child(Icon::Desktop.render(
                15.0,
                if this_pc_active {
                    Theme::accent()
                } else {
                    Theme::icon_default()
                },
            ))
            .child(
                div()
                    .ml(px(10.0))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if this_pc_active {
                        Theme::text_primary()
                    } else {
                        Theme::text_secondary()
                    })
                    .child("This PC"),
            );

        let mut drive_list = div().flex().flex_col().gap(px(2.0));
        for (i, drv) in self.drives_detailed.iter().enumerate() {
            let active = current_loc == &TabLocation::Folder(drv.path.clone());
            drive_list = drive_list.child(self.sidebar_folder_row(
                SharedString::from(format!("drv-{}", i)),
                drv.icon(),
                drv.display_name(),
                drv.path.clone(),
                active,
                false,
                cx,
            ));
        }
        for (i, dev) in self.portable_devices.iter().enumerate() {
            let parse_path = dev.parse_path.clone();
            let dev_name = dev.name.clone();
            let nav_name = dev.name.clone();
            let is_active = matches!(
                current_loc,
                TabLocation::Portable { parse_path: p, .. } if p == &dev.parse_path
            );
            drive_list = drive_list.child(
                div()
                    .id(SharedString::from(format!("mtp-side-{}", i)))
                    .flex()
                    .items_center()
                    .h(px(30.0))
                    .px(px(10.0))
                    .gap(px(9.0))
                    .rounded(px(6.0))
                    .bg(if is_active {
                        Theme::bg_selected()
                    } else {
                        Theme::bg_sidebar()
                    })
                    .hover(|s| s.bg(Theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate_to_location(
                            TabLocation::Portable {
                                device_name: nav_name.clone(),
                                parse_path: parse_path.clone(),
                                sub_path: Vec::new(),
                            },
                            true,
                        );
                        cx.notify();
                    }))
                    .child(Icon::Smartphone.render(14.0, Theme::accent()))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(if is_active {
                                Theme::text_primary()
                            } else {
                                Theme::text_secondary()
                            })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(dev_name),
                    ),
            );
        }

        let recycle_active = current_loc == &TabLocation::RecycleBin;
        let recycle_row = div()
            .id("nav-recycle-bin")
            .flex()
            .items_center()
            .h(px(32.0))
            .pr(px(10.0))
            .rounded(px(5.0))
            .bg(if recycle_active {
                Theme::bg_selected()
            } else {
                Theme::bg_sidebar()
            })
            .hover(|s| {
                s.bg(if recycle_active {
                    Theme::bg_selected()
                } else {
                    Theme::bg_hover()
                })
            })
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.navigate_to_location(TabLocation::RecycleBin, true);
                cx.notify();
            }))
            .child(
                div()
                    .w(px(3.0))
                    .h(px(16.0))
                    .mr(px(9.0))
                    .rounded(px(99.0))
                    .bg(if recycle_active {
                        Theme::accent()
                    } else {
                        Theme::bg_sidebar()
                    }),
            )
            .child(Icon::Trash.render(
                15.0,
                if recycle_active {
                    Theme::accent()
                } else {
                    Theme::icon_default()
                },
            ))
            .child(
                div()
                    .ml(px(10.0))
                    .text_xs()
                    .font_weight(if recycle_active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if recycle_active {
                        Theme::text_primary()
                    } else {
                        Theme::text_secondary()
                    })
                    .child("Recycle Bin"),
            );

        let mut tags_row = div().flex().items_center().gap(px(6.0)).px(px(10.0)).py(px(4.0));
        for (i, tag) in ColorTag::ALL.into_iter().enumerate() {
            let active = current_loc == &TabLocation::TagFilter(tag);
            tags_row = tags_row.child(
                div()
                    .id(SharedString::from(format!("side-tag-{}", i)))
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(99.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(if active {
                        Theme::bg_selected()
                    } else {
                        Theme::bg_sidebar()
                    })
                    .border_1()
                    .border_color(if active {
                        Theme::accent()
                    } else {
                        Theme::bg_sidebar()
                    })
                    .hover(|s| s.bg(Theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate_to_location(TabLocation::TagFilter(tag), true);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(10.0))
                            .h(px(10.0))
                            .rounded(px(99.0))
                            .bg(tag.color()),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .w(px(218.0))
            .h_full()
            .gap(px(8.0))
            .child(
                // Bento Card 1: Places
                div()
                    .id("bento-places-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .p(px(10.0))
                    .gap(px(6.0))
                    .rounded(px(14.0))
                    .bg(Theme::bg_card())
                    .border_1()
                    .border_color(Theme::border())
                    .overflow_y_scroll()
                    .child(
                        div()
                            .px(px(8.0))
                            .pt(px(2.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Theme::text_muted())
                            .child("PLACES"),
                    )
                    .child(quick_list),
            )
            .child(
                // Bento Card 2: Storage (This PC + Drives)
                div()
                    .flex()
                    .flex_col()
                    .p(px(10.0))
                    .gap(px(5.0))
                    .rounded(px(14.0))
                    .bg(Theme::bg_card())
                    .border_1()
                    .border_color(Theme::border())
                    .child(
                        div()
                            .px(px(8.0))
                            .pt(px(2.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Theme::text_muted())
                            .child("STORAGE"),
                    )
                    .child(this_pc_row)
                    .child(drive_list),
            )
            .child(
                // Bento Card 3: Tags & Recycle Bin
                div()
                    .flex()
                    .flex_col()
                    .p(px(10.0))
                    .gap(px(6.0))
                    .rounded(px(14.0))
                    .bg(Theme::bg_card())
                    .border_1()
                    .border_color(Theme::border())
                    .child(
                        div()
                            .px(px(8.0))
                            .pt(px(2.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Theme::text_muted())
                            .child("TAGS"),
                    )
                    .child(tags_row)
                    .child(div().h(px(1.0)).w_full().bg(Theme::border_subtle()))
                    .child(recycle_row),
            )
    }

    fn sidebar_folder_row(
        &self,
        id: SharedString,
        icon: Icon,
        label: String,
        target: PathBuf,
        active: bool,
        show_unpin: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let nav_target = target.clone();
        let drop_target = target.clone();
        let unpin_target = target.clone();

        let mut row = div()
            .id(id.clone())
            .flex()
            .items_center()
            .justify_between()
            .h(px(32.0))
            .pr(px(8.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(Theme::bg_sidebar())
            .bg(if active {
                Theme::bg_selected()
            } else {
                Theme::bg_sidebar()
            })
            .hover(|s| {
                s.bg(if active {
                    Theme::bg_selected()
                } else {
                    Theme::bg_hover()
                })
            })
            .drag_over::<DraggedFiles>(|s, _, _, _| {
                s.bg(Theme::bg_selected()).border_color(Theme::accent())
            })
            .on_drop(cx.listener(move |this, drag: &DraggedFiles, _, cx| {
                this.start_transfer(drag.paths.clone(), drop_target.clone(), true);
                cx.notify();
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.navigate_to(nav_target.clone(), true);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(3.0))
                            .h(px(16.0))
                            .mr(px(9.0))
                            .rounded(px(99.0))
                            .bg(if active {
                                Theme::accent()
                            } else {
                                Theme::bg_sidebar()
                            }),
                    )
                    .child(icon.render(
                        15.0,
                        if active {
                            Theme::accent()
                        } else {
                            Theme::icon_default()
                        },
                    ))
                    .child(
                        div()
                            .ml(px(10.0))
                            .text_xs()
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active {
                                Theme::text_primary()
                            } else {
                                Theme::text_secondary()
                            })
                            .overflow_hidden()
                            .child(label),
                    ),
            );

        if show_unpin {
            row = row.child(
                div()
                    .id(SharedString::from(format!("unpin-{}", id)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(Theme::bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_pin(unpin_target.clone());
                        cx.notify();
                    }))
                    .child(Icon::Close.render(10.0, Theme::text_muted())),
            );
        }

        row
    }

    fn sort_arrow(&self, col: &SortColumn) -> &'static str {
        if &self.sort_by == col {
            if self.sort_asc { "  ↑" } else { "  ↓" }
        } else {
            ""
        }
    }

    fn render_archive_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        if let TabLocation::Portable {
            device_name,
            parse_path,
            ..
        } = &self.tab().location
        {
            let name = device_name.clone();
            let loading = self.portable_list_job.is_some();
            let extracting = self.portable_extract_job.is_some();
            let status_text = if loading {
                format!("Portable device (MTP): {} - Loading...", name)
            } else if extracting {
                format!("Portable device (MTP): {} - Copying file...", name)
            } else {
                format!("Portable device (MTP): {}", name)
            };
            let pp = parse_path.clone();

            return div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(32.0))
                .px(px(14.0))
                .rounded(px(9.0))
                .bg(Theme::bg_card())
                .border_1()
                .border_color(Theme::border())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(Icon::Smartphone.render(13.0, Theme::accent()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(Theme::text_secondary())
                                .child(status_text),
                        ),
                )
                .child(
                    div()
                        .id("mtp-banner-refresh")
                        .px(px(10.0))
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .bg(Theme::bg_toolbar())
                        .border_1()
                        .border_color(Theme::border())
                        .hover(|s| s.bg(Theme::bg_hover()))
                        .text_xs()
                        .text_color(Theme::text_primary())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = &pp;
                            this.reload_entries();
                            cx.notify();
                        }))
                        .child("Refresh"),
                )
                .into_any_element();
        }

        let TabLocation::Archive { archive_path, .. } = &self.tab().location else {
            return div().into_any_element();
        };
        let name = archive_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Archive".to_string());
        let ap = archive_path.clone();

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(32.0))
            .px(px(14.0))
            .bg(Theme::bg_toolbar())
            .border_b_1()
            .border_color(Theme::border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Icon::FileArchive.render(13.0, Theme::accent()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .child(format!("Browsing archive: {} (read-only)", name)),
                    ),
            )
            .child(
                div()
                    .id("archive-banner-extract")
                    .px(px(10.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(Theme::accent())
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(Theme::text_on_accent())
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.start_extract(ap.clone());
                        cx.notify();
                    }))
                    .child("Extract All..."),
            )
            .into_any_element()
    }

    fn render_search_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.tab().filter_query.trim().to_string();
        if query.is_empty() {
            return div().into_any_element();
        }

        let status_text = if self.search_running {
            format!(
                "Searching \"{}\"  ·  {} found  ({} scanned)  -  supports *.ext, ext:pdf, kind:image/video/audio/doc/code",
                query,
                self.entries.len(),
                self.search_scanned
            )
        } else {
            format!(
                "{} results for \"{}\"  ({} scanned)",
                self.entries.len(),
                query,
                self.search_scanned
            )
        };

        let mut bar = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(30.0))
            .px(px(14.0))
            .bg(Theme::bg_toolbar())
            .border_b_1()
            .border_color(Theme::border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .overflow_hidden()
                    .child(Icon::Search.render(12.0, Theme::accent()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(status_text),
                    ),
            );

        let mut right_btns = div().flex().items_center().gap(px(6.0));
        if self.search_running {
            right_btns = right_btns.child(
                div()
                    .id("search-stop-btn")
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(Theme::bg_hover())
                    .text_xs()
                    .text_color(Theme::danger())
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_active_search();
                        cx.notify();
                    }))
                    .child("Stop"),
            );
        }
        right_btns = right_btns.child(
            div()
                .id("search-clear-strip-btn")
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(Theme::bg_hover())
                .text_xs()
                .text_color(Theme::text_secondary())
                .hover(|s| s.text_color(Theme::text_primary()))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.input_mode = InputMode::None;
                    this.input_buffer.clear();
                    this.tab_mut().filter_query.clear();
                    this.reload_entries();
                    cx.notify();
                }))
                .child("Clear"),
        );

        bar = bar.child(right_btns);
        bar.into_any_element()
    }

    // 5. Center Content Area (Recycle Bin, This PC, Details View, or Icons View)
    fn render_content_area(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_searching = !self.tab().filter_query.trim().is_empty();
        if !is_searching {
            match self.tab().location {
                TabLocation::ThisPc => return self.render_this_pc_view(cx).into_any_element(),
                TabLocation::RecycleBin => return self.render_recycle_bin_view(cx).into_any_element(),
                _ => {}
            }
        }

        if self.entries.is_empty() {
            return div()
                .id("empty-folder-area")
                .flex()
                .flex_1()
                .h_full()
                .items_center()
                .justify_center()
                .bg(Theme::bg_content())
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.context_menu = Some(ContextMenuState {
                            position: event.position,
                            target_index: None,
                            show_more: false,
                            compress_submenu: false,
                            compress_extra: false,
                            this_pc_submenu: None,
                        });
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(Theme::text_muted())
                        .child(if self.search_running {
                            "Searching..."
                        } else if is_searching {
                            "No items match your search."
                        } else {
                            "This folder is empty."
                        }),
                )
                .into_any_element();
        }

        match self.view_mode {
            ViewMode::List => self.render_details_view(cx).into_any_element(),
            ViewMode::Grid => self.render_icons_view(cx).into_any_element(),
        }
    }

    // Dedicated Windows 11 "Recycle Bin" View (Restore, Delete Permanently, Empty Recycle Bin)
    fn render_recycle_bin_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("recycle-list-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .p(px(8.0))
            .gap(px(2.0))
            .overflow_y_scroll();

        if self.recycle_items.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .pt(px(60.0))
                    .gap(px(8.0))
                    .child(Icon::Trash.render(34.0, Theme::icon_muted()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child("Recycle Bin is empty."),
                    ),
            );
        } else {
            for (i, item) in self.recycle_items.iter().enumerate() {
                let restore_id = item.id.clone();
                let purge_id = item.id.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("rec-item-{}", i)))
                        .flex()
                        .items_center()
                        .h(px(36.0))
                        .px(px(10.0))
                        .gap(px(10.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(Theme::bg_hover_subtle()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w_full()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_xs()
                                        .text_color(Theme::text_primary())
                                        .child(item.name.clone()),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_xs()
                                        .text_color(Theme::text_muted())
                                        .child(item.original_parent.display().to_string()),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(120.0))
                                .text_xs()
                                .text_color(Theme::text_muted())
                                .child(item.deleted_at.clone()),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("rec-restore-{}", i)))
                                .flex_none()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(Theme::bg_hover())
                                .text_xs()
                                .text_color(Theme::accent())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let id = restore_id.clone();
                                    this.set_info("Restoring item from Recycle Bin...");
                                    cx.notify();
                                    cx.spawn(async move |this, cx| {
                                        let result = cx
                                            .background_executor()
                                            .spawn(async move {
                                                state_store::restore_recycle_item(&id)
                                            })
                                            .await;
                                        let _ = this.update(cx, |this, cx| {
                                            match result {
                                                Ok(()) => {
                                                    this.set_info("Restored item from Recycle Bin");
                                                    this.reload_entries();
                                                }
                                                Err(e) => this.set_error(e),
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }))
                                .child("Restore"),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("rec-purge-{}", i)))
                                .flex_none()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(Theme::bg_hover())
                                .text_xs()
                                .text_color(Theme::danger())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let id = purge_id.clone();
                                    this.set_info("Permanently deleting item...");
                                    cx.notify();
                                    cx.spawn(async move |this, cx| {
                                        let result = cx
                                            .background_executor()
                                            .spawn(async move {
                                                state_store::purge_recycle_item(&id)
                                            })
                                            .await;
                                        let _ = this.update(cx, |this, cx| {
                                            match result {
                                                Ok(()) => {
                                                    this.set_info("Permanently deleted item");
                                                    this.reload_entries();
                                                }
                                                Err(e) => this.set_error(e),
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }))
                                .child("Delete"),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .bg(Theme::bg_content())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(38.0))
                    .px(px(14.0))
                    .bg(Theme::bg_toolbar())
                    .border_b_1()
                    .border_color(Theme::border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(Icon::Trash.render(14.0, Theme::icon_default()))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_primary())
                                    .child(format!("Recycle Bin ({} items)", self.recycle_items.len())),
                            ),
                    )
                    .child(
                        div()
                            .id("rec-empty-btn")
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(Theme::bg_hover())
                            .border_1()
                            .border_color(Theme::border())
                            .text_xs()
                            .text_color(if self.recycle_items.is_empty() {
                                Theme::text_disabled()
                            } else {
                                Theme::danger()
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.recycle_items.is_empty() {
                                    this.set_info("Emptying Recycle Bin...");
                                    cx.notify();
                                    cx.spawn(async move |this, cx| {
                                        let result = cx
                                            .background_executor()
                                            .spawn(async move {
                                                state_store::empty_recycle_bin()
                                            })
                                            .await;
                                        let _ = this.update(cx, |this, cx| {
                                            match result {
                                                Ok(()) => {
                                                    this.set_info("Emptied Recycle Bin");
                                                    this.reload_entries();
                                                }
                                                Err(e) => this.set_error(e),
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }
                            }))
                            .child("Empty Recycle Bin"),
                    ),
            )
            .child(list)
    }

    // Dedicated Windows 11 "This PC" View with Drive Capacity Progress Bars
    fn render_this_pc_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut drives = self.drives_detailed.clone();
        drives.sort_by(|a, b| {
            let ord = match self.this_pc_sort {
                ThisPcSort::Name => a.letter.cmp(&b.letter),
                ThisPcSort::FreeSpace => a.free_bytes.cmp(&b.free_bytes),
                ThisPcSort::TotalSize => a.total_bytes.cmp(&b.total_bytes),
            };
            if self.this_pc_sort_asc {
                ord
            } else {
                ord.reverse()
            }
        });

        let is_list = self.view_mode == ViewMode::List;
        let mut drive_grid = if is_list {
            div().flex().flex_col().gap(px(6.0))
        } else {
            div().flex().flex_wrap().gap(px(12.0))
        };

        for (i, drv) in drives.iter().enumerate() {
            let ratio = drv.used_ratio();
            let bar_width = (166.0 * ratio).max(4.0);
            let bar_color = if ratio >= 0.90 {
                Theme::danger()
            } else {
                Theme::accent()
            };
            let nav_path = drv.path.clone();
            let drop_path = drv.path.clone();

            let card = div()
                .id(SharedString::from(format!("pc-drive-{}", i)))
                .flex()
                .items_center()
                .px(px(14.0))
                .gap(px(14.0))
                .rounded(px(6.0))
                .bg(Theme::bg_details())
                .border_1()
                .border_color(Theme::border_subtle())
                .hover(|s| s.bg(Theme::bg_hover()).border_color(Theme::border()))
                .drag_over::<DraggedFiles>(|s, _, _, _| {
                    s.bg(Theme::bg_selected()).border_color(Theme::accent())
                })
                .on_drop(cx.listener(move |this, drag: &DraggedFiles, _, cx| {
                    this.start_transfer(drag.paths.clone(), drop_path.clone(), true);
                    cx.notify();
                }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.navigate_to(nav_path.clone(), true);
                    cx.notify();
                }));

            let drv_icon = drv.icon();
            let drv_icon_color = if drv.kind == DriveKind::Removable {
                Theme::accent()
            } else {
                Theme::icon_default()
            };
            let is_removable = drv.kind == DriveKind::Removable;
            let eject_letter = drv.letter.clone();

            let card = if is_list {
                let mut row = card
                    .w_full()
                    .h(px(46.0))
                    .child(drv_icon.render(22.0, drv_icon_color))
                    .child(
                        div()
                            .w(px(200.0))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Theme::text_primary())
                            .child(drv.display_name()),
                    )
                    .child(
                        div()
                            .w(px(166.0))
                            .h(px(8.0))
                            .rounded(px(3.0))
                            .bg(Theme::bg_content())
                            .border_1()
                            .border_color(Theme::border())
                            .overflow_hidden()
                            .child(div().w(px(bar_width)).h_full().bg(bar_color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child(drv.space_summary()),
                    );
                if is_removable {
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("eject-list-{}", i)))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(Theme::bg_toolbar())
                            .border_1()
                            .border_color(Theme::border())
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                match fs_ops::eject_drive(&eject_letter) {
                                    Ok(()) => this.set_info(format!("Ejecting {}...", eject_letter)),
                                    Err(err) => this.set_error(err),
                                }
                                cx.notify();
                            }))
                            .child("Eject"),
                    );
                }
                row
            } else {
                let mut title_row = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Theme::text_primary())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(drv.display_name()),
                    );
                if is_removable {
                    title_row = title_row.child(
                        div()
                            .id(SharedString::from(format!("eject-tile-{}", i)))
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(Theme::bg_toolbar())
                            .border_1()
                            .border_color(Theme::border())
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                match fs_ops::eject_drive(&eject_letter) {
                                    Ok(()) => this.set_info(format!("Ejecting {}...", eject_letter)),
                                    Err(err) => this.set_error(err),
                                }
                                cx.notify();
                            }))
                            .child("Eject"),
                    );
                }

                card.w(px(264.0))
                    .h(px(78.0))
                    .child(drv_icon.render(32.0, drv_icon_color))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(5.0))
                            .overflow_hidden()
                            .child(title_row)
                            .child(
                                // Storage progress bar
                                div()
                                    .w(px(166.0))
                                    .h(px(10.0))
                                    .rounded(px(3.0))
                                    .bg(Theme::bg_content())
                                    .border_1()
                                    .border_color(Theme::border())
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .w(px(bar_width))
                                            .h_full()
                                            .bg(bar_color),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(Theme::text_muted())
                                    .child(drv.space_summary()),
                            ),
                    )
            };

            drive_grid = drive_grid.child(card);
        }

        let mut container = div()
            .id("this-pc-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .p(px(20.0))
            .gap(px(14.0))
            .bg(Theme::bg_content())
            .overflow_y_scroll()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.context_menu = Some(ContextMenuState {
                        position: event.position,
                        target_index: None,
                        show_more: false,
                        compress_submenu: false,
                        compress_extra: false,
                        this_pc_submenu: None,
                    });
                    cx.notify();
                }),
            );

        if self.this_pc_group_by {
            container = container.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(Theme::border_subtle())
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Theme::text_secondary())
                            .child(format!(
                                "Devices and drives ({})",
                                drives.len()
                            )),
                    ),
            );
        }

        container = container.child(drive_grid);

        if !self.portable_devices.is_empty() {
            if self.this_pc_group_by {
                container = container.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .pt(px(8.0))
                        .pb(px(6.0))
                        .border_b_1()
                        .border_color(Theme::border_subtle())
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(Theme::text_secondary())
                                .child(format!(
                                    "Portable devices ({})",
                                    self.portable_devices.len()
                                )),
                        ),
                );
            }

            let mut dev_grid = div().flex().flex_wrap().gap(px(12.0));
            for (i, dev) in self.portable_devices.iter().enumerate() {
                let parse_path = dev.parse_path.clone();
                let name = dev.name.clone();
                let nav_name = dev.name.clone();
                dev_grid = dev_grid.child(
                    div()
                        .id(SharedString::from(format!("pc-mtp-{}", i)))
                        .flex()
                        .items_center()
                        .w(px(264.0))
                        .h(px(66.0))
                        .px(px(14.0))
                        .gap(px(14.0))
                        .rounded(px(6.0))
                        .bg(Theme::bg_details())
                        .border_1()
                        .border_color(Theme::border_subtle())
                        .hover(|s| s.bg(Theme::bg_hover()).border_color(Theme::border()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate_to_location(
                                TabLocation::Portable {
                                    device_name: nav_name.clone(),
                                    parse_path: parse_path.clone(),
                                    sub_path: Vec::new(),
                                },
                                true,
                            );
                            cx.notify();
                        }))
                        .child(Icon::Smartphone.render(28.0, Theme::accent()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .gap(px(3.0))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(Theme::text_primary())
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(Theme::text_muted())
                                        .child("Portable device (MTP)"),
                                ),
                        ),
                );
            }
            container = container.child(dev_grid);
        }

        container
    }

    fn render_details_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .flex()
            .items_center()
            .h(px(32.0))
            .px(px(14.0))
            .bg(Theme::bg_content())
            .border_b_1()
            .border_color(Theme::border_subtle())
            .text_xs()
            .text_color(Theme::text_muted())
            .child(
                div()
                    .id("col-name")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .pr(px(8.0))
                    .border_r_1()
                    .border_color(Theme::border_subtle())
                    .hover(|s| s.text_color(Theme::text_primary()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(SortColumn::Name);
                        cx.notify();
                    }))
                    .child(format!("Name{}", self.sort_arrow(&SortColumn::Name))),
            )
            .child(
                div()
                    .id("col-mod")
                    .w(px(150.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .px(px(10.0))
                    .border_r_1()
                    .border_color(Theme::border_subtle())
                    .hover(|s| s.text_color(Theme::text_primary()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(SortColumn::Modified);
                        cx.notify();
                    }))
                    .child(format!("Date modified{}", self.sort_arrow(&SortColumn::Modified))),
            )
            .child(
                div()
                    .id("col-kind")
                    .w(px(120.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .px(px(10.0))
                    .border_r_1()
                    .border_color(Theme::border_subtle())
                    .hover(|s| s.text_color(Theme::text_primary()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(SortColumn::Kind);
                        cx.notify();
                    }))
                    .child(format!("Type{}", self.sort_arrow(&SortColumn::Kind))),
            )
            .child(
                div()
                    .id("col-size")
                    .flex_none()
                    .w(px(100.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .pl(px(8.0))
                    .pr(px(12.0))
                    .hover(|s| s.text_color(Theme::text_primary()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_sort(SortColumn::Size);
                        cx.notify();
                    }))
                    .child(format!("Size{}", self.sort_arrow(&SortColumn::Size))),
            );

        let mut rows = div()
            .id("win-list-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .p(px(6.0))
            .gap(px(1.0))
            .overflow_y_scroll();

        for (idx, entry) in self.entries.iter().enumerate() {
            let selected = self.tab().selected_indices.contains(&idx);
            let icon = entry.icon();
            let icon_color = Self::icon_color_for_entry(entry);

            let leading_icon: AnyElement = if let Some(thumb) = self.thumbnail_path_for(entry) {
                let mut box_div = div()
                    .flex_none()
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(3.0))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center();

                if entry.is_image() || entry.is_video() {
                    box_div = box_div.bg(Theme::bg_toolbar());
                }

                box_div
                    .child(
                        img(thumb)
                            .w(px(20.0))
                            .h(px(20.0))
                            .object_fit(if entry.is_image() || entry.is_video() {
                                ObjectFit::Cover
                            } else {
                                ObjectFit::Contain
                            }),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_none()
                    .w(px(20.0))
                    .h(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon.render(16.0, icon_color))
                    .into_any_element()
            };

            let is_searching = !self.tab().filter_query.trim().is_empty();
            let row_height = if is_searching { px(42.0) } else { px(30.0) };
            let parent_subpath = if is_searching {
                entry
                    .path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };

            let drag_payload = self.drag_payload_for(idx);
            let mut row = div()
                .id(SharedString::from(format!("row-{}", idx)))
                .flex()
                .items_center()
                .h(row_height)
                .px(px(8.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(if selected {
                    Theme::border()
                } else {
                    Theme::bg_content()
                })
                .bg(if selected {
                    Theme::bg_selected()
                } else {
                    Theme::bg_content()
                })
                .hover(|s| {
                    s.bg(if selected {
                        Theme::bg_selected()
                    } else {
                        Theme::bg_hover_subtle()
                    })
                })
                .cursor_pointer()
                .on_drag(drag_payload, |drag, _, _, cx| {
                    cx.new(|_| DragBadge {
                        label: drag.label.clone(),
                    })
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        if !this.tab().selected_indices.contains(&idx) {
                            this.tab_mut().select_single(idx);
                            this.update_preview();
                        }
                        this.context_menu = Some(ContextMenuState {
                            position: event.position,
                            target_index: Some(idx),
                            show_more: false,
                            compress_submenu: false,
                            compress_extra: false,
                            this_pc_submenu: None,
                        });
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.handle_item_click(idx, event);
                    cx.notify();
                }));

            if entry.is_dir {
                let drop_dir = entry.path.clone();
                row = row
                    .drag_over::<DraggedFiles>(|s, _, _, _| {
                        s.bg(Theme::bg_selected()).border_color(Theme::accent())
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedFiles, _, cx| {
                        this.start_transfer(drag.paths.clone(), drop_dir.clone(), true);
                        cx.notify();
                    }));
            }

            let name_block: AnyElement = if is_searching {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_xs()
                            .text_color(if entry.is_hidden {
                                Theme::text_muted()
                            } else {
                                Theme::text_primary()
                            })
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child(parent_subpath),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_xs()
                    .text_color(if entry.is_hidden {
                        Theme::text_muted()
                    } else {
                        Theme::text_primary()
                    })
                    .child(entry.name.clone())
                    .into_any_element()
            };

            let git_badge_el = self
                .git_status
                .as_ref()
                .and_then(|g| g.file_badges.get(&entry.path).copied())
                .map(|b| {
                    let color = match b {
                        "U" => Theme::success(),
                        "A" => Theme::accent(),
                        "D" => Theme::danger(),
                        _ => Theme::folder(),
                    };
                    div()
                        .flex_none()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(Theme::bg_toolbar())
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(b)
                });

            let size_cell = if self.show_folder_sizes {
                let effective_size = if entry.is_dir {
                    self.folder_sizes.sizes.get(&entry.path).copied()
                } else {
                    Some(entry.size)
                };
                let label = match effective_size {
                    Some(s) => fs_ops::format_bytes(s),
                    None => "...".to_string(),
                };

                div()
                    .flex_none()
                    .w(px(100.0))
                    .pr(px(12.0))
                    .flex()
                    .justify_end()
                    .whitespace_nowrap()
                    .text_xs()
                    .text_color(if entry.is_dir {
                        Theme::text_secondary()
                    } else {
                        Theme::text_muted()
                    })
                    .child(label)
            } else {
                div()
                    .flex_none()
                    .w(px(100.0))
                    .pr(px(12.0))
                    .flex()
                    .justify_end()
                    .whitespace_nowrap()
                    .text_xs()
                    .text_color(Theme::text_muted())
                    .child(entry.formatted_size())
            };

            let color_tag_dot = self.color_tags.get(&entry.path).copied().map(|tag| {
                div()
                    .flex_none()
                    .w(px(8.0))
                    .h(px(8.0))
                    .rounded(px(99.0))
                    .bg(tag.color())
            });

            rows = rows.child(
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .pr(px(12.0))
                        .overflow_hidden()
                        .child(leading_icon)
                        .child(name_block)
                        .children(color_tag_dot)
                        .children(git_badge_el),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(150.0))
                        .px(px(10.0))
                        .whitespace_nowrap()
                        .text_xs()
                        .text_color(Theme::text_muted())
                        .child(entry.formatted_modified()),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(120.0))
                        .px(px(10.0))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_xs()
                        .text_color(Theme::text_muted())
                        .child(entry.kind_label.clone()),
                )
                .child(size_cell),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w(px(0.0))
            .bg(Theme::bg_content())
            .child(header)
            .child(rows)
    }

    fn render_icons_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut grid = div()
            .id("win-grid-scroll")
            .flex()
            .flex_wrap()
            .content_start()
            .flex_1()
            .h_full()
            .p(px(14.0))
            .gap(px(8.0))
            .bg(Theme::bg_content())
            .overflow_y_scroll();

        for (idx, entry) in self.entries.iter().enumerate() {
            let selected = self.tab().selected_indices.contains(&idx);
            let icon = entry.icon();
            let icon_color = Self::icon_color_for_entry(entry);

            let tile_visual: AnyElement = if let Some(thumb) = self.thumbnail_path_for(entry) {
                let is_media = entry.is_image() || entry.is_video();
                let mut frame = div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(94.0))
                    .h(px(62.0))
                    .rounded(px(4.0))
                    .overflow_hidden();
                if is_media {
                    frame = frame.bg(Theme::bg_input());
                }
                frame
                    .child(
                        img(thumb)
                            .w(if is_media { px(94.0) } else { px(44.0) })
                            .h(if is_media { px(62.0) } else { px(44.0) })
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element()
            } else if entry.is_video() || entry.is_audio() {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .w(px(94.0))
                    .h(px(62.0))
                    .gap(px(4.0))
                    .rounded(px(5.0))
                    .bg(Theme::bg_toolbar())
                    .border_1()
                    .border_color(Theme::border_subtle())
                    .child(icon.render(22.0, Theme::accent()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child(entry.extension.to_uppercase()),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(62.0))
                    .child(icon.render(34.0, icon_color))
                    .into_any_element()
            };

            let drag_payload = self.drag_payload_for(idx);
            let mut tile = div()
                .id(SharedString::from(format!("icon-tile-{}", idx)))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .w(px(134.0))
                .h(px(114.0))
                .p(px(10.0))
                .gap(px(7.0))
                .rounded(px(12.0))
                .bg(if selected {
                    Theme::bg_selected()
                } else {
                    Theme::bg_tile()
                })
                .border_1()
                .border_color(if selected {
                    Theme::accent()
                } else {
                    Theme::border_subtle()
                })
                .hover(|s| {
                    s.bg(if selected {
                        Theme::bg_selected()
                    } else {
                        Theme::bg_hover_subtle()
                    })
                })
                .cursor_pointer()
                .on_drag(drag_payload, |drag, _, _, cx| {
                    cx.new(|_| DragBadge {
                        label: drag.label.clone(),
                    })
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        if !this.tab().selected_indices.contains(&idx) {
                            this.tab_mut().select_single(idx);
                            this.update_preview();
                        }
                        this.context_menu = Some(ContextMenuState {
                            position: event.position,
                            target_index: Some(idx),
                            show_more: false,
                            compress_submenu: false,
                            compress_extra: false,
                            this_pc_submenu: None,
                        });
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.handle_item_click(idx, event);
                    cx.notify();
                }));

            if entry.is_dir {
                let drop_dir = entry.path.clone();
                tile = tile
                    .drag_over::<DraggedFiles>(|s, _, _, _| {
                        s.bg(Theme::bg_selected()).border_color(Theme::accent())
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedFiles, _, cx| {
                        this.start_transfer(drag.paths.clone(), drop_dir.clone(), true);
                        cx.notify();
                    }));
            }

            grid = grid.child(
                tile.child(tile_visual).child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_center()
                        .text_xs()
                        .text_color(Theme::text_primary())
                        .child(entry.name.clone()),
                ),
            );
        }

        grid
    }

    // 6. Windows 11 Right Details & Preview Pane
    fn render_details_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.show_details {
            return div().into_any_element();
        }

        let sel_count = self.tab().selected_indices.len();
        let content = if sel_count > 1 {
            let total_size: u64 = self
                .selected_entries()
                .into_iter()
                .filter(|e| !e.is_dir)
                .map(|e| e.size)
                .sum();
            div()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(36.0))
                .gap(px(10.0))
                .child(Icon::Copy.render(38.0, Theme::accent()))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::text_primary())
                        .child(format!("{} items selected", sel_count)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(Theme::text_muted())
                        .child(format!("Total size: {}", fs_ops::format_bytes(total_size))),
                )
        } else if let Some(entry) = self.selected_entry() {
            let icon = entry.icon();
            let icon_color = Self::icon_color_for_entry(entry);

            let header_visual: AnyElement = if let Some(thumb) = self.thumbnail_path_for(entry) {
                let is_media = entry.is_image() || entry.is_video();
                if is_media {
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(px(180.0))
                        .p(px(6.0))
                        .rounded(px(6.0))
                        .bg(Theme::bg_content())
                        .border_1()
                        .border_color(Theme::border_subtle())
                        .overflow_hidden()
                        .child(
                            img(thumb)
                                .w_full()
                                .h(px(168.0))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                } else {
                    div()
                        .py(px(12.0))
                        .child(
                            img(thumb)
                                .w(px(56.0))
                                .h(px(56.0))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                }
            } else if entry.is_video() || entry.is_audio() {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h(px(136.0))
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .bg(Theme::bg_content())
                    .border_1()
                    .border_color(Theme::border_subtle())
                    .child(icon.render(38.0, Theme::accent()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .child(format!(
                                "{}  ·  {}",
                                entry.extension.to_uppercase(),
                                entry.formatted_size()
                            )),
                    )
                    .into_any_element()
            } else {
                div()
                    .py(px(12.0))
                    .child(icon.render(44.0, icon_color))
                    .into_any_element()
            };

            let open_label = if entry.is_dir {
                "Open folder"
            } else if entry.is_video() || entry.is_audio() {
                "Play in default player"
            } else if entry.is_image() {
                "Open image"
            } else {
                "Open file"
            };

            let mut pane = div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pb(px(14.0))
                        .gap(px(8.0))
                        .border_b_1()
                        .border_color(Theme::border_subtle())
                        .child(header_visual)
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(Theme::text_primary())
                                .child(entry.name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(Theme::text_muted())
                                .child(entry.kind_label.clone()),
                        )
                        .child(
                            div()
                                .id("details-open-btn")
                                .mt(px(4.0))
                                .px(px(14.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .bg(Theme::bg_hover())
                                .border_1()
                                .border_color(Theme::border())
                                .text_xs()
                                .text_color(Theme::text_primary())
                                .hover(|s| s.bg(Theme::bg_selected()).border_color(Theme::accent()))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_selected();
                                    cx.notify();
                                }))
                                .child(open_label),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::text_secondary())
                        .child("Properties"),
                )
                .child(self.prop_row("Size", entry.formatted_size()))
                .child(self.prop_row("Date modified", entry.formatted_modified()))
                .child(self.prop_row(
                    "Attributes",
                    if entry.is_readonly {
                        "Read-only".to_string()
                    } else {
                        "Normal".to_string()
                    },
                ))
                .child(self.prop_row("Folder path", entry.path.display().to_string()));

            if !entry.is_dir {
                let hash_section = self.render_hash_section(&entry.path, cx);
                pane = pane
                    .child(div().h(px(1.0)).w_full().bg(Theme::border_subtle()))
                    .child(hash_section);
            }

            if let Some(preview) = &self.preview_text {
                pane = pane
                    .child(div().h(px(1.0)).w_full().bg(Theme::border_subtle()))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Theme::text_secondary())
                            .child("Preview"),
                    )
                    .child(
                        div()
                            .id("win-preview-scroll")
                            .p(px(8.0))
                            .max_h(px(240.0))
                            .rounded(px(5.0))
                            .bg(Theme::bg_content())
                            .border_1()
                            .border_color(Theme::border_subtle())
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .overflow_y_scroll()
                            .child(preview.clone()),
                    );
            }

            pane
        } else {
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .pt(px(40.0))
                .gap(px(8.0))
                .child(Icon::Desktop.render(36.0, Theme::icon_muted()))
                .child(
                    div()
                        .text_xs()
                        .text_color(Theme::text_muted())
                        .child(if self.tab().location == TabLocation::ThisPc {
                            "Select a drive to open it"
                        } else {
                            "Select a file to view details"
                        }),
                )
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb(px(6.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(Theme::text_muted())
                    .child("INSPECTOR"),
            )
            .child(
                div()
                    .id("details-close-btn")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(5.0))
                    .hover(|s| s.bg(Theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_details = false;
                        this.persist_session();
                        cx.notify();
                    }))
                    .child(Icon::Close.render(12.0, Theme::text_muted())),
            );

        div()
            .id("win-details-scroll")
            .flex()
            .flex_col()
            .w(px(284.0))
            .h_full()
            .p(px(14.0))
            .rounded(px(14.0))
            .bg(Theme::bg_card())
            .border_1()
            .border_color(Theme::border())
            .overflow_y_scroll()
            .child(header)
            .child(content)
            .into_any_element()
    }

    fn prop_row(&self, label: &'static str, value: String) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().text_xs().text_color(Theme::text_muted()).child(label))
            .child(
                div()
                    .text_xs()
                    .text_color(Theme::text_secondary())
                    .child(value),
            )
    }

    // 7. Floating Windows 11 Context Menu (Modern + "Show more options" Classic Menu)
    fn render_this_pc_context_menu(
        &self,
        mut panel: gpui::Stateful<gpui::Div>,
        menu: &ContextMenuState,
        menu_w: f32,
        pos_x: f32,
        vp_w: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open_left = pos_x + menu_w + 184.0 > vp_w;
        let flyout_w = 178.0;

        if menu.show_more {
            panel = panel
                .child(self.ctx_row(
                    "ctx-pc-refresh",
                    Some(Icon::Refresh),
                    Theme::icon_default(),
                    "Refresh",
                    Some("F5"),
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.reload_entries();
                        cx.notify();
                    }),
                ))
                .child(self.ctx_divider())
                .child(self.ctx_row(
                    "ctx-pc-add-net-more",
                    Some(Icon::Desktop),
                    Theme::accent(),
                    "Add a network location",
                    None,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        let _ = std::process::Command::new("rundll32.exe")
                            .args(["shwebsvc.dll,AddNetPlaceRunDll"])
                            .spawn();
                        cx.notify();
                    }),
                ))
                .child(self.ctx_row(
                    "ctx-pc-map-drive",
                    Some(Icon::HardDrive),
                    Theme::icon_default(),
                    "Map network drive...",
                    None,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        let _ = std::process::Command::new("rundll32.exe")
                            .args(["shell32.dll,SHHelpShortcuts_RunDLL", "Connect"])
                            .spawn();
                        cx.notify();
                    }),
                ))
                .child(self.ctx_divider())
                .child(self.ctx_row(
                    "ctx-pc-diskmgmt",
                    Some(Icon::BarChart),
                    Theme::icon_default(),
                    "Disk Management",
                    None,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", "diskmgmt.msc"])
                            .spawn();
                        cx.notify();
                    }),
                ))
                .child(self.ctx_row(
                    "ctx-pc-devmgmt",
                    Some(Icon::Wrench),
                    Theme::icon_default(),
                    "Device Manager",
                    None,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", "devmgmt.msc"])
                            .spawn();
                        cx.notify();
                    }),
                ))
                .child(self.ctx_row(
                    "ctx-pc-sysdm",
                    Some(Icon::Desktop),
                    Theme::icon_default(),
                    "System Properties",
                    None,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", "sysdm.cpl"])
                            .spawn();
                        cx.notify();
                    }),
                ))
                .child(self.ctx_divider())
                .child(self.ctx_row(
                    "ctx-pc-term",
                    Some(Icon::Terminal),
                    Theme::icon_default(),
                    "Open in Terminal",
                    None,
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("C:\\"));
                        let _ = fs_ops::open_in_terminal(&home);
                        cx.notify();
                    }),
                ));
            return panel.into_any_element();
        }

        let make_submenu_row = |id: &'static str,
                                icon: Icon,
                                icon_color: Rgba,
                                label: &'static str,
                                which: ThisPcSubmenu,
                                flyout: Option<gpui::Div>,
                                cx: &mut Context<Self>| {
            let active = menu.this_pc_submenu == Some(which);
            let mut row_wrap = div().relative().w_full().child(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(5.0))
                    .bg(if active {
                        Theme::bg_hover()
                    } else {
                        Theme::bg_toolbar()
                    })
                    .hover(|s| s.bg(Theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(m) = &mut this.context_menu {
                            m.this_pc_submenu = if m.this_pc_submenu == Some(which) {
                                None
                            } else {
                                Some(which)
                            };
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon.render(14.0, icon_color)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(Theme::text_primary())
                                    .child(label),
                            ),
                    )
                    .child(Icon::ChevronRight.render(12.0, Theme::text_muted())),
            );

            if active {
                if let Some(fly) = flyout {
                    row_wrap = row_wrap.child(fly);
                }
            }
            row_wrap
        };

        let make_flyout_shell = |open_left: bool| {
            let mut f = div()
                .absolute()
                .top(px(-4.0))
                .w(px(flyout_w))
                .p(px(6.0))
                .rounded(px(8.0))
                .bg(Theme::bg_toolbar())
                .border_1()
                .border_color(Theme::border())
                .flex()
                .flex_col()
                .gap(px(2.0));
            if open_left {
                f = f.left(px(-(flyout_w + 4.0)));
            } else {
                f = f.left(px(menu_w - 8.0));
            }
            f
        };

        // 1. View > submenu
        let view_flyout = make_flyout_shell(open_left)
            .child(self.ctx_row(
                "ctx-pc-view-tiles",
                Some(Icon::Grid),
                if self.view_mode == ViewMode::Grid {
                    Theme::accent()
                } else {
                    Theme::icon_default()
                },
                "Tiles",
                if self.view_mode == ViewMode::Grid {
                    Some("●")
                } else {
                    None
                },
                self.view_mode == ViewMode::Grid,
                cx.listener(|this, _, _, cx| {
                    this.view_mode = ViewMode::Grid;
                    this.context_menu = None;
                    this.persist_session();
                    cx.notify();
                }),
            ))
            .child(self.ctx_row(
                "ctx-pc-view-list",
                Some(Icon::List),
                if self.view_mode == ViewMode::List {
                    Theme::accent()
                } else {
                    Theme::icon_default()
                },
                "List",
                if self.view_mode == ViewMode::List {
                    Some("●")
                } else {
                    None
                },
                self.view_mode == ViewMode::List,
                cx.listener(|this, _, _, cx| {
                    this.view_mode = ViewMode::List;
                    this.context_menu = None;
                    this.persist_session();
                    cx.notify();
                }),
            ));

        // 2. Sort by > submenu
        let sort_flyout = make_flyout_shell(open_left)
            .child(self.ctx_row(
                "ctx-pc-sort-name",
                None,
                Theme::icon_default(),
                "Name",
                if self.this_pc_sort == ThisPcSort::Name {
                    Some("●")
                } else {
                    None
                },
                self.this_pc_sort == ThisPcSort::Name,
                cx.listener(|this, _, _, cx| {
                    this.this_pc_sort = ThisPcSort::Name;
                    this.context_menu = None;
                    cx.notify();
                }),
            ))
            .child(self.ctx_row(
                "ctx-pc-sort-free",
                None,
                Theme::icon_default(),
                "Free space",
                if self.this_pc_sort == ThisPcSort::FreeSpace {
                    Some("●")
                } else {
                    None
                },
                self.this_pc_sort == ThisPcSort::FreeSpace,
                cx.listener(|this, _, _, cx| {
                    this.this_pc_sort = ThisPcSort::FreeSpace;
                    this.context_menu = None;
                    cx.notify();
                }),
            ))
            .child(self.ctx_row(
                "ctx-pc-sort-total",
                None,
                Theme::icon_default(),
                "Total size",
                if self.this_pc_sort == ThisPcSort::TotalSize {
                    Some("●")
                } else {
                    None
                },
                self.this_pc_sort == ThisPcSort::TotalSize,
                cx.listener(|this, _, _, cx| {
                    this.this_pc_sort = ThisPcSort::TotalSize;
                    this.context_menu = None;
                    cx.notify();
                }),
            ))
            .child(self.ctx_divider())
            .child(self.ctx_row(
                "ctx-pc-sort-asc",
                None,
                Theme::icon_default(),
                "Ascending",
                if self.this_pc_sort_asc {
                    Some("●")
                } else {
                    None
                },
                self.this_pc_sort_asc,
                cx.listener(|this, _, _, cx| {
                    this.this_pc_sort_asc = true;
                    this.context_menu = None;
                    cx.notify();
                }),
            ))
            .child(self.ctx_row(
                "ctx-pc-sort-desc",
                None,
                Theme::icon_default(),
                "Descending",
                if !self.this_pc_sort_asc {
                    Some("●")
                } else {
                    None
                },
                !self.this_pc_sort_asc,
                cx.listener(|this, _, _, cx| {
                    this.this_pc_sort_asc = false;
                    this.context_menu = None;
                    cx.notify();
                }),
            ));

        // 3. Group by > submenu
        let group_flyout = make_flyout_shell(open_left)
            .child(self.ctx_row(
                "ctx-pc-group-type",
                None,
                Theme::icon_default(),
                "Type",
                if self.this_pc_group_by {
                    Some("●")
                } else {
                    None
                },
                self.this_pc_group_by,
                cx.listener(|this, _, _, cx| {
                    this.this_pc_group_by = true;
                    this.context_menu = None;
                    cx.notify();
                }),
            ))
            .child(self.ctx_row(
                "ctx-pc-group-none",
                None,
                Theme::icon_default(),
                "(None)",
                if !self.this_pc_group_by {
                    Some("●")
                } else {
                    None
                },
                !self.this_pc_group_by,
                cx.listener(|this, _, _, cx| {
                    this.this_pc_group_by = false;
                    this.context_menu = None;
                    cx.notify();
                }),
            ));

        let undo_label = match self.undo_stack.last() {
            Some(UndoAction::Move(_)) => "Undo Move",
            Some(UndoAction::Rename(_)) => "Undo Rename",
            None => "Undo",
        };
        let undo_color = if self.undo_stack.is_empty() {
            Theme::text_disabled()
        } else {
            Theme::accent()
        };

        panel = panel
            .child(make_submenu_row(
                "ctx-pc-view",
                Icon::Grid,
                Theme::icon_default(),
                "View",
                ThisPcSubmenu::View,
                Some(view_flyout),
                cx,
            ))
            .child(make_submenu_row(
                "ctx-pc-sort",
                Icon::ArrowUpDown,
                Theme::accent(),
                "Sort by",
                ThisPcSubmenu::SortBy,
                Some(sort_flyout),
                cx,
            ))
            .child(make_submenu_row(
                "ctx-pc-group",
                Icon::List,
                Theme::accent(),
                "Group by",
                ThisPcSubmenu::GroupBy,
                Some(group_flyout),
                cx,
            ))
            .child(self.ctx_divider())
            .child(self.ctx_row(
                "ctx-pc-add-net",
                Some(Icon::Desktop),
                Theme::accent(),
                "Add a network location",
                None,
                false,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    let _ = std::process::Command::new("rundll32.exe")
                        .args(["shwebsvc.dll,AddNetPlaceRunDll"])
                        .spawn();
                    cx.notify();
                }),
            ))
            .child(self.ctx_row(
                "ctx-pc-undo",
                Some(Icon::Undo),
                undo_color,
                undo_label,
                Some("Ctrl+Z"),
                false,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.perform_undo();
                    cx.notify();
                }),
            ))
            .child(self.ctx_row(
                "ctx-pc-props",
                Some(Icon::Wrench),
                Theme::icon_default(),
                "Properties",
                Some("Alt+Enter"),
                false,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    let _ = std::process::Command::new("cmd")
                        .args(["/C", "start", "", "ms-settings:about"])
                        .spawn();
                    cx.notify();
                }),
            ))
            .child(self.ctx_divider())
            .child(self.ctx_row(
                "ctx-pc-show-more",
                Some(Icon::ExternalLink),
                Theme::accent(),
                "Show more options",
                None,
                false,
                cx.listener(|this, _, _, cx| {
                    if let Some(m) = &mut this.context_menu {
                        m.show_more = true;
                        m.this_pc_submenu = None;
                    }
                    cx.notify();
                }),
            ));

        panel.into_any_element()
    }

    fn render_context_menu(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(menu) = &self.context_menu else {
            return div().into_any_element();
        };

        let target_entry = menu
            .target_index
            .and_then(|idx| self.entries.get(idx))
            .cloned();
        let has_sel = !self.tab().selected_indices.is_empty();
        let single_sel = self.tab().selected_indices.len() == 1;
        let has_clip = self.clipboard.is_some() || clipboard_win::get_clipboard_files().is_some();

        let vp = window.viewport_size();
        let menu_w = if menu.show_more { 268.0 } else { 276.0 };
        let approx_h = if self.tab().location == TabLocation::ThisPc && target_entry.is_none() {
            280.0
        } else if menu.show_more {
            470.0
        } else {
            420.0
        };
        let raw_x: f32 = menu.position.x.into();
        let raw_y: f32 = menu.position.y.into();
        let max_x = (f32::from(vp.width) - menu_w - 8.0).max(8.0);
        let max_y = (f32::from(vp.height) - approx_h - 8.0).max(8.0);
        let pos_x = raw_x.clamp(8.0, max_x);
        let pos_y = raw_y.clamp(8.0, max_y);
        let bar_at_bottom = raw_y > max_y;

        let mut panel = div()
            .id("win-context-menu")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .absolute()
            .left(px(pos_x))
            .top(px(pos_y))
            .w(px(menu_w))
            .p(px(6.0))
            .rounded(px(8.0))
            .bg(Theme::bg_toolbar())
            .border_1()
            .border_color(Theme::border())
            .flex()
            .flex_col()
            .gap(px(2.0));

        // Empty-area right-click menu
        let Some(entry) = target_entry else {
            if self.tab().location == TabLocation::ThisPc {
                return self.render_this_pc_context_menu(panel, menu, menu_w, pos_x, f32::from(vp.width), cx);
            }
            panel = panel
                .child(self.ctx_row("ctx-new-folder", Some(Icon::FolderPlus), Theme::folder(), "New folder", None, false, cx.listener(|this, _, window, cx| {
                    this.start_input(InputMode::NewFolder, String::new(), window, cx);
                    cx.notify();
                })))
                .child(self.ctx_row("ctx-new-file", Some(Icon::FilePlus), Theme::icon_default(), "New file", None, false, cx.listener(|this, _, window, cx| {
                    this.start_input(InputMode::NewFile, String::new(), window, cx);
                    cx.notify();
                })))
                .child(self.ctx_divider())
                .child(self.ctx_row("ctx-paste-empty", Some(Icon::Clipboard), if has_clip { Theme::accent() } else { Theme::text_disabled() }, "Paste", Some("Ctrl+V"), false, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.paste_clipboard();
                    cx.notify();
                })))
                .child(self.ctx_row("ctx-refresh", Some(Icon::Refresh), Theme::icon_default(), "Refresh", Some("F5"), false, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.reload_entries();
                    cx.notify();
                })));
            return panel.into_any_element();
        };

        // MTP Portable Device item right-click menu
        if let TabLocation::Portable {
            device_name,
            parse_path,
            sub_path,
        } = self.tab().location.clone()
        {
            let item_name = entry.name.clone();
            let pp_copy = parse_path.clone();
            let sp_copy = sub_path.clone();
            let dn_copy = device_name.clone();
            panel = panel
                .child(self.ctx_row(
                    "ctx-mtp-open",
                    Some(if entry.is_dir { Icon::Folder } else { Icon::ExternalLink }),
                    if entry.is_dir { Theme::folder() } else { Theme::accent() },
                    "Open",
                    Some("Enter"),
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.open_selected();
                        cx.notify();
                    }),
                ))
                .child(self.ctx_row(
                    "ctx-mtp-copy-dl",
                    Some(Icon::Download),
                    Theme::accent(),
                    "Copy to Downloads",
                    None,
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.context_menu = None;
                        let dl_dir = dirs::download_dir()
                            .or_else(dirs::home_dir)
                            .unwrap_or_else(|| PathBuf::from("C:\\"));
                        this.set_info(format!("Copying {} from {} to Downloads...", item_name, dn_copy));
                        this.portable_extract_job = Some(PortableExtractJob::spawn(
                            pp_copy.clone(),
                            sp_copy.clone(),
                            item_name.clone(),
                            dl_dir,
                            false,
                        ));
                        cx.notify();
                    }),
                ))
                .child(self.ctx_divider())
                .child(self.ctx_row(
                    "ctx-mtp-refresh",
                    Some(Icon::Refresh),
                    Theme::icon_default(),
                    "Refresh",
                    Some("F5"),
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.reload_entries();
                        cx.notify();
                    }),
                ));
            return panel.into_any_element();
        }

        let term_dir = if entry.is_dir {
            entry.path.clone()
        } else {
            entry
                .path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| entry.path.clone())
        };
        let compress_dir = entry
            .path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| term_dir.clone());
        let open_left = pos_x + menu_w + 170.0 > f32::from(vp.width);
        let is_archive = entry.is_archive();

        // === CLASSIC EXPANDED MENU ("Show more options" - Image 2) ===
        if menu.show_more {
            panel = panel.child(self.ctx_row(
                "ctx-c-open",
                None,
                Theme::icon_default(),
                "Open",
                None,
                true,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.open_selected();
                    cx.notify();
                }),
            ));

            if entry.is_dir {
                let p_tab = entry.path.clone();
                let p_win = entry.path.clone();
                let p_pin = entry.path.clone();
                let pin_label = if self.is_pinned(&p_pin) {
                    "Unpin from Quick access"
                } else {
                    "Pin to Quick access"
                };
                panel = panel
                    .child(self.ctx_row("ctx-c-tab", None, Theme::icon_default(), "Open in new tab", None, false, cx.listener(move |this, _, _, cx| {
                        this.context_menu = None;
                        this.add_tab(Some(TabLocation::Folder(p_tab.clone())));
                        cx.notify();
                    })))
                    .child(self.ctx_row("ctx-c-win", None, Theme::icon_default(), "Open in new window", None, false, cx.listener(move |this, _, _, cx| {
                        this.context_menu = None;
                        if let Err(err) = fs_ops::open_in_new_window(&p_win) {
                            this.set_error(err);
                        }
                        cx.notify();
                    })))
                    .child(self.ctx_row("ctx-c-pin", None, Theme::icon_default(), pin_label, None, false, cx.listener(move |this, _, _, cx| {
                        this.context_menu = None;
                        this.toggle_pin(p_pin.clone());
                        cx.notify();
                    })));
            }

            let term_c = term_dir.clone();
            let git_c = term_dir.clone();
            panel = panel
                .child(self.ctx_row("ctx-c-term", Some(Icon::Terminal), Theme::icon_default(), "Open in Terminal", None, false, cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    if let Err(err) = fs_ops::open_in_terminal(&term_c) {
                        this.set_error(err);
                    }
                    cx.notify();
                })))
                .child(self.ctx_row("ctx-c-gitbash", Some(Icon::GitBranch), Theme::folder(), "Open Git Bash here", None, false, cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    if let Err(err) = fs_ops::open_git_bash(&git_c) {
                        this.set_error(err);
                    }
                    cx.notify();
                })))
                .child(self.ctx_divider());

            if entry.is_archive() {
            let p_tab = entry.path.clone();
            panel = panel.child(self.ctx_row(
                "ctx-arch-tab",
                Some(Icon::Plus),
                Theme::accent(),
                "Open in new tab",
                None,
                false,
                cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    this.add_tab(Some(TabLocation::Archive {
                        archive_path: p_tab.clone(),
                        inner_dir: String::new(),
                    }));
                    cx.notify();
                }),
            ));
        }

        if is_archive {
                let ap = entry.path.clone();
                panel = panel.child(self.ctx_row("ctx-c-extract", Some(Icon::FileArchive), Theme::accent(), "Extract All...", None, false, cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    this.start_extract(ap.clone());
                    cx.notify();
                })));
            }
            panel = panel.child(self.render_compress_row_with_flyout(
                "ctx-c-compress",
                &compress_dir,
                menu.compress_submenu,
                menu.compress_extra,
                menu_w,
                open_left,
                cx,
            ));

            if self.tab().selected_indices.len() > 1 {
                panel = panel.child(self.ctx_row("ctx-c-bulk", Some(Icon::Pencil), Theme::icon_default(), "Bulk rename selected", None, false, cx.listener(|this, _, _, cx| {
                    this.open_bulk_rename();
                    cx.notify();
                })));
            }

            if !entry.is_dir {
                panel = panel.child(self.ctx_row("ctx-c-hash", Some(Icon::Hash), Theme::icon_default(), "Calculate SHA-256 / MD5", None, false, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.show_details = true;
                    this.start_hash_for_selected();
                    cx.notify();
                })));
            }

            let cp_path = format!("\"{}\"", entry.path.display());
            let sc_path = entry.path.clone();
            let prop_path = entry.path.clone();
            panel = panel
                .child(self.ctx_row("ctx-c-copypath", None, Theme::icon_default(), "Copy as path", None, false, cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    cx.write_to_clipboard(ClipboardItem::new_string(cp_path.clone()));
                    this.set_info("Copied path to clipboard");
                    cx.notify();
                })))
                .child(self.ctx_divider())
                .child(self.ctx_row("ctx-c-cut", None, Theme::icon_default(), "Cut", None, false, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.cut_selected();
                    cx.notify();
                })))
                .child(self.ctx_row("ctx-c-copy", None, Theme::icon_default(), "Copy", None, false, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.copy_selected();
                    cx.notify();
                })))
                .child(self.ctx_divider())
                .child(self.ctx_row("ctx-c-shortcut", Some(Icon::Link), Theme::icon_default(), "Create shortcut", None, false, cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    match fs_ops::create_shortcut(&sc_path) {
                        Ok(_) => {
                            this.set_info("Created shortcut");
                            this.reload_entries();
                        }
                        Err(e) => this.set_error(e),
                    }
                    cx.notify();
                })))
                .child(self.ctx_row("ctx-c-del", None, Theme::icon_default(), "Delete", None, false, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.delete_selected(cx);
                    cx.notify();
                })))
                .child(self.ctx_row("ctx-c-rename", None, Theme::icon_default(), "Rename", None, false, cx.listener(|this, _, window, cx| {
                    this.context_menu = None;
                    if this.tab().selected_indices.len() > 1 {
                        this.open_bulk_rename();
                    } else if let Some(e) = this.selected_entry() {
                        let name = e.name.clone();
                        this.start_input(InputMode::Rename, name, window, cx);
                    }
                    cx.notify();
                })))
                .child(self.ctx_divider())
                .child(self.ctx_row("ctx-c-props", None, Theme::icon_default(), "Properties", None, false, cx.listener(move |this, _, _, cx| {
                    this.open_properties_modal(prop_path.clone());
                    cx.notify();
                })));

            return panel.into_any_element();
        }

        // === MODERN WINDOWS 11 CONTEXT MENU ===
        let mut action_bar = div()
            .flex()
            .items_center()
            .child(self.ctx_top_btn("ctx-cut", Icon::Scissors, "Cut", has_sel, cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                this.cut_selected();
                cx.notify();
            })))
            .child(self.ctx_vdiv())
            .child(self.ctx_top_btn("ctx-copy", Icon::Copy, "Copy", has_sel, cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                this.copy_selected();
                cx.notify();
            })))
            .child(self.ctx_vdiv());

        if has_clip {
            action_bar = action_bar
                .child(self.ctx_top_btn("ctx-paste", Icon::Clipboard, "Paste", true, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.paste_clipboard();
                    cx.notify();
                })))
                .child(self.ctx_vdiv());
        }

        action_bar = action_bar
            .child(self.ctx_top_btn("ctx-rename", Icon::Pencil, "Rename", single_sel || self.tab().selected_indices.len() > 1, cx.listener(|this, _, window, cx| {
                this.context_menu = None;
                if this.tab().selected_indices.len() > 1 {
                    this.open_bulk_rename();
                } else if let Some(e) = this.selected_entry() {
                    let name = e.name.clone();
                    this.start_input(InputMode::Rename, name, window, cx);
                }
                cx.notify();
            })))
            .child(self.ctx_vdiv())
            .child(self.ctx_top_btn("ctx-del", Icon::Trash, "Delete", has_sel, cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                this.delete_selected(cx);
                cx.notify();
            })));

        if !bar_at_bottom {
            panel = panel.child(
                div()
                    .pb(px(6.0))
                    .mb(px(2.0))
                    .border_b_1()
                    .border_color(Theme::border_subtle())
                    .child(action_bar),
            );
        }

        panel = panel.child(self.ctx_row(
            "ctx-open",
            Some(if entry.is_dir { Icon::Folder } else { entry.icon() }),
            if entry.is_dir { Theme::folder() } else { Theme::icon_default() },
            "Open",
            Some("Enter"),
            false,
            cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                this.open_selected();
                cx.notify();
            }),
        ));

        if !entry.is_dir {
            let ow_path = entry.path.clone();
            panel = panel.child(self.ctx_row(
                "ctx-open-with",
                Some(Icon::ExternalLink),
                Theme::accent(),
                "Open with",
                Some(">"),
                false,
                cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    if let Err(err) = fs_ops::open_with_dialog(&ow_path) {
                        this.set_error(err);
                    }
                    cx.notify();
                }),
            ));
        }

        if !self.tab().filter_query.trim().is_empty() {
            if let Some(parent_dir) = entry.path.parent().map(|p| p.to_path_buf()) {
                let target_path = entry.path.clone();
                panel = panel.child(self.ctx_row(
                    "ctx-open-loc",
                    Some(Icon::Folder),
                    Theme::folder(),
                    "Open file location",
                    None,
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.context_menu = None;
                        this.navigate_to(parent_dir.clone(), true);
                        if let Some(pos) = this.entries.iter().position(|e| e.path == target_path) {
                            this.tab_mut().select_single(pos);
                            this.update_preview();
                        }
                        cx.notify();
                    }),
                ));
            }
        }

        if entry.is_dir {
            let p_tab = entry.path.clone();
            let p_win = entry.path.clone();
            let p_pin = entry.path.clone();
            let pin_label = if self.is_pinned(&p_pin) {
                "Unpin from Quick access"
            } else {
                "Pin to Quick access"
            };
            panel = panel
                .child(self.ctx_row("ctx-open-tab", Some(Icon::Plus), Theme::accent(), "Open in new tab", None, false, cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    this.add_tab(Some(TabLocation::Folder(p_tab.clone())));
                    cx.notify();
                })))
                .child(self.ctx_row("ctx-open-win", Some(Icon::ExternalLink), Theme::accent(), "Open in new window", None, false, cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    if let Err(err) = fs_ops::open_in_new_window(&p_win) {
                        this.set_error(err);
                    }
                    cx.notify();
                })))
                .child(self.ctx_row("ctx-pin", Some(Icon::Pin), Theme::accent(), pin_label, None, false, cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    this.toggle_pin(p_pin.clone());
                    cx.notify();
                })));
        }

        if entry.is_archive() {
            let p_tab = entry.path.clone();
            panel = panel.child(self.ctx_row(
                "ctx-arch-tab",
                Some(Icon::Plus),
                Theme::accent(),
                "Open in new tab",
                None,
                false,
                cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    this.add_tab(Some(TabLocation::Archive {
                        archive_path: p_tab.clone(),
                        inner_dir: String::new(),
                    }));
                    cx.notify();
                }),
            ));
        }

        if is_archive {
            let ap = entry.path.clone();
            panel = panel.child(self.ctx_row("ctx-extract", Some(Icon::FolderPlus), Theme::icon_default(), "Extract All...", None, false, cx.listener(move |this, _, _, cx| {
                this.context_menu = None;
                this.start_extract(ap.clone());
                cx.notify();
            })));
        }
        panel = panel.child(self.render_compress_row_with_flyout(
            "ctx-compress",
            &compress_dir,
            menu.compress_submenu,
            menu.compress_extra,
            menu_w,
            open_left,
            cx,
        ));

        let copy_path_str = format!("\"{}\"", entry.path.display());
        let prop_path = entry.path.clone();
        panel = panel
            .child(self.ctx_row("ctx-copy-path", Some(Icon::Copy), Theme::icon_default(), "Copy as path", Some("Ctrl+Shift+C"), false, cx.listener(move |this, _, _, cx| {
                this.context_menu = None;
                cx.write_to_clipboard(ClipboardItem::new_string(copy_path_str.clone()));
                this.set_info("Copied path to clipboard");
                cx.notify();
            })))
            .child(self.ctx_row("ctx-props", Some(Icon::Wrench), Theme::icon_default(), "Properties", Some("Alt+Enter"), false, cx.listener(move |this, _, _, cx| {
                this.open_properties_modal(prop_path.clone());
                cx.notify();
            })))
            .child(self.ctx_divider())
            .child(self.ctx_row("ctx-term", Some(Icon::Terminal), Theme::icon_default(), "Open in Terminal", None, false, cx.listener(move |this, _, _, cx| {
                this.context_menu = None;
                if let Err(err) = fs_ops::open_in_terminal(&term_dir) {
                    this.set_error(err);
                } else {
                    this.set_info("Opened PowerShell");
                }
                cx.notify();
            })));

            let mut tag_picker = div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(30.0))
                .px(px(10.0))
                .child(div().text_xs().text_color(Theme::text_muted()).child("Tag"));

            let mut dots = div().flex().items_center().gap(px(6.0));
            for (i, tag) in ColorTag::ALL.into_iter().enumerate() {
                dots = dots.child(
                    div()
                        .id(SharedString::from(format!("ctx-tag-{}", i)))
                        .w(px(14.0))
                        .h(px(14.0))
                        .rounded(px(99.0))
                        .bg(tag.color())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.set_color_tag_for_selected(Some(tag));
                            cx.notify();
                        })),
                );
            }
            dots = dots.child(
                div()
                    .id("ctx-tag-clear")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(16.0))
                    .h(px(16.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(Theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.set_color_tag_for_selected(None);
                        cx.notify();
                    }))
                    .child(Icon::Close.render(10.0, Theme::text_muted())),
            );
            tag_picker = tag_picker.child(dots);

            panel = panel
            .child(self.ctx_divider())
            .child(tag_picker)
            .child(self.ctx_divider())
            .child(self.ctx_row("ctx-show-more", Some(Icon::ExternalLink), Theme::accent(), "Show more options", None, false, cx.listener(|this, _, _, cx| {
                if let Some(m) = &mut this.context_menu {
                    m.show_more = true;
                }
                cx.notify();
            })));

        if bar_at_bottom {
            let mut bottom_bar = div()
                .flex()
                .items_center()
                .pt(px(6.0))
                .mt(px(2.0))
                .border_t_1()
                .border_color(Theme::border_subtle())
                .child(self.ctx_top_btn("ctx-b-cut", Icon::Scissors, "Cut", has_sel, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.cut_selected();
                    cx.notify();
                })))
                .child(self.ctx_vdiv())
                .child(self.ctx_top_btn("ctx-b-copy", Icon::Copy, "Copy", has_sel, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.copy_selected();
                    cx.notify();
                })))
                .child(self.ctx_vdiv());

            if has_clip {
                bottom_bar = bottom_bar
                    .child(self.ctx_top_btn("ctx-b-paste", Icon::Clipboard, "Paste", true, cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.paste_clipboard();
                        cx.notify();
                    })))
                    .child(self.ctx_vdiv());
            }

            bottom_bar = bottom_bar
                .child(self.ctx_top_btn("ctx-b-rename", Icon::Pencil, "Rename", single_sel || self.tab().selected_indices.len() > 1, cx.listener(|this, _, window, cx| {
                    this.context_menu = None;
                    if this.tab().selected_indices.len() > 1 {
                        this.open_bulk_rename();
                    } else if let Some(e) = this.selected_entry() {
                        let name = e.name.clone();
                        this.start_input(InputMode::Rename, name, window, cx);
                    }
                    cx.notify();
                })))
                .child(self.ctx_vdiv())
                .child(self.ctx_top_btn("ctx-b-del", Icon::Trash, "Delete", has_sel, cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.delete_selected(cx);
                    cx.notify();
                })));

            panel = panel.child(bottom_bar);
        }

        panel.into_any_element()
    }

    fn render_compress_row_with_flyout(
        &self,
        id: &'static str,
        dest_dir: &PathBuf,
        open: bool,
        show_extra: bool,
        menu_w: f32,
        open_left: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut container = div().relative().w_full().child(
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_between()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(4.0))
                .bg(if open { Theme::bg_hover() } else { Theme::bg_toolbar() })
                .hover(|s| s.bg(Theme::bg_hover()))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(m) = &mut this.context_menu {
                        m.compress_submenu = !m.compress_submenu;
                        if !m.compress_submenu {
                            m.compress_extra = false;
                        }
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_none()
                                .w(px(18.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::FileArchive.render(15.0, Theme::accent())),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(Theme::text_primary())
                                .child("Compress to..."),
                        ),
                )
                .child(Icon::ChevronRight.render(13.0, Theme::text_muted())),
        );

        if open {
            let primary_formats = [
                ("ZIP File", ArchiveFormat::Zip),
                ("7z File", ArchiveFormat::SevenZip),
                ("TAR File", ArchiveFormat::Tar),
            ];
            let extra_formats = [
                ("TAR.GZ File", ArchiveFormat::TarGz),
                ("TAR.BZ2 File", ArchiveFormat::TarBz2),
                ("TAR.ZST File", ArchiveFormat::TarZst),
            ];

            let mut flyout = div()
                .id("ctx-compress-flyout")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .absolute()
                .top(px(-4.0))
                .w(px(164.0))
                .p(px(5.0))
                .rounded(px(8.0))
                .bg(Theme::bg_toolbar())
                .border_1()
                .border_color(Theme::border())
                .flex()
                .flex_col()
                .gap(px(2.0));

            flyout = if open_left {
                flyout.left(px(-168.0))
            } else {
                flyout.left(px(menu_w - 8.0))
            };

            for (i, (label, fmt)) in primary_formats.into_iter().enumerate() {
                let paths = self.selected_paths();
                let dest = dest_dir.clone();
                flyout = flyout.child(
                    div()
                        .id(SharedString::from(format!("ctx-fmt-{}", i)))
                        .flex()
                        .items_center()
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(Theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.start_compress(paths.clone(), dest.clone(), fmt);
                            cx.notify();
                        }))
                        .child(div().text_xs().text_color(Theme::text_primary()).child(label)),
                );
            }

            if show_extra {
                flyout = flyout.child(self.ctx_divider());
                for (i, (label, fmt)) in extra_formats.into_iter().enumerate() {
                    let paths = self.selected_paths();
                    let dest = dest_dir.clone();
                    flyout = flyout.child(
                        div()
                            .id(SharedString::from(format!("ctx-fmt-extra-{}", i)))
                            .flex()
                            .items_center()
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(4.0))
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                this.start_compress(paths.clone(), dest.clone(), fmt);
                                cx.notify();
                            }))
                            .child(div().text_xs().text_color(Theme::text_secondary()).child(label)),
                    );
                }
            } else {
                flyout = flyout.child(
                    div()
                        .id("ctx-fmt-more")
                        .flex()
                        .items_center()
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(Theme::bg_hover()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(m) = &mut this.context_menu {
                                m.compress_extra = true;
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(Theme::text_primary())
                                .child("Additional options"),
                        ),
                );
            }

            container = container.child(flyout);
        }

        container
    }

    fn ctx_divider(&self) -> impl IntoElement {
        div()
            .h(px(1.0))
            .w_full()
            .my(px(3.0))
            .bg(Theme::border_subtle())
    }

    fn ctx_vdiv(&self) -> impl IntoElement {
        div()
            .w(px(1.0))
            .h(px(34.0))
            .bg(Theme::border_subtle())
    }

    fn ctx_top_btn(
        &self,
        id: &'static str,
        icon: Icon,
        label: &'static str,
        enabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let icon_color = if enabled {
            Theme::accent()
        } else {
            Theme::text_disabled()
        };
        let text_color = if enabled {
            Theme::text_primary()
        } else {
            Theme::text_disabled()
        };

        let base = div()
            .id(id)
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .py(px(5.0))
            .gap(px(4.0))
            .rounded(px(5.0));

        if enabled {
            base.hover(|s| s.bg(Theme::bg_hover()))
                .cursor_pointer()
                .on_click(on_click)
                .child(icon.render(16.0, icon_color))
                .child(div().text_xs().text_color(text_color).child(label))
        } else {
            base.child(icon.render(16.0, icon_color))
                .child(div().text_xs().text_color(text_color).child(label))
        }
    }

    fn ctx_row(
        &self,
        id: &'static str,
        icon: Option<Icon>,
        icon_color: Rgba,
        label: &'static str,
        shortcut: Option<&'static str>,
        bold: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let icon_slot = div()
            .flex_none()
            .w(px(18.0))
            .h(px(18.0))
            .flex()
            .items_center()
            .justify_center()
            .children(icon.map(|ic| ic.render(15.0, icon_color)));

        div()
            .id(id)
            .flex()
            .items_center()
            .justify_between()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(4.0))
            .hover(|s| s.bg(Theme::bg_hover()))
            .cursor_pointer()
            .on_click(on_click)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon_slot)
                    .child(
                        div()
                            .text_xs()
                            .font_weight(if bold {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(Theme::text_primary())
                            .child(label),
                    ),
            )
            .children(shortcut.map(|sc| {
                div()
                    .text_xs()
                    .text_color(Theme::text_muted())
                    .child(sc)
            }))
    }

    // 8. Floating Background Copy/Move & Archive Progress Card
    fn render_transfer_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(job) = &self.archive_job {
            return div()
                .id("archive-progress-card")
                .absolute()
                .right(px(16.0))
                .bottom(px(36.0))
                .w(px(290.0))
                .p(px(12.0))
                .rounded(px(8.0))
                .bg(Theme::bg_toolbar())
                .border_1()
                .border_color(Theme::accent())
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(Icon::FileArchive.render(18.0, Theme::accent()))
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::text_primary())
                        .child(job.label.clone()),
                )
                .into_any_element();
        }

        let Some(snap) = &self.transfer_snapshot else {
            return div().into_any_element();
        };

        let title = format!(
            "{} {} {} - {}%",
            if snap.is_move { "Moving" } else { "Copying" },
            snap.item_count,
            if snap.item_count == 1 { "item" } else { "items" },
            snap.percent()
        );
        let bar_w = (276.0 * snap.ratio()).max(4.0);
        let speed = snap.speed_label();

        div()
            .id("transfer-progress-card")
            .absolute()
            .right(px(16.0))
            .bottom(px(36.0))
            .w(px(310.0))
            .p(px(12.0))
            .rounded(px(8.0))
            .bg(Theme::bg_toolbar())
            .border_1()
            .border_color(Theme::border())
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Theme::text_primary())
                            .child(title),
                    )
                    .child(
                        div()
                            .id("transfer-cancel")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(4.0))
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(job) = &this.active_transfer {
                                    job.cancel();
                                }
                                cx.notify();
                            }))
                            .child(Icon::Close.render(12.0, Theme::text_muted())),
                    ),
            )
            .child(
                div()
                    .w(px(276.0))
                    .h(px(6.0))
                    .rounded(px(99.0))
                    .bg(Theme::bg_content())
                    .overflow_hidden()
                    .child(div().w(px(bar_w)).h_full().bg(Theme::accent())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(Theme::text_muted())
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .child(snap.current_file.clone()),
                    )
                    .child(div().pl(px(8.0)).child(speed)),
            )
            .into_any_element()
    }

    // 9. Windows 11 Bottom Status Bar
    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let total_items = if self.tab().location == TabLocation::ThisPc {
            format!("{} drives", self.drives_detailed.len())
        } else {
            format!("{} items", self.entries.len())
        };

        let sel = self.selected_entries();
        let selected_text = if sel.is_empty() {
            String::new()
        } else if sel.len() == 1 {
            if sel[0].is_dir {
                "1 item selected".to_string()
            } else {
                format!("1 item selected   {}", sel[0].formatted_size())
            }
        } else {
            let sum: u64 = sel.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
            format!(
                "{} items selected   {}",
                sel.len(),
                fs_ops::format_bytes(sum)
            )
        };

        let feedback = self.status_message.as_ref().map(|m| {
            let single_line = m.text.lines().next().unwrap_or(&m.text).to_string();
            div()
                .max_w(px(420.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_xs()
                .text_color(if m.is_error {
                    Theme::danger()
                } else {
                    Theme::success()
                })
                .child(single_line)
        });

        let git_branch_pill = self
            .git_status
            .as_ref()
            .and_then(|g| g.branch.clone())
            .map(|branch| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(7.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(Theme::bg_toolbar())
                    .text_xs()
                    .text_color(Theme::accent())
                    .child(Icon::GitBranch.render(11.0, Theme::accent()))
                    .child(branch)
            });

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(22.0))
            .w_full()
            .px(px(6.0))
            .bg(Theme::bg_canvas())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .text_xs()
                    .text_color(Theme::text_secondary())
                    .child(total_items)
                    .child(selected_text)
                    .children(git_branch_pill)
                    .children(feedback),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        div()
                            .id("status-view-list")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(24.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .bg(if self.view_mode == ViewMode::List {
                                Theme::bg_selected()
                            } else {
                                Theme::bg_statusbar()
                            })
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view_mode = ViewMode::List;
                                cx.notify();
                            }))
                            .child(Icon::List.render(12.0, Theme::icon_default())),
                    )
                    .child(
                        div()
                            .id("status-view-grid")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(24.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .bg(if self.view_mode == ViewMode::Grid {
                                Theme::bg_selected()
                            } else {
                                Theme::bg_statusbar()
                            })
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view_mode = ViewMode::Grid;
                                cx.notify();
                            }))
                            .child(Icon::Grid.render(12.0, Theme::icon_default())),
                    ),
            )
    }
    fn render_hash_section(&self, file_path: &PathBuf, cx: &mut Context<Self>) -> impl IntoElement {
        let mut section = div().flex().flex_col().gap(px(6.0)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::text_secondary())
                        .child("Checksum"),
                )
                .child(
                    div()
                        .id("details-calc-hash")
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(Theme::bg_hover())
                        .text_xs()
                        .text_color(Theme::accent())
                        .hover(|s| s.bg(Theme::bg_selected()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.start_hash_for_selected();
                            cx.notify();
                        }))
                        .child("Calculate"),
                ),
        );

        match &self.hash_display {
            Some(HashDisplay::Calculating(p)) if p == file_path => {
                section = section.child(
                    div()
                        .text_xs()
                        .text_color(Theme::text_muted())
                        .child("Computing SHA-256 & MD5..."),
                );
            }
            Some(HashDisplay::Ready(p, sha256, md5)) if p == file_path => {
                let sha_copy = sha256.clone();
                let md5_copy = md5.clone();
                let sha_short = format!("{}...{}", &sha256[..14], &sha256[sha256.len() - 8..]);
                let md5_short = format!("{}...{}", &md5[..12], &md5[md5.len() - 6..]);
                section = section
                    .child(
                        div()
                            .id("copy-sha256")
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(Theme::bg_content())
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(sha_copy.clone()));
                                this.set_info("Copied SHA-256 to clipboard");
                                cx.notify();
                            }))
                            .child(div().text_xs().text_color(Theme::text_muted()).child("SHA-256"))
                            .child(div().text_xs().text_color(Theme::text_primary()).child(sha_short)),
                    )
                    .child(
                        div()
                            .id("copy-md5")
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(Theme::bg_content())
                            .hover(|s| s.bg(Theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(md5_copy.clone()));
                                this.set_info("Copied MD5 to clipboard");
                                cx.notify();
                            }))
                            .child(div().text_xs().text_color(Theme::text_muted()).child("MD5"))
                            .child(div().text_xs().text_color(Theme::text_primary()).child(md5_short)),
                    );
            }
            Some(HashDisplay::Error(p, err)) if p == file_path => {
                section = section.child(
                    div()
                        .text_xs()
                        .text_color(Theme::danger())
                        .child(err.clone()),
                );
            }
            _ => {}
        }

        section
    }

    // Dual-Pane Secondary Explorer Pane (supports full Drag & Drop between panes!)
    fn render_secondary_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.split_view {
            return div().into_any_element();
        }

        let sec_dir = self.secondary_dir.clone();
        let drop_root = sec_dir.clone();
        let can_up = sec_dir.parent().is_some();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(32.0))
            .px(px(10.0))
            .gap(px(8.0))
            .bg(Theme::bg_toolbar())
            .border_b_1()
            .border_color(Theme::border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(self.nav_icon_btn("sec-up", Icon::ArrowUp, can_up, cx.listener(|this, _, _, cx| {
                        if let Some(p) = this.secondary_dir.parent().map(|pp| pp.to_path_buf()) {
                            this.secondary_dir = p;
                            this.reload_secondary();
                            cx.notify();
                        }
                    })))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_xs()
                            .text_color(Theme::text_primary())
                            .child(sec_dir.display().to_string()),
                    ),
            )
            .child(
                div()
                    .id("sec-close")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(Theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.split_view = false;
                        cx.notify();
                    }))
                    .child(Icon::Close.render(12.0, Theme::text_muted())),
            );

        let mut rows = div()
            .id("sec-list-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .p(px(6.0))
            .gap(px(1.0))
            .overflow_y_scroll();

        for (idx, entry) in self.secondary_entries.iter().enumerate() {
            let selected = self.secondary_selected == Some(idx);
            let icon = entry.icon();
            let icon_color = Self::icon_color_for_entry(entry);
            let entry_path = entry.path.clone();
            let is_dir = entry.is_dir;
            let drag_payload = DraggedFiles {
                paths: vec![entry.path.clone()],
                label: format!("Move {}", entry.name),
            };

            let mut row = div()
                .id(SharedString::from(format!("sec-row-{}", idx)))
                .flex()
                .items_center()
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(if selected {
                    Theme::border()
                } else {
                    Theme::bg_content()
                })
                .bg(if selected {
                    Theme::bg_selected()
                } else {
                    Theme::bg_content()
                })
                .hover(|s| {
                    s.bg(if selected {
                        Theme::bg_selected()
                    } else {
                        Theme::bg_hover_subtle()
                    })
                })
                .cursor_pointer()
                .on_drag(drag_payload, |drag, _, _, cx| {
                    cx.new(|_| DragBadge {
                        label: drag.label.clone(),
                    })
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.secondary_selected = Some(idx);
                    if event.click_count() >= 2 {
                        if is_dir {
                            this.secondary_dir = entry_path.clone();
                            this.secondary_selected = None;
                            this.reload_secondary();
                        } else if let Err(err) = fs_ops::open_with_system(&entry_path) {
                            this.set_error(err);
                        }
                    }
                    cx.notify();
                }));

            if is_dir {
                let drop_sub = entry.path.clone();
                row = row
                    .drag_over::<DraggedFiles>(|s, _, _, _| {
                        s.bg(Theme::bg_selected()).border_color(Theme::accent())
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedFiles, _, cx| {
                        this.start_transfer(drag.paths.clone(), drop_sub.clone(), true);
                        cx.notify();
                    }));
            }

            rows = rows.child(
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_none()
                                .w(px(18.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon.render(15.0, icon_color)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_xs()
                                .text_color(Theme::text_primary())
                                .child(entry.name.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(74.0))
                        .flex()
                        .justify_end()
                        .text_xs()
                        .text_color(Theme::text_muted())
                        .child(entry.formatted_size()),
                ),
            );
        }

        div()
            .id("secondary-pane-root")
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w(px(0.0))
            .bg(Theme::bg_content())
            .border_l_1()
            .border_color(Theme::border())
            .drag_over::<DraggedFiles>(|s, _, _, _| s.border_color(Theme::accent()))
            .on_drop(cx.listener(move |this, drag: &DraggedFiles, _, cx| {
                this.start_transfer(drag.paths.clone(), drop_root.clone(), true);
                cx.notify();
            }))
            .child(header)
            .child(rows)
            .into_any_element()
    }

    // Quick Look Modal (Spacebar ala macOS Finder)
    fn render_quick_look_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.quick_look_open {
            return div().into_any_element();
        }
        let Some(entry) = self.selected_entry() else {
            return div().into_any_element();
        };

        let body: AnyElement = if let Some(thumb) = self.thumbnail_path_for(entry) {
            if entry.is_image() || entry.is_video() {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h(px(380.0))
                    .rounded(px(6.0))
                    .bg(Theme::bg_content())
                    .overflow_hidden()
                    .child(
                        img(thumb)
                            .w_full()
                            .h(px(370.0))
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element()
            } else if let Some(text) = &self.preview_text {
                div()
                    .id("ql-text-scroll")
                    .w_full()
                    .h(px(380.0))
                    .p(px(12.0))
                    .rounded(px(6.0))
                    .bg(Theme::bg_content())
                    .text_xs()
                    .text_color(Theme::text_secondary())
                    .overflow_y_scroll()
                    .child(text.clone())
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h(px(260.0))
                    .gap(px(12.0))
                    .child(img(thumb).w(px(84.0)).h(px(84.0)).object_fit(ObjectFit::Contain))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .child(format!(
                                "{}  ·  {}  ·  Modified {}",
                                entry.kind_label,
                                entry.formatted_size(),
                                entry.formatted_modified()
                            )),
                    )
                    .into_any_element()
            }
        } else if let Some(text) = &self.preview_text {
            div()
                .id("ql-text-scroll")
                .w_full()
                .h(px(380.0))
                .p(px(12.0))
                .rounded(px(6.0))
                .bg(Theme::bg_content())
                .text_xs()
                .text_color(Theme::text_secondary())
                .overflow_y_scroll()
                .child(text.clone())
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .w_full()
                .h(px(220.0))
                .gap(px(10.0))
                .child(entry.icon().render(64.0, Self::icon_color_for_entry(entry)))
                .child(
                    div()
                        .text_xs()
                        .text_color(Theme::text_secondary())
                        .child(format!(
                            "{}  ·  {}",
                            entry.kind_label,
                            entry.formatted_size()
                        )),
                )
                .into_any_element()
        };

        div()
            .id("ql-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x000000aa))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.quick_look_open = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("ql-modal")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px(680.0))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(Theme::bg_toolbar())
                    .border_1()
                    .border_color(Theme::border())
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_primary())
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("ql-open")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .bg(Theme::accent())
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(Theme::text_on_accent())
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.quick_look_open = false;
                                                this.open_selected();
                                                cx.notify();
                                            }))
                                            .child("Open"),
                                    )
                                    .child(
                                        div()
                                            .id("ql-close")
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .bg(Theme::bg_hover())
                                            .text_xs()
                                            .text_color(Theme::text_secondary())
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.quick_look_open = false;
                                                cx.notify();
                                            }))
                                            .child("Space / Esc"),
                                    ),
                            ),
                    )
                    .child(body),
            )
            .into_any_element()
    }

    // Bulk / Batch Rename Modal
    fn render_bulk_rename_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(modal) = &self.bulk_rename else {
            return div().into_any_element();
        };

        let field_box = |id: &'static str,
                         label: &'static str,
                         val: String,
                         active: bool,
                         target_field: BulkRenameField,
                         cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(4.0))
                .child(div().text_xs().text_color(Theme::text_muted()).child(label))
                .child(
                    div()
                        .id(id)
                        .h(px(30.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .rounded(px(5.0))
                        .bg(Theme::bg_input())
                        .border_1()
                        .border_color(if active {
                            Theme::accent()
                        } else {
                            Theme::border()
                        })
                        .text_xs()
                        .text_color(Theme::text_primary())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(m) = &mut this.bulk_rename {
                                m.active_field = target_field;
                            }
                            this.focus_handle.focus(window, cx);
                            cx.notify();
                        }))
                        .child(if active {
                            format!("{}|", val)
                        } else if val.is_empty() {
                            "-".to_string()
                        } else {
                            val
                        }),
                )
        };

        let mut preview_list = div()
            .id("bulk-preview-scroll")
            .flex()
            .flex_col()
            .max_h(px(220.0))
            .p(px(8.0))
            .gap(px(4.0))
            .rounded(px(6.0))
            .bg(Theme::bg_content())
            .overflow_y_scroll();

        for (i, (_, orig)) in modal.targets.iter().enumerate() {
            let next = modal.config.preview_name(orig, i);
            let changed = next != *orig;
            preview_list = preview_list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_xs()
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(Theme::text_muted())
                            .child(orig.clone()),
                    )
                    .child(div().text_color(Theme::text_muted()).child("->"))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(if changed {
                                Theme::accent()
                            } else {
                                Theme::text_secondary()
                            })
                            .child(next),
                    ),
            );
        }

        div()
            .id("bulk-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x000000aa))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.bulk_rename = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("bulk-modal")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px(580.0))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(Theme::bg_toolbar())
                    .border_1()
                    .border_color(Theme::border())
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_primary())
                                    .child(format!("Bulk Rename ({} items)", modal.targets.len())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(Theme::text_muted())
                                    .child("Tab to switch field  ·  Enter to apply"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .child(field_box(
                                "br-replace",
                                "Replace to (new base name)",
                                modal.config.replace.clone(),
                                modal.active_field == BulkRenameField::Replace,
                                BulkRenameField::Replace,
                                cx,
                            ))
                            .child(field_box(
                                "br-find",
                                "Find text (optional)",
                                modal.config.find.clone(),
                                modal.active_field == BulkRenameField::Find,
                                BulkRenameField::Find,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .child(field_box(
                                "br-prefix",
                                "Prefix",
                                modal.config.prefix.clone(),
                                modal.active_field == BulkRenameField::Prefix,
                                BulkRenameField::Prefix,
                                cx,
                            ))
                            .child(field_box(
                                "br-suffix",
                                "Suffix",
                                modal.config.suffix.clone(),
                                modal.active_field == BulkRenameField::Suffix,
                                BulkRenameField::Suffix,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .id("br-toggle-num")
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .bg(if modal.config.numbering {
                                Theme::bg_selected()
                            } else {
                                Theme::bg_content()
                            })
                            .border_1()
                            .border_color(if modal.config.numbering {
                                Theme::accent()
                            } else {
                                Theme::border()
                            })
                            .text_xs()
                            .text_color(if modal.config.numbering {
                                Theme::accent()
                            } else {
                                Theme::text_secondary()
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(m) = &mut this.bulk_rename {
                                    m.config.numbering = !m.config.numbering;
                                }
                                cx.notify();
                            }))
                            .child(if modal.config.numbering {
                                "Auto-Numbering (_001, _002): ON"
                            } else {
                                "Auto-Numbering (_001, _002): OFF"
                            }),
                    )
                    .child(preview_list)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("br-cancel")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(5.0))
                                    .bg(Theme::bg_hover())
                                    .text_xs()
                                    .text_color(Theme::text_secondary())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.bulk_rename = None;
                                        cx.notify();
                                    }))
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id("br-apply")
                                    .px(px(14.0))
                                    .py(px(6.0))
                                    .rounded(px(5.0))
                                    .bg(Theme::accent())
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_on_accent())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_bulk_rename();
                                        cx.notify();
                                    }))
                                    .child("Apply Rename"),
                            ),
                    ),
            )
            .into_any_element()
    }

    // Custom Dark Fluent Properties Modal (replaces legacy white Win32 dialog)
    fn render_properties_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(modal) = &self.properties_modal else {
            return div().into_any_element();
        };

        let p = &modal.props;
        let is_dirty = modal.name_input.trim() != p.name
            || modal.readonly != p.readonly
            || modal.hidden != p.hidden;

        let icon_el: AnyElement = if p.is_dir {
            Icon::Folder.render(34.0, Theme::folder()).into_any_element()
        } else {
            Icon::File.render(34.0, Theme::icon_default()).into_any_element()
        };

        let size_text = if p.is_dir {
            let st = &modal.folder_stats;
            if st.done {
                fs_ops::format_bytes_with_commas(st.total_bytes)
            } else {
                format!("{} (scanning...)", fs_ops::format_bytes_with_commas(st.total_bytes))
            }
        } else {
            fs_ops::format_bytes_with_commas(p.size)
        };

        let size_on_disk_text = if p.is_dir {
            fs_ops::format_bytes_with_commas(modal.folder_stats.size_on_disk)
        } else {
            let alloc = if p.size == 0 {
                0
            } else {
                ((p.size + 4095) / 4096) * 4096
            };
            fs_ops::format_bytes_with_commas(alloc)
        };

        let contains_text = format!(
            "{} Files, {} Folders{}",
            modal.folder_stats.files,
            modal.folder_stats.folders,
            if modal.folder_stats.done { "" } else { " ..." }
        );

        let kv_row = |label: &'static str, value: String| {
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(92.0))
                        .text_xs()
                        .text_color(Theme::text_muted())
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_xs()
                        .text_color(Theme::text_primary())
                        .child(value),
                )
        };

        let checkbox_row = |id: &'static str,
                            checked: bool,
                            label: &'static str,
                            on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .on_click(move |e, w, app| on_click(e, w, app))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(4.0))
                        .bg(if checked {
                            Theme::accent()
                        } else {
                            Theme::bg_input()
                        })
                        .border_1()
                        .border_color(if checked {
                            Theme::accent()
                        } else {
                            Theme::border()
                        })
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(Theme::text_on_accent())
                        .child(if checked { "✓" } else { "" }),
                )
                .child(div().text_xs().text_color(Theme::text_primary()).child(label))
        };

        let tab_btn = |id: &'static str,
                       label: &'static str,
                       active: bool,
                       target_tab: PropertiesTab,
                       cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(12.0))
                .py(px(6.0))
                .rounded_t(px(6.0))
                .bg(if active {
                    Theme::bg_content()
                } else {
                    Theme::bg_toolbar()
                })
                .border_b_2()
                .border_color(if active {
                    Theme::accent()
                } else {
                    Theme::bg_toolbar()
                })
                .text_xs()
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    Theme::text_primary()
                } else {
                    Theme::text_secondary()
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = &mut this.properties_modal {
                        m.tab = target_tab;
                    }
                    cx.notify();
                }))
                .child(label)
        };

        let mut tabs_bar = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .border_b_1()
            .border_color(Theme::border_subtle())
            .child(tab_btn(
                "prop-tab-gen",
                "General",
                modal.tab == PropertiesTab::General,
                PropertiesTab::General,
                cx,
            ));

        if p.is_dir {
            tabs_bar = tabs_bar.child(tab_btn(
                "prop-tab-share",
                "Sharing",
                modal.tab == PropertiesTab::Sharing,
                PropertiesTab::Sharing,
                cx,
            ));
        }

        tabs_bar = tabs_bar
            .child(tab_btn(
                "prop-tab-sec",
                "Security",
                modal.tab == PropertiesTab::Security,
                PropertiesTab::Security,
                cx,
            ))
            .child(tab_btn(
                "prop-tab-prev",
                "Previous Versions",
                modal.tab == PropertiesTab::PreviousVersions,
                PropertiesTab::PreviousVersions,
                cx,
            ));

        if p.is_dir {
            tabs_bar = tabs_bar.child(tab_btn(
                "prop-tab-cust",
                "Customize",
                modal.tab == PropertiesTab::Customize,
                PropertiesTab::Customize,
                cx,
            ));
        } else {
            tabs_bar = tabs_bar.child(tab_btn(
                "prop-tab-hash",
                "Checksum",
                modal.tab == PropertiesTab::Checksum,
                PropertiesTab::Checksum,
                cx,
            ));
        }

        let tab_body: AnyElement = match modal.tab {
            PropertiesTab::General => {
                let mut body = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .child(icon_el)
                            .child(
                                div()
                                    .id("prop-name-input")
                                    .flex_1()
                                    .h(px(32.0))
                                    .px(px(10.0))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.0))
                                    .bg(Theme::bg_input())
                                    .border_1()
                                    .border_color(if modal.editing_name {
                                        Theme::accent()
                                    } else {
                                        Theme::border()
                                    })
                                    .text_xs()
                                    .text_color(Theme::text_primary())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(m) = &mut this.properties_modal {
                                            m.editing_name = true;
                                        }
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    }))
                                    .child(if modal.editing_name {
                                        format!("{}|", modal.name_input)
                                    } else {
                                        modal.name_input.clone()
                                    }),
                            ),
                    )
                    .child(div().h(px(1.0)).w_full().bg(Theme::border_subtle()))
                    .child(kv_row("Type:", p.kind_label.clone()))
                    .child(kv_row("Location:", p.location.clone()))
                    .child(kv_row("Size:", size_text))
                    .child(kv_row("Size on disk:", size_on_disk_text));

                if p.is_dir {
                    body = body.child(kv_row("Contains:", contains_text));
                }

                body = body
                    .child(div().h(px(1.0)).w_full().bg(Theme::border_subtle()))
                    .child(kv_row("Created:", p.created.clone()))
                    .child(kv_row("Modified:", p.modified.clone()))
                    .child(kv_row("Accessed:", p.accessed.clone()))
                    .child(div().h(px(1.0)).w_full().bg(Theme::border_subtle()))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(92.0))
                                    .text_xs()
                                    .text_color(Theme::text_muted())
                                    .child("Attributes:"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(checkbox_row(
                                        "prop-attr-ro",
                                        modal.readonly,
                                        if p.is_dir {
                                            "Read-only (folder)"
                                        } else {
                                            "Read-only"
                                        },
                                        Box::new(cx.listener(|this, _, _, cx| {
                                            if let Some(m) = &mut this.properties_modal {
                                                m.readonly = !m.readonly;
                                            }
                                            cx.notify();
                                        })),
                                    ))
                                    .child(checkbox_row(
                                        "prop-attr-hid",
                                        modal.hidden,
                                        "Hidden",
                                        Box::new(cx.listener(|this, _, _, cx| {
                                            if let Some(m) = &mut this.properties_modal {
                                                m.hidden = !m.hidden;
                                            }
                                            cx.notify();
                                        })),
                                    )),
                            ),
                    );

                body.into_any_element()
            }
            PropertiesTab::Sharing => {
                let extra = &modal.extra;
                let share_status = if !extra.loaded {
                    "Checking...".to_string()
                } else if let Some(name) = &extra.share_name {
                    format!("Shared as {}", name)
                } else {
                    "Not Shared".to_string()
                };
                let net_path = extra
                    .network_path
                    .clone()
                    .unwrap_or_else(|| "Not Shared".to_string());
                let copy_target = extra
                    .network_path
                    .clone()
                    .unwrap_or_else(|| p.path.display().to_string());

                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        // Group Box 1: Network File and Folder Sharing
                        div()
                            .flex()
                            .flex_col()
                            .p(px(10.0))
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .bg(Theme::bg_input())
                            .border_1()
                            .border_color(Theme::border_subtle())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_secondary())
                                    .child("Network File and Folder Sharing"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.0))
                                    .child(Icon::Folder.render(28.0, Theme::folder()))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(Theme::text_primary())
                                                    .child(p.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(Theme::text_muted())
                                                    .child(share_status),
                                            ),
                                    ),
                            )
                            .child(kv_row("Network Path:", net_path))
                            .child(
                                div()
                                    .flex()
                                    .child(
                                        div()
                                            .id("prop-copy-netpath")
                                            .px(px(12.0))
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .bg(Theme::bg_hover())
                                            .border_1()
                                            .border_color(Theme::border())
                                            .text_xs()
                                            .text_color(Theme::text_primary())
                                            .hover(|s| s.bg(Theme::bg_selected()))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_target.clone(),
                                                ));
                                                this.set_info("Copied path to clipboard");
                                                cx.notify();
                                            }))
                                            .child("Copy Path"),
                                    ),
                            ),
                    )
                    .child(
                        // Group Box 2: Advanced Sharing
                        div()
                            .flex()
                            .flex_col()
                            .p(px(10.0))
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .bg(Theme::bg_input())
                            .border_1()
                            .border_color(Theme::border_subtle())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_secondary())
                                    .child("Advanced Sharing"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(Theme::text_muted())
                                    .child("Set custom permissions, create multiple shares, and set other advanced sharing options."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .child(
                                        div()
                                            .id("prop-open-netcenter")
                                            .px(px(12.0))
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .bg(Theme::bg_hover())
                                            .border_1()
                                            .border_color(Theme::border())
                                            .text_xs()
                                            .text_color(Theme::text_primary())
                                            .hover(|s| s.bg(Theme::bg_selected()))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let _ = std::process::Command::new("control.exe")
                                                    .args(["/name", "Microsoft.NetworkAndSharingCenter"])
                                                    .spawn();
                                                this.set_info("Opened Network and Sharing Center");
                                                cx.notify();
                                            }))
                                            .child("Network and Sharing Center..."),
                                    ),
                            ),
                    )
                    .child(
                        // Group Box 3: Password Protection
                        div()
                            .flex()
                            .flex_col()
                            .p(px(10.0))
                            .gap(px(4.0))
                            .rounded(px(6.0))
                            .bg(Theme::bg_input())
                            .border_1()
                            .border_color(Theme::border_subtle())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_secondary())
                                    .child("Password Protection"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(Theme::text_muted())
                                    .child(format!(
                                        "People must have a user account and password for {} to access shared folders.",
                                        extra.computer_name
                                    )),
                            ),
                    )
                    .into_any_element()
            }
            PropertiesTab::Security => {
                let extra = &modal.extra;
                let sel_idx = modal
                    .selected_acl_idx
                    .min(extra.acl_entries.len().saturating_sub(1));

                let mut user_list = div()
                    .id("prop-acl-users")
                    .flex()
                    .flex_col()
                    .h(px(110.0))
                    .p(px(4.0))
                    .gap(px(2.0))
                    .rounded(px(5.0))
                    .bg(Theme::bg_input())
                    .border_1()
                    .border_color(Theme::border_subtle())
                    .overflow_y_scroll();

                if !extra.loaded {
                    user_list = user_list.child(
                        div()
                            .p(px(6.0))
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child("Loading NTFS permissions..."),
                    );
                } else {
                    for (i, entry) in extra.acl_entries.iter().enumerate() {
                        let active = i == sel_idx;
                        user_list = user_list.child(
                            div()
                                .id(SharedString::from(format!("prop-acl-u-{}", i)))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(if active {
                                    Theme::bg_selected()
                                } else {
                                    Theme::bg_input()
                                })
                                .hover(|s| s.bg(Theme::bg_hover()))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(m) = &mut this.properties_modal {
                                        m.selected_acl_idx = i;
                                    }
                                    cx.notify();
                                }))
                                .text_xs()
                                .text_color(if active {
                                    Theme::accent()
                                } else {
                                    Theme::text_primary()
                                })
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(entry.principal.clone()),
                        );
                    }
                }

                let selected_entry = extra.acl_entries.get(sel_idx);
                let perm_row = |label: &'static str, allow: bool, deny: bool| {
                    div()
                        .flex()
                        .items_center()
                        .h(px(22.0))
                        .px(px(8.0))
                        .text_xs()
                        .child(
                            div()
                                .flex_1()
                                .text_color(Theme::text_primary())
                                .child(label),
                        )
                        .child(
                            div()
                                .w(px(52.0))
                                .flex()
                                .justify_center()
                                .text_color(Theme::accent())
                                .child(if allow && !deny { "✓" } else { "" }),
                        )
                        .child(
                            div()
                                .w(px(52.0))
                                .flex()
                                .justify_center()
                                .text_color(Theme::danger())
                                .child(if deny { "✓" } else { "" }),
                        )
                };

                let mut perm_table = div()
                    .flex()
                    .flex_col()
                    .rounded(px(5.0))
                    .bg(Theme::bg_input())
                    .border_1()
                    .border_color(Theme::border_subtle())
                    .py(px(4.0));

                if let Some(se) = selected_entry {
                    perm_table = perm_table
                        .child(perm_row("Full control", se.full_control, se.deny))
                        .child(perm_row("Modify", se.modify, se.deny))
                        .child(perm_row("Read & execute", se.read_exec, se.deny))
                        .child(perm_row("List folder contents", se.list_contents, se.deny))
                        .child(perm_row("Read", se.read, se.deny))
                        .child(perm_row("Write", se.write, se.deny));
                }

                let perm_title = selected_entry
                    .map(|se| format!("Permissions for {}", se.principal))
                    .unwrap_or_else(|| "Permissions".to_string());

                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(kv_row("Object name:", p.path.display().to_string()))
                    .child(kv_row(
                        "Owner:",
                        if extra.loaded {
                            extra.owner.clone()
                        } else {
                            "Loading...".to_string()
                        },
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .child("Group or user names:"),
                    )
                    .child(user_list)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(4.0))
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(perm_title),
                            )
                            .child(div().w(px(52.0)).flex().justify_center().child("Allow"))
                            .child(div().w(px(52.0)).flex().justify_center().child("Deny")),
                    )
                    .child(perm_table)
                    .into_any_element()
            }
            PropertiesTab::PreviousVersions => {
                let extra = &modal.extra;
                let mut vlist = div()
                    .id("prop-vss-scroll")
                    .flex()
                    .flex_col()
                    .h(px(190.0))
                    .rounded(px(5.0))
                    .bg(Theme::bg_input())
                    .border_1()
                    .border_color(Theme::border_subtle())
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(26.0))
                            .px(px(10.0))
                            .bg(Theme::bg_toolbar())
                            .border_b_1()
                            .border_color(Theme::border_subtle())
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child(div().flex_1().child("Name"))
                            .child(div().w(px(140.0)).child("Date modified")),
                    );

                if !extra.loaded {
                    vlist = vlist.child(
                        div()
                            .p(px(10.0))
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child("Checking File History & Restore Points..."),
                    );
                } else if extra.previous_versions.is_empty() {
                    vlist = vlist.child(
                        div()
                            .p(px(10.0))
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child("There are no previous versions available."),
                    );
                } else {
                    for v in &extra.previous_versions {
                        vlist = vlist.child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(28.0))
                                .px(px(10.0))
                                .hover(|s| s.bg(Theme::bg_hover()))
                                .text_xs()
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(Icon::Folder.render(14.0, Theme::folder()))
                                        .child(div().text_color(Theme::text_primary()).child(p.name.clone())),
                                )
                                .child(div().w(px(140.0)).text_color(Theme::text_muted()).child(v.clone())),
                        );
                    }
                }

                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(Icon::Refresh.render(22.0, Theme::accent()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(Theme::text_secondary())
                                    .child("Previous versions come from File History or from restore points."),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(Theme::text_muted())
                            .child("Folder versions:"),
                    )
                    .child(vlist)
                    .into_any_element()
            }
            PropertiesTab::Customize => {
                let templates = [
                    "General items",
                    "Documents",
                    "Pictures",
                    "Music",
                    "Videos",
                ];
                let mut tpl_row = div().flex().flex_wrap().gap(px(6.0));
                for (i, tpl) in templates.into_iter().enumerate() {
                    let active = modal.customize_template == tpl;
                    tpl_row = tpl_row.child(
                        div()
                            .id(SharedString::from(format!("prop-tpl-{}", i)))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(if active {
                                Theme::bg_selected()
                            } else {
                                Theme::bg_toolbar()
                            })
                            .border_1()
                            .border_color(if active {
                                Theme::accent()
                            } else {
                                Theme::border()
                            })
                            .text_xs()
                            .text_color(if active {
                                Theme::accent()
                            } else {
                                Theme::text_secondary()
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(m) = &mut this.properties_modal {
                                    m.customize_template = tpl;
                                }
                                cx.notify();
                            }))
                            .child(tpl),
                    );
                }

                let pin_path = p.path.clone();
                let is_pinned = self.is_pinned(&pin_path);

                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        // Group Box 1: What kind of folder do you want?
                        div()
                            .flex()
                            .flex_col()
                            .p(px(10.0))
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .bg(Theme::bg_input())
                            .border_1()
                            .border_color(Theme::border_subtle())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_secondary())
                                    .child("What kind of folder do you want?"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(Theme::text_muted())
                                    .child("Optimize this folder for:"),
                            )
                            .child(tpl_row)
                            .child(checkbox_row(
                                "prop-cust-sub",
                                modal.apply_to_subfolders,
                                "Also apply this template to all subfolders",
                                Box::new(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = &mut this.properties_modal {
                                        m.apply_to_subfolders = !m.apply_to_subfolders;
                                    }
                                    cx.notify();
                                })),
                            )),
                    )
                    .child(
                        // Group Box 2: Folder icons & Quick access
                        div()
                            .flex()
                            .flex_col()
                            .p(px(10.0))
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .bg(Theme::bg_input())
                            .border_1()
                            .border_color(Theme::border_subtle())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_secondary())
                                    .child("Folder icons & Quick access"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .id("prop-cust-pin")
                                                    .px(px(12.0))
                                                    .py(px(5.0))
                                                    .rounded(px(5.0))
                                                    .bg(Theme::bg_hover())
                                                    .border_1()
                                                    .border_color(Theme::border())
                                                    .text_xs()
                                                    .text_color(Theme::text_primary())
                                                    .hover(|s| s.bg(Theme::bg_selected()))
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.toggle_pin(pin_path.clone());
                                                        cx.notify();
                                                    }))
                                                    .child(if is_pinned {
                                                        "Unpin from Quick access"
                                                    } else {
                                                        "Pin to Quick access"
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .id("prop-cust-reset")
                                                    .px(px(12.0))
                                                    .py(px(5.0))
                                                    .rounded(px(5.0))
                                                    .bg(Theme::bg_hover())
                                                    .border_1()
                                                    .border_color(Theme::border())
                                                    .text_xs()
                                                    .text_color(Theme::text_secondary())
                                                    .hover(|s| s.bg(Theme::bg_selected()))
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(m) = &mut this.properties_modal {
                                                            m.customize_template = "General items";
                                                            m.apply_to_subfolders = false;
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .child("Restore Default"),
                                            ),
                                    )
                                    .child(Icon::Folder.render(30.0, Theme::folder())),
                            ),
                    )
                    .into_any_element()
            }
            PropertiesTab::Checksum => {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .py(px(4.0))
                    .child(self.render_hash_section(&p.path, cx))
                    .into_any_element()
            }
        };

        div()
            .id("prop-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x000000aa))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_properties_modal();
                cx.notify();
            }))
            .child(
                div()
                    .id("prop-modal")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px(470.0))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(Theme::bg_toolbar())
                    .border_1()
                    .border_color(Theme::border())
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .overflow_hidden()
                                    .child(if p.is_dir {
                                        Icon::Folder.render(15.0, Theme::folder())
                                    } else {
                                        Icon::File.render(15.0, Theme::icon_default())
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(Theme::text_primary())
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(format!("{} Properties", p.name)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("prop-close-x")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(4.0))
                                    .hover(|s| s.bg(Theme::bg_hover()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_properties_modal();
                                        cx.notify();
                                    }))
                                    .child(Icon::Close.render(12.0, Theme::text_muted())),
                            ),
                    )
                    .child(tabs_bar)
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(px(6.0))
                            .bg(Theme::bg_content())
                            .border_1()
                            .border_color(Theme::border_subtle())
                            .child(tab_body),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("prop-ok")
                                    .px(px(18.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .bg(Theme::accent())
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Theme::text_on_accent())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_properties_modal(true);
                                        cx.notify();
                                    }))
                                    .child("OK"),
                            )
                            .child(
                                div()
                                    .id("prop-cancel")
                                    .px(px(14.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .bg(Theme::bg_hover())
                                    .text_xs()
                                    .text_color(Theme::text_primary())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_properties_modal();
                                        cx.notify();
                                    }))
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id("prop-apply")
                                    .px(px(14.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .bg(if is_dirty {
                                        Theme::bg_selected()
                                    } else {
                                        Theme::bg_content()
                                    })
                                    .border_1()
                                    .border_color(Theme::border())
                                    .text_xs()
                                    .text_color(if is_dirty {
                                        Theme::text_primary()
                                    } else {
                                        Theme::text_disabled()
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if is_dirty {
                                            this.apply_properties_modal(false);
                                            cx.notify();
                                        }
                                    }))
                                    .child("Apply"),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for RfeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_archive_banner = matches!(
            self.tab().location,
            TabLocation::Archive { .. } | TabLocation::Portable { .. }
        );
        let show_search_bar = !self.tab().filter_query.trim().is_empty();
        let show_action_input = matches!(
            self.input_mode,
            InputMode::NewFolder | InputMode::NewFile | InputMode::Rename
        );
        let show_split = self.split_view;
        let show_details = self.show_details;
        let show_context_menu = self.context_menu.is_some();
        let show_transfer = self.archive_job.is_some() || self.active_transfer.is_some();
        let show_quick_look = self.quick_look_open;
        let show_bulk_rename = self.bulk_rename.is_some();
        let show_properties = self.properties_modal.is_some();

        let mut root = div()
            .id("rfe-root")
            .relative()
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus_handle.focus(window, cx);
                    if this.context_menu.is_some() {
                        this.context_menu = None;
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(Self::handle_key_down))
            .flex()
            .flex_col()
            .size_full()
            .px(px(10.0))
            .pt(px(10.0))
            .pb(px(6.0))
            .gap(px(8.0))
            .bg(Theme::bg_canvas())
            .text_color(Theme::text_primary())
            .child(self.render_tab_bar(cx))
            .child(self.render_nav_bar(cx));

        if show_archive_banner {
            root = root.child(self.render_archive_banner(cx));
        }
        if show_search_bar {
            root = root.child(self.render_search_status_bar(cx));
        }
        if show_action_input {
            root = root.child(self.render_action_input_bar(cx));
        }

        let mut content_card = div()
            .flex()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .rounded(px(14.0))
            .bg(Theme::bg_card())
            .border_1()
            .border_color(Theme::border())
            .overflow_hidden()
            .child(self.render_content_area(cx));

        if show_split {
            content_card = content_card.child(self.render_secondary_pane(cx));
        }

        let mut body_row = div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .gap(px(8.0))
            .child(self.render_sidebar(cx))
            .child(content_card);

        if show_details {
            body_row = body_row.child(self.render_details_pane(cx));
        }

        root = root
            .child(body_row)
            .child(self.render_status_bar(cx));

        if show_context_menu {
            root = root.child(self.render_context_menu(window, cx));
        }
        if show_transfer {
            root = root.child(self.render_transfer_overlay(cx));
        }
        if show_quick_look {
            root = root.child(self.render_quick_look_modal(cx));
        }
        if show_bulk_rename {
            root = root.child(self.render_bulk_rename_modal(cx));
        }
        if show_properties {
            root = root.child(self.render_properties_modal(cx));
        }

        root
    }
}
