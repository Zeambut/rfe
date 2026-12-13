use gpui::{Rgba, rgb};

pub struct Theme;

impl Theme {
    // RFE Signature Palette - Deep Obsidian Canvas + Matte Graphite Bento Cards + Rust-Terracotta Accent
    pub fn bg_canvas() -> Rgba { rgb(0x0b0c0e) }
    pub fn bg_card() -> Rgba { rgb(0x131418) }
    pub fn bg_tile() -> Rgba { rgb(0x181a20) }
    pub fn bg_active_tab() -> Rgba { rgb(0x1f222a) }
    pub fn bg_toolbar() -> Rgba { rgb(0x17191f) }
    pub fn bg_commandbar() -> Rgba { rgb(0x131418) }
    pub fn bg_sidebar() -> Rgba { rgb(0x131418) }
    pub fn bg_content() -> Rgba { rgb(0x131418) }
    pub fn bg_details() -> Rgba { rgb(0x17191f) }
    pub fn bg_statusbar() -> Rgba { rgb(0x0b0c0e) }

    // Interactive surfaces
    pub fn bg_address() -> Rgba { rgb(0x131418) }
    pub fn bg_hover() -> Rgba { rgb(0x21242d) }
    pub fn bg_hover_subtle() -> Rgba { rgb(0x1b1d24) }
    pub fn bg_selected() -> Rgba { rgb(0x252935) }
    pub fn bg_input() -> Rgba { rgb(0x0e0f13) }

    // Hairline borders
    pub fn border() -> Rgba { rgb(0x232630) }
    pub fn border_subtle() -> Rgba { rgb(0x1b1d25) }
    pub fn accent() -> Rgba { rgb(0xe08a58) } // Signature Rust-Terracotta accent

    // Text hierarchy
    pub fn text_primary() -> Rgba { rgb(0xeceef2) }
    pub fn text_secondary() -> Rgba { rgb(0x9ca2b2) }
    pub fn text_muted() -> Rgba { rgb(0x5c6272) }
    pub fn text_disabled() -> Rgba { rgb(0x3e424e) }
    pub fn text_on_accent() -> Rgba { rgb(0x110d0a) }

    // Icons & semantic accents
    pub fn folder() -> Rgba { rgb(0xdba85c) }
    pub fn folder_hidden() -> Rgba { rgb(0x7c653f) }
    pub fn icon_default() -> Rgba { rgb(0xb8becd) }
    pub fn icon_muted() -> Rgba { rgb(0x525766) }
    pub fn success() -> Rgba { rgb(0x5ec288) }
    pub fn danger() -> Rgba { rgb(0xe36b73) }
}
