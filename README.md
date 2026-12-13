# RFE - Rust File Explorer

A fast, ultra-lightweight GPU-accelerated File Explorer for Windows built with **Rust** and **GPUI (`0.3.0`)**.

## Screenshots

![RFE Main Window](assets/screenshots/rfe_main.png)

### Ultra-Lightweight Footprint (0.1% CPU, 1.9 MB RAM)

![RFE Resource Usage](assets/screenshots/rfe_resource_usage.png)

## Features

- **Navigation**: Back (`Alt+Left`), Forward (`Alt+Right`), Up (`Alt+Up` / `Backspace`), Refresh (`F5`), clickable Breadcrumb bar, and direct Go to Path (`Ctrl+L`).
- **Sidebar**: Quick Access folders (Home, Desktop, Documents, Downloads, Pictures, Music, Videos) + automatic Windows drive detection (`C:\`, `D:\`, etc.).
- **Views & Sorting**: Toggle between **List View** and **Grid View**, sort by Name / Modified / Type / Size (folders always listed first), toggle Hidden files (`Ctrl+H`), and instant live folder filtering (`Ctrl+F`).
- **File Operations**:
  - Open folders or launch files with the OS default app (double-click or `Enter`)
  - Create new folder (`Ctrl+N`) or new file
  - Rename selected item (`F2`)
  - Copy (`Ctrl+C`), Cut (`Ctrl+X`), Paste (`Ctrl+V`) including recursive directory copy/move
  - Safe Delete to Recycle Bin (`Delete`)
  - Open PowerShell directly in the current directory
- **Inspector Panel**: Shows item metadata and live text preview for source code / text files.

## Prerequisites (Windows)

- **Rust** (`stable-x86_64-pc-windows-msvc`)
- Either **Visual Studio Build Tools** (*Desktop development with C++*) **OR** **`cargo-xwin` + LLVM** (`clang`, `lld-link`, `llvm-rc`).

This project includes `tools/fxc_shim.c` + `tools/fxc-shim.exe` and `.cargo/config.toml` so GPUI `0.3.0`'s D3D11 shaders compile cleanly via `d3dcompiler_47.dll` without needing Windows SDK `fxc.exe`.

## Build & Run

Using `cargo-xwin` (dev build):

```powershell
cargo xwin build --target x86_64-pc-windows-msvc
.\target\x86_64-pc-windows-msvc\debug\rfe.exe
```

Optimized release-grade build (`fast` profile):

```powershell
cargo xwin build --target x86_64-pc-windows-msvc --profile fast
.\target\x86_64-pc-windows-msvc\fast\rfe.exe
```

## License

This project is licensed under the [MIT License](LICENSE).

Third-party Rust crate licenses and attribution notices are included in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
