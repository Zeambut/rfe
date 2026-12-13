#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clipboard_win;
mod extras;
mod fs_ops;
mod hash;
mod icons;
mod search;
mod state_store;
mod theme;
mod thumbnails;
mod transfer;
mod watcher;

use app::RfeApp;
use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1180.0), px(740.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("RFE - Rust File Explorer".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                #[cfg(windows)]
                apply_window_icon();
                cx.new(|cx| RfeApp::new(window, cx))
            },
        )
        .detach();

        cx.activate(true);
    });
}

#[cfg(windows)]
fn apply_window_icon() {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTSIZE,
        LR_SHARED, LoadImageW, SendMessageW, WM_SETICON,
    };
    use windows::core::{BOOL, PCWSTR};

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                let icons = &*(lparam.0 as *const (isize, isize));
                if icons.0 != 0 {
                    SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icons.0)));
                }
                if icons.1 != 0 {
                    SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icons.1)));
                }
            }
            BOOL(1)
        }
    }

    unsafe {
        if let Ok(hmodule) = GetModuleHandleW(None) {
            let hinst = windows::Win32::Foundation::HINSTANCE(hmodule.0);
            let res_id = PCWSTR(1 as *const u16);
            let small = LoadImageW(Some(hinst), res_id, IMAGE_ICON, 16, 16, LR_SHARED)
                .map(|h| h.0 as isize)
                .unwrap_or(0);
            let big = LoadImageW(Some(hinst), res_id, IMAGE_ICON, 48, 48, LR_DEFAULTSIZE | LR_SHARED)
                .map(|h| h.0 as isize)
                .unwrap_or(0);
            if small != 0 || big != 0 {
                let icons = (small, big);
                let _ = EnumWindows(Some(enum_cb), LPARAM(&icons as *const _ as isize));
            }
        }
    }
}
