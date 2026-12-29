# 📚 CBZ Editor

A fast, native desktop **CBZ archive editor** written in Rust (`eframe` / `egui` + `wgpu`).  
Open a folder full of `.cbz` files, browse all inner page thumbnails on one smooth virtualized grid, and add, remove, reorder, or move pages across archives while keeping sequential page numbering intact.

---

## ✨ Features

- 🗂️ **Global Multi-CBZ Grid & Scroll-to-Chapter Sidebar** — Open a directory containing multiple `.cbz` archives to view every archive's pages in a single unified scrollable grid. Clicking any chapter in the sidebar smoothly scrolls straight to it on the global grid so you can always drag pages between chapters.
- ⚡ **Efficient Lazy Loading** — Opening a folder reads only each ZIP central directory (zero upfront decompression). Thumbnails are decoded on background worker threads only for visible rows and managed by a bounded LRU GPU texture cache so large libraries stay fast and light on RAM.
- 🖱️ **Right-Click Page Management** — Right-click any thumbnail to:
  - Insert new image(s) **before** or **after** that page
  - **Replace** the page with another image
  - **Move Left / Move Right**
  - **Preview Full Size** (or double-click any thumbnail)
  - **Find Similar Images…** to locate visually similar/duplicate pages across all CBZs
  - **Remove Page** (or remove all selected pages at once)
- 🔍 **Find Similar Images Pane** — Perceptual hashing (`dHash` + quadrant RGB) scans your entire library in the background and opens a side pane with all matching pages pre-selected. Adjust the tolerance slider, uncheck any pages you want to keep, jump to any match, select them in the grid, or bulk-delete them in one click.
- 🔀 **Drag & Drop Across CBZs** — Drag a single thumbnail—or a multi-selection of thumbnails—to reorder pages within an archive or move them directly into another `.cbz` archive at any exact position, with a live insertion indicator and viewport edge auto-scroll.
- ✅ **Multi-Selection & Bulk Actions** — Use `Ctrl + Click` to toggle individual pages, `Shift + Click` to select a continuous range (even across archive boundaries), `Ctrl + A` to select all, and `Delete` (or the toolbar / context menu) to bulk-delete.
- 🔢 **Lossless Atomic Saves & Sequential Numbering** — Existing image bytes are never re-encoded. Saving writes to a temporary file and atomically replaces the archive, renumbering pages sequentially (`001.jpg`, `002.png`, …, automatically expanding to 4+ digits for 1,000+ pages), preserving metadata files, and automatically updating `<PageCount>` inside `ComicInfo.xml` when present. Saving a CBZ with 0 images automatically deletes the empty `.cbz` file.
- 🖤 **OLED True Black Theme & Smooth Scrolling** — Powered by `wgpu` with an **OLED Black** (`#000000`) default theme (plus a **Dark Gray** toggle in the toolbar) and frame-rate-independent smooth wheel scrolling.
- 📥 **External Drag & Drop** — Drop a folder, a `.cbz` file, or image files straight from your file manager onto the window.

---

## ⌨️ Controls & Shortcuts

| Action | Shortcut / Gesture |
| --- | --- |
| Select single page | `Click` |
| Toggle page in selection | `Ctrl + Click` |
| Select continuous range | `Shift + Click` |
| Select all pages | `Ctrl + A` |
| Clear selection / close preview | `Esc` |
| Move page(s) within or across CBZs | `Drag & Drop` thumbnail(s) |
| Context menu (insert, replace, remove…) | `Right-Click` thumbnail |
| Full-size page preview | `Double-Click` thumbnail (`Left`/`Right` to step) |
| Delete selected page(s) | `Delete` |
| Save changes (`Save` / `Save All`) | `Ctrl + S` |
| Zoom thumbnails | `Ctrl + Mouse Wheel` or toolbar slider |
| Previous / Next CBZ view | `Alt + Left` / `Alt + Right` |
| Fast keyboard scroll | `PageUp`, `PageDown`, `Home`, `End` |

---

## 🛠️ Building from Source

### Prerequisites (All Platforms)
Install the Rust toolchain (Rust 1.80+ recommended) via [rustup.rs](https://rustup.rs/):

```bash
rustc --version
cargo --version
```

---

### 🪟 Windows

1. Install **Visual Studio Build Tools** with the **Desktop development with C++** workload (required by Rust's MSVC toolchain).
2. Clone and build:
   ```powershell
   git clone https://github.com/joaocastilho/cbz-editor.git
   cd cbz-editor
   cargo build --release
   ```
3. Run the app:
   ```powershell
   .\target\release\cbz-editor.exe
   # Or open a folder directly:
   .\target\release\cbz-editor.exe "C:\path\to\your\cbz-folder"
   ```

---

### 🍎 macOS

1. Install Xcode Command Line Tools:
   ```bash
   xcode-select --install
   ```
2. Clone and build:
   ```bash
   git clone https://github.com/joaocastilho/cbz-editor.git
   cd cbz-editor
   cargo build --release
   ```
3. Run the app:
   ```bash
   ./target/release/cbz-editor
   # Or open a folder directly:
   ./target/release/cbz-editor "/path/to/your/cbz-folder"
   ```

---

### 🐧 Linux

Install the system development libraries needed for windowing, GPU rendering (`wgpu`/Vulkan), and native file dialogs (`rfd`/GTK3):

- **Ubuntu / Debian**:
  ```bash
  sudo apt update
  sudo apt install build-essential pkg-config libgtk-3-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libssl-dev libwayland-dev
  ```
- **Fedora**:
  ```bash
  sudo dnf install gcc pkg-config gtk3-devel libxcb-devel libxkbcommon-devel wayland-devel openssl-devel
  ```
- **Arch Linux**:
  ```bash
  sudo pacman -S base-devel pkgconf gtk3 libxcb libxkbcommon wayland openssl
  ```

Then clone, build, and run:
```bash
git clone https://github.com/joaocastilho/cbz-editor.git
cd cbz-editor
cargo build --release
./target/release/cbz-editor "/path/to/your/cbz-folder"
```

---

## 🧪 Running Tests

```bash
cargo test
```

---

## 🖼️ Supported Image Formats

`JPG` / `JPEG` · `PNG` · `WebP` · `GIF` · `BMP` · `TIFF`
