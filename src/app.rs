use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Stroke, Vec2,
};

use crate::cbz::{
    is_cbz_path, list_cbz_files, move_pages_between_archives, numbered_filename, CbzArchive,
    SaveOutcome,
};
use crate::similarity::SimilarityScanner;
use crate::thumbnails::{decode_full_image, ThumbEntry, ThumbnailManager};

#[derive(Clone, Copy)]
struct ThemePalette {
    bg_base: Color32,
    bg_panel: Color32,
    bg_section_header: Color32,
    bg_card: Color32,
    bg_card_hover: Color32,
    bg_card_selected: Color32,
    bg_add_card: Color32,
    bg_thumb_well: Color32,
    border_subtle: Color32,
    text_primary: Color32,
    text_muted: Color32,
}

impl ThemePalette {
    const fn oled_black() -> Self {
        Self {
            bg_base: Color32::BLACK,
            bg_panel: Color32::BLACK,
            bg_section_header: Color32::from_rgb(10, 11, 14),
            bg_card: Color32::from_rgb(8, 9, 12),
            bg_card_hover: Color32::from_rgb(18, 22, 30),
            bg_card_selected: Color32::from_rgb(18, 30, 52),
            bg_add_card: Color32::from_rgb(6, 7, 10),
            bg_thumb_well: Color32::BLACK,
            border_subtle: Color32::from_rgb(38, 44, 56),
            text_primary: Color32::from_rgb(240, 243, 248),
            text_muted: Color32::from_rgb(154, 164, 184),
        }
    }

    const fn dark_slate() -> Self {
        Self {
            bg_base: Color32::from_rgb(18, 20, 25),
            bg_panel: Color32::from_rgb(24, 27, 34),
            bg_section_header: Color32::from_rgb(27, 31, 40),
            bg_card: Color32::from_rgb(31, 36, 46),
            bg_card_hover: Color32::from_rgb(39, 46, 60),
            bg_card_selected: Color32::from_rgb(40, 52, 74),
            bg_add_card: Color32::from_rgb(24, 28, 36),
            bg_thumb_well: Color32::from_rgb(16, 18, 23),
            border_subtle: Color32::from_rgb(48, 54, 68),
            text_primary: Color32::from_rgb(236, 239, 244),
            text_muted: Color32::from_rgb(155, 164, 181),
        }
    }
}

const ACCENT: Color32 = Color32::from_rgb(79, 140, 255);
const ACCENT_HOVER: Color32 = Color32::from_rgb(103, 157, 255);
const SUCCESS: Color32 = Color32::from_rgb(63, 185, 80);
const WARNING: Color32 = Color32::from_rgb(227, 179, 65);
const DANGER: Color32 = Color32::from_rgb(248, 81, 73);

const SCROLL_SPEED_MULTIPLIER: f32 = 2.6;
const SCROLL_EASE_RATE: f32 = 20.0;

fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

struct SimilarPanelState {
    ref_page_id: u64,
    max_hamming: u32,
    excluded_ids: HashSet<u64>,
}

#[derive(Clone)]
enum PendingAction {
    OpenFolder(PathBuf),
    RevertArchive(usize),
    RevertAll,
}

enum StatusKind {
    Info,
    Success,
    Error,
}

struct StatusMessage {
    text: String,
    kind: StatusKind,
    created_at: Instant,
}

struct PreviewState {
    cbz_idx: usize,
    page_idx: usize,
    page_id: u64,
    texture: Option<egui::TextureHandle>,
    original_size: Option<(u32, u32)>,
    error: Option<String>,
}

#[derive(Clone, Copy)]
struct DropTarget {
    cbz_idx: usize,
    insert_idx: usize,
    bar_rect: Option<egui::Rect>,
}

enum GridAction {
    ClickPage {
        cbz_idx: usize,
        page_idx: usize,
        ctrl: bool,
        shift: bool,
    },
    StartDrag(usize, usize),
    Preview(usize, usize),
    FindSimilar(usize, usize),
    InsertBefore(usize, usize),
    InsertAfter(usize, usize),
    Replace(usize, usize),
    MoveLeft(usize, usize),
    MoveRight(usize, usize),
    Remove(usize, usize),
    RemoveSelected,
    AppendEnd(usize),
    SaveArchive(usize),
    RevertArchive(usize),
}

enum VirtualRow {
    SectionHeader {
        cbz_idx: usize,
        height: f32,
    },
    ThumbRow {
        cbz_idx: usize,
        start_item: usize,
        end_item: usize,
        height: f32,
    },
    SectionGap {
        height: f32,
    },
}

pub struct CbzEditorApp {
    folder: Option<PathBuf>,
    archives: Vec<CbzArchive>,
    search_query: String,

    selected: BTreeSet<(usize, usize)>,
    selection_anchor: Option<(usize, usize)>,
    drag_pages: Option<Vec<(usize, usize)>>,
    thumb_width: f32,
    oled_black: bool,

    scroll_y: f32,
    scroll_target_y: f32,
    scroll_max_y: f32,
    section_offsets: HashMap<usize, f32>,
    active_cbz_idx: Option<usize>,
    pending_scroll_to_cbz: Option<usize>,

    thumbs: ThumbnailManager,
    similarity: SimilarityScanner,
    similar_panel: Option<SimilarPanelState>,
    preview: Option<PreviewState>,
    pending_action: Option<PendingAction>,
    status: Option<StatusMessage>,
}

impl CbzEditorApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_path: Option<PathBuf>) -> Self {
        let oled_black = true;
        configure_visuals(&cc.egui_ctx, ThemePalette::oled_black());

        let mut app = Self {
            folder: None,
            archives: Vec::new(),
            search_query: String::new(),
            selected: BTreeSet::new(),
            selection_anchor: None,
            drag_pages: None,
            thumb_width: 185.0,
            oled_black,
            scroll_y: 0.0,
            scroll_target_y: 0.0,
            scroll_max_y: 0.0,
            section_offsets: HashMap::new(),
            active_cbz_idx: None,
            pending_scroll_to_cbz: None,
            thumbs: ThumbnailManager::new(cc.egui_ctx.clone()),
            similarity: SimilarityScanner::new(),
            similar_panel: None,
            preview: None,
            pending_action: None,
            status: None,
        };

        if let Some(path) = initial_path {
            if path.is_dir() {
                app.load_folder(path, None);
            } else if is_cbz_path(&path) {
                if let Some(parent) = path.parent() {
                    app.load_folder(parent.to_path_buf(), Some(path.clone()));
                }
            }
        }

        app
    }

    fn palette(&self) -> ThemePalette {
        if self.oled_black {
            ThemePalette::oled_black()
        } else {
            ThemePalette::dark_slate()
        }
    }

    fn reset_scroll(&mut self) {
        self.scroll_y = 0.0;
        self.scroll_target_y = 0.0;
    }

    fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Some(StatusMessage {
            text: text.into(),
            kind,
            created_at: Instant::now(),
        });
    }

    fn dirty_count(&self) -> usize {
        self.archives.iter().filter(|a| a.dirty).count()
    }

    fn total_page_count(&self) -> usize {
        self.archives.iter().map(|a| a.page_count()).sum()
    }

    fn load_folder(&mut self, folder: PathBuf, focus_cbz: Option<PathBuf>) {
        match list_cbz_files(&folder) {
            Ok(files) => {
                let mut archives = Vec::with_capacity(files.len());
                let mut failed = 0usize;
                for path in files {
                    match CbzArchive::open_index(&path) {
                        Ok(archive) => archives.push(archive),
                        Err(_) => failed += 1,
                    }
                }

                self.thumbs.clear();
                self.similarity.clear();
                self.similar_panel = None;
                self.preview = None;
                self.selected.clear();
                self.selection_anchor = None;
                self.drag_pages = None;
                self.search_query.clear();
                self.section_offsets.clear();
                self.active_cbz_idx = None;
                self.reset_scroll();
                self.folder = Some(folder.clone());
                self.archives = archives;

                if let Some(target_path) = focus_cbz {
                    self.pending_scroll_to_cbz =
                        self.archives.iter().position(|a| a.path == target_path);
                } else {
                    self.pending_scroll_to_cbz = None;
                }

                let total_cbzs = self.archives.len();
                let total_pages = self.total_page_count();
                if total_cbzs == 0 {
                    self.set_status(
                        format!("No .cbz files found in {}", folder.display()),
                        StatusKind::Info,
                    );
                } else if failed > 0 {
                    self.set_status(
                        format!(
                            "Indexed {} CBZs ({} pages total); {} archive(s) could not be read",
                            total_cbzs, total_pages, failed
                        ),
                        StatusKind::Info,
                    );
                } else {
                    self.set_status(
                        format!(
                            "Indexed {} CBZ{} ({} pages total) — loading visible thumbnails on demand",
                            total_cbzs,
                            if total_cbzs == 1 { "" } else { "s" },
                            total_pages
                        ),
                        StatusKind::Info,
                    );
                }
            }
            Err(err) => {
                self.set_status(err, StatusKind::Error);
            }
        }
    }

    fn request_open_folder(&mut self, folder: PathBuf) {
        if self.dirty_count() > 0 {
            self.pending_action = Some(PendingAction::OpenFolder(folder));
        } else {
            self.load_folder(folder, None);
        }
    }

    fn save_archive(&mut self, cbz_idx: usize) -> bool {
        let Some(archive) = self.archives.get_mut(cbz_idx) else {
            return false;
        };
        if !archive.dirty {
            return true;
        }
        let name = archive.file_name().to_string();
        let result = self.thumbs.with_io_pause(|| archive.save());
        match result {
            Ok(SaveOutcome::Saved) => {
                let count = self.archives[cbz_idx].page_count();
                self.set_status(
                    format!("Saved {} ({} sequentially numbered pages)", name, count),
                    StatusKind::Success,
                );
                true
            }
            Ok(SaveOutcome::DeletedEmpty) => {
                self.remove_archive_from_state(cbz_idx);
                self.set_status(
                    format!("Deleted empty archive '{}'", name),
                    StatusKind::Success,
                );
                true
            }
            Err(err) => {
                self.set_status(err, StatusKind::Error);
                false
            }
        }
    }

    fn save_all_dirty(&mut self) -> bool {
        let dirty_indices: Vec<usize> = self
            .archives
            .iter()
            .enumerate()
            .filter_map(|(i, a)| if a.dirty { Some(i) } else { None })
            .collect();

        if dirty_indices.is_empty() {
            return true;
        }

        let mut saved = 0usize;
        let mut deleted_indices = Vec::new();
        for idx in dirty_indices {
            if let Some(archive) = self.archives.get_mut(idx) {
                let res = self.thumbs.with_io_pause(|| archive.save());
                match res {
                    Ok(SaveOutcome::Saved) => saved += 1,
                    Ok(SaveOutcome::DeletedEmpty) => deleted_indices.push(idx),
                    Err(err) => {
                        // Clean up any already-deleted archives before returning.
                        for d in deleted_indices.into_iter().rev() {
                            self.remove_archive_from_state(d);
                        }
                        self.set_status(err, StatusKind::Error);
                        return false;
                    }
                }
            }
        }

        let deleted_count = deleted_indices.len();
        for d in deleted_indices.into_iter().rev() {
            self.remove_archive_from_state(d);
        }

        let msg = match (saved, deleted_count) {
            (s, 0) => format!(
                "Saved {} CBZ archive{} with sequential page numbering",
                s,
                if s == 1 { "" } else { "s" }
            ),
            (0, d) => format!(
                "Deleted {} empty CBZ archive{}",
                d,
                if d == 1 { "" } else { "s" }
            ),
            (s, d) => format!(
                "Saved {} CBZ archive{}, deleted {} empty archive{}",
                s,
                if s == 1 { "" } else { "s" },
                d,
                if d == 1 { "" } else { "s" }
            ),
        };
        self.set_status(msg, StatusKind::Success);
        true
    }

    fn remove_archive_from_state(&mut self, cbz_idx: usize) {
        if cbz_idx >= self.archives.len() {
            return;
        }
        let removed = self.archives.remove(cbz_idx);
        for p in &removed.pages {
            self.thumbs.remove(p.id);
            self.similarity.remove_page(p.id);
        }
        self.selected.clear();
        self.selection_anchor = None;
        self.drag_pages = None;
        self.preview = None;
        self.section_offsets.clear();
        if self.active_cbz_idx == Some(cbz_idx) {
            self.active_cbz_idx = None;
        }
    }

    fn revert_archive(&mut self, cbz_idx: usize) {
        let Some(path) = self.archives.get(cbz_idx).map(|a| a.path.clone()) else {
            return;
        };
        // Remove cached thumbnails for old pages of this archive.
        if let Some(old) = self.archives.get(cbz_idx) {
            for p in &old.pages {
                self.thumbs.remove(p.id);
            }
        }
        match CbzArchive::open_index(&path) {
            Ok(reloaded) => {
                let name = reloaded.file_name().to_string();
                self.archives[cbz_idx] = reloaded;
                self.selected.retain(|&(c, _)| c != cbz_idx);
                if self.selection_anchor.map(|(c, _)| c) == Some(cbz_idx) {
                    self.selection_anchor = None;
                }
                self.drag_pages = None;
                if self.preview.as_ref().map(|p| p.cbz_idx) == Some(cbz_idx) {
                    self.preview = None;
                }
                self.set_status(format!("Reverted '{}'", name), StatusKind::Info);
            }
            Err(err) => self.set_status(err, StatusKind::Error),
        }
    }

    fn revert_all_dirty(&mut self) {
        let dirty_indices: Vec<usize> = self
            .archives
            .iter()
            .enumerate()
            .filter_map(|(i, a)| if a.dirty { Some(i) } else { None })
            .collect();
        for idx in dirty_indices {
            self.revert_archive(idx);
        }
        self.set_status("Reverted all unsaved CBZ archives", StatusKind::Info);
    }

    fn scroll_to_cbz(&mut self, cbz_idx: usize) {
        if let Some(&y) = self.section_offsets.get(&cbz_idx) {
            self.scroll_target_y = y.clamp(0.0, self.scroll_max_y);
            self.active_cbz_idx = Some(cbz_idx);
        } else {
            self.pending_scroll_to_cbz = Some(cbz_idx);
        }
    }

    fn navigate_cbz(&mut self, delta: isize) {
        let visible = self.filtered_archive_indices();
        if visible.is_empty() {
            return;
        }
        let current_pos = self
            .active_cbz_idx
            .and_then(|idx| visible.iter().position(|&v| v == idx))
            .unwrap_or(0);
        let next_pos = (current_pos as isize + delta).clamp(0, visible.len() as isize - 1) as usize;
        self.scroll_to_cbz(visible[next_pos]);
    }

    fn start_find_similar(&mut self, ctx: &egui::Context, cbz_idx: usize, page_idx: usize) {
        let Some(page_id) = self
            .archives
            .get(cbz_idx)
            .and_then(|a| a.pages.get(page_idx))
            .map(|p| p.id)
        else {
            return;
        };

        self.similar_panel = Some(SimilarPanelState {
            ref_page_id: page_id,
            max_hamming: 8,
            excluded_ids: HashSet::new(),
        });

        // Queue all pages across all archives for perceptual hashing (already-hashed pages are skipped).
        let mut items = Vec::with_capacity(self.total_page_count());
        // Put the reference page first so its fingerprint is ready immediately.
        if let Some(ref_page) = self.archives[cbz_idx].pages.get(page_idx) {
            items.push((ref_page.id, ref_page.source.clone()));
        }
        for archive in &self.archives {
            for page in &archive.pages {
                if page.id != page_id {
                    items.push((page.id, page.source.clone()));
                }
            }
        }
        self.similarity.start_scan(ctx.clone(), items);
        self.set_status("Scanning library for similar images...", StatusKind::Info);
    }

    fn find_page_by_id(&self, page_id: u64) -> Option<(usize, usize)> {
        for (c, archive) in self.archives.iter().enumerate() {
            for (p, page) in archive.pages.iter().enumerate() {
                if page.id == page_id {
                    return Some((c, p));
                }
            }
        }
        None
    }

    fn remove_pages_by_coords(&mut self, mut targets: Vec<(usize, usize)>) {
        if targets.is_empty() {
            return;
        }
        targets.sort_unstable();
        targets.dedup();

        let mut touched_cbzs: BTreeSet<usize> = BTreeSet::new();
        let mut removed_count = 0usize;

        for (cbz_idx, page_idx) in targets.into_iter().rev() {
            if let Some(archive) = self.archives.get_mut(cbz_idx) {
                if let Some(id) = archive.pages.get(page_idx).map(|p| p.id) {
                    if archive.remove_page(page_idx) {
                        self.thumbs.remove(id);
                        self.similarity.remove_page(id);
                        touched_cbzs.insert(cbz_idx);
                        removed_count += 1;
                    }
                }
            }
        }

        self.selected.clear();
        self.selection_anchor = None;
        self.drag_pages = None;

        if removed_count > 0 {
            let cbz_count = touched_cbzs.len();
            self.set_status(
                format!(
                    "Removed {} page{} across {} CBZ{} (unsaved)",
                    removed_count,
                    if removed_count == 1 { "" } else { "s" },
                    cbz_count,
                    if cbz_count == 1 { "" } else { "s" }
                ),
                StatusKind::Info,
            );
        }
    }

    fn pick_folder_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Select folder containing CBZ files");
        if let Some(dir) = &self.folder {
            dialog = dialog.set_directory(dir);
        }
        if let Some(folder) = dialog.pick_folder() {
            self.request_open_folder(folder);
        }
    }

    fn pick_cbz_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open CBZ file")
            .add_filter("CBZ Archives", &["cbz"]);
        if let Some(dir) = &self.folder {
            dialog = dialog.set_directory(dir);
        }
        if let Some(file) = dialog.pick_file() {
            if let Some(parent) = file.parent() {
                if self.dirty_count() > 0 && self.folder.as_deref() != Some(parent) {
                    self.pending_action = Some(PendingAction::OpenFolder(parent.to_path_buf()));
                } else {
                    self.load_folder(parent.to_path_buf(), Some(file));
                }
            }
        }
    }

    fn pick_images_dialog(&self, title: &str, multi: bool) -> Option<Vec<PathBuf>> {
        let mut dialog = rfd::FileDialog::new().set_title(title).add_filter(
            "Image files",
            &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff"],
        );
        if let Some(dir) = &self.folder {
            dialog = dialog.set_directory(dir);
        }
        if multi {
            dialog.pick_files()
        } else {
            dialog.pick_file().map(|p| vec![p])
        }
    }

    fn insert_images_at(&mut self, cbz_idx: usize, page_idx: usize, files: &[PathBuf]) {
        let Some(archive) = self.archives.get_mut(cbz_idx) else {
            return;
        };
        match archive.insert_image_files(page_idx, files) {
            Ok(added) if added > 0 => {
                let total = archive.page_count();
                let name = archive.file_name().to_string();
                self.selected.clear();
                let sel_idx = page_idx.min(total.saturating_sub(1));
                self.selected.insert((cbz_idx, sel_idx));
                self.selection_anchor = Some((cbz_idx, sel_idx));
                self.set_status(
                    format!(
                        "Inserted {} image{} into '{}' at page {} (total: {} pages — unsaved)",
                        added,
                        if added == 1 { "" } else { "s" },
                        name,
                        page_idx + 1,
                        total
                    ),
                    StatusKind::Info,
                );
            }
            Ok(_) => {}
            Err(err) => self.set_status(err, StatusKind::Error),
        }
    }

    fn replace_page_at(&mut self, cbz_idx: usize, page_idx: usize, file: &Path) {
        let Some(archive) = self.archives.get_mut(cbz_idx) else {
            return;
        };
        let old_id = archive.pages.get(page_idx).map(|p| p.id);
        match archive.replace_page(page_idx, file) {
            Ok(()) => {
                let name = archive.file_name().to_string();
                if let Some(id) = old_id {
                    self.thumbs.remove(id);
                }
                self.selected.clear();
                self.selected.insert((cbz_idx, page_idx));
                self.selection_anchor = Some((cbz_idx, page_idx));
                self.set_status(
                    format!("Replaced page {} in '{}' (unsaved)", page_idx + 1, name),
                    StatusKind::Info,
                );
            }
            Err(err) => self.set_status(err, StatusKind::Error),
        }
    }

    fn remove_page_at(&mut self, cbz_idx: usize, page_idx: usize) {
        let Some(archive) = self.archives.get_mut(cbz_idx) else {
            return;
        };
        let removed_id = archive.pages.get(page_idx).map(|p| p.id);
        if archive.remove_page(page_idx) {
            let name = archive.file_name().to_string();
            let total = archive.page_count();
            if let Some(id) = removed_id {
                self.thumbs.remove(id);
            }
            self.selected.clear();
            if total > 0 {
                let next_idx = page_idx.min(total - 1);
                self.selected.insert((cbz_idx, next_idx));
                self.selection_anchor = Some((cbz_idx, next_idx));
            } else {
                self.selection_anchor = None;
            }
            self.set_status(
                format!(
                    "Removed page {} from '{}' ({} pages remaining — unsaved)",
                    page_idx + 1,
                    name,
                    total
                ),
                StatusKind::Info,
            );
        }
    }

    fn remove_selected_pages(&mut self) {
        let targets: Vec<(usize, usize)> = self.selected.iter().copied().collect();
        self.remove_pages_by_coords(targets);
    }

    fn move_pages_to(&mut self, sources: &[(usize, usize)], target_cbz: usize, target_index: usize) {
        match move_pages_between_archives(&mut self.archives, sources, target_cbz, target_index) {
            Ok(new_positions) => {
                if new_positions.is_empty() {
                    return;
                }
                let moved_count = new_positions.len();
                let target_name = self
                    .archives
                    .get(target_cbz)
                    .map(|a| a.file_name().to_string())
                    .unwrap_or_default();
                let first_pos = new_positions[0].1 + 1;

                self.selected.clear();
                for pos in &new_positions {
                    self.selected.insert(*pos);
                }
                self.selection_anchor = new_positions.first().copied();

                self.set_status(
                    format!(
                        "Moved {} page{} to '{}' at position {} (unsaved)",
                        moved_count,
                        if moved_count == 1 { "" } else { "s" },
                        target_name,
                        first_pos
                    ),
                    StatusKind::Info,
                );
            }
            Err(err) => self.set_status(err, StatusKind::Error),
        }
    }

    fn handle_page_click(
        &mut self,
        displayed_indices: &[usize],
        cbz_idx: usize,
        page_idx: usize,
        ctrl: bool,
        shift: bool,
    ) {
        let clicked = (cbz_idx, page_idx);
        if shift {
            let anchor = self.selection_anchor.unwrap_or(clicked);
            if !ctrl {
                self.selected.clear();
            }
            let mut flat: Vec<(usize, usize)> = Vec::new();
            for &c in displayed_indices {
                let count = self.archives[c].page_count();
                for p in 0..count {
                    flat.push((c, p));
                }
            }
            if let (Some(a_pos), Some(b_pos)) = (
                flat.iter().position(|&x| x == anchor),
                flat.iter().position(|&x| x == clicked),
            ) {
                let (lo, hi) = if a_pos <= b_pos {
                    (a_pos, b_pos)
                } else {
                    (b_pos, a_pos)
                };
                for &item in &flat[lo..=hi] {
                    self.selected.insert(item);
                }
            } else {
                self.selected.insert(clicked);
            }
        } else if ctrl {
            if !self.selected.remove(&clicked) {
                self.selected.insert(clicked);
            }
            self.selection_anchor = Some(clicked);
        } else {
            self.selected.clear();
            self.selected.insert(clicked);
            self.selection_anchor = Some(clicked);
        }
    }

    fn move_page(&mut self, cbz_idx: usize, from: usize, to: usize) {
        let Some(archive) = self.archives.get_mut(cbz_idx) else {
            return;
        };
        if archive.move_page(from, to) {
            let name = archive.file_name().to_string();
            self.selected.clear();
            self.selected.insert((cbz_idx, to));
            self.selection_anchor = Some((cbz_idx, to));
            self.set_status(
                format!(
                    "Moved page {} to position {} in '{}' (unsaved)",
                    from + 1,
                    to + 1,
                    name
                ),
                StatusKind::Info,
            );
        }
    }

    fn open_preview(&mut self, ctx: &egui::Context, cbz_idx: usize, page_idx: usize) {
        let Some(archive) = self.archives.get(cbz_idx) else {
            return;
        };
        let Some(page) = archive.pages.get(page_idx) else {
            return;
        };
        let page_id = page.id;
        let outcome = page
            .read_bytes()
            .and_then(|bytes| decode_full_image(ctx, page_id, &bytes));
        match outcome {
            Ok((texture, original_size)) => {
                self.preview = Some(PreviewState {
                    cbz_idx,
                    page_idx,
                    page_id,
                    texture: Some(texture),
                    original_size: Some(original_size),
                    error: None,
                });
            }
            Err(err) => {
                self.preview = Some(PreviewState {
                    cbz_idx,
                    page_idx,
                    page_id,
                    texture: None,
                    original_size: None,
                    error: Some(err),
                });
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.wants_keyboard_input();

        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::S)) {
            if self.dirty_count() > 0 {
                self.save_all_dirty();
            }
        }

        if let Some((cbz_idx, page_idx)) = self.preview.as_ref().map(|p| (p.cbz_idx, p.page_idx)) {
            let total = self
                .archives
                .get(cbz_idx)
                .map(|a| a.page_count())
                .unwrap_or(0);
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.preview = None;
            } else if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) && page_idx > 0 {
                self.open_preview(ctx, cbz_idx, page_idx - 1);
            } else if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) && page_idx + 1 < total {
                self.open_preview(ctx, cbz_idx, page_idx + 1);
            }
            return;
        }

        if typing || self.pending_action.is_some() {
            return;
        }

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.drag_pages.is_some() {
                self.drag_pages = None;
            } else if !self.selected.is_empty() {
                self.selected.clear();
                self.selection_anchor = None;
            }
            return;
        }

        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::A)) {
            let target_cbzs: Vec<usize> = if let Some((anchor_cbz, _)) = self.selection_anchor {
                vec![anchor_cbz]
            } else if let Some(active) = self.active_cbz_idx {
                vec![active]
            } else {
                self.filtered_archive_indices()
            };
            self.selected.clear();
            for c in target_cbzs {
                if c < self.archives.len() {
                    for p in 0..self.archives[c].page_count() {
                        self.selected.insert((c, p));
                    }
                }
            }
            return;
        }

        if ctx.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft)) {
            self.navigate_cbz(-1);
        } else if ctx.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight)) {
            self.navigate_cbz(1);
        } else if ctx.input(|i| i.key_pressed(egui::Key::Delete)) {
            if !self.selected.is_empty() {
                self.remove_selected_pages();
            }
        } else if ctx.input(|i| i.key_pressed(egui::Key::PageDown)) {
            let step = (ctx.screen_rect().height() * 0.78).max(300.0);
            self.scroll_target_y = (self.scroll_target_y + step).clamp(0.0, self.scroll_max_y);
        } else if ctx.input(|i| i.key_pressed(egui::Key::PageUp)) {
            let step = (ctx.screen_rect().height() * 0.78).max(300.0);
            self.scroll_target_y = (self.scroll_target_y - step).clamp(0.0, self.scroll_max_y);
        } else if ctx.input(|i| i.key_pressed(egui::Key::Home)) {
            self.scroll_target_y = 0.0;
        } else if ctx.input(|i| i.key_pressed(egui::Key::End)) {
            self.scroll_target_y = self.scroll_max_y;
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }

        if dropped.len() == 1 && dropped[0].is_dir() {
            self.request_open_folder(dropped[0].clone());
            return;
        }
        if dropped.len() == 1 && is_cbz_path(&dropped[0]) {
            if let Some(parent) = dropped[0].parent() {
                if self.dirty_count() > 0 && self.folder.as_deref() != Some(parent) {
                    self.pending_action = Some(PendingAction::OpenFolder(parent.to_path_buf()));
                } else {
                    self.load_folder(parent.to_path_buf(), Some(dropped[0].clone()));
                }
            }
            return;
        }

        // Append dropped images to the CBZ of the currently selected page or active scrolled CBZ.
        let target_cbz = self
            .selection_anchor
            .or_else(|| self.selected.iter().next().copied())
            .map(|(c, _)| c)
            .or(self.active_cbz_idx)
            .or_else(|| if !self.archives.is_empty() { Some(0) } else { None });

        if let Some(cbz_idx) = target_cbz {
            let end = self
                .archives
                .get(cbz_idx)
                .map(|a| a.page_count())
                .unwrap_or(0);
            self.insert_images_at(cbz_idx, end, &dropped);
        } else {
            self.set_status(
                "Select a page or CBZ first to append dropped images (or right-click a page to insert)",
                StatusKind::Info,
            );
        }
    }

    fn filtered_archive_indices(&self) -> Vec<usize> {
        let query = self.search_query.trim().to_ascii_lowercase();
        self.archives
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                if query.is_empty() || a.file_name().to_ascii_lowercase().contains(&query) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect()
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        egui::SidePanel::left("cbz_sidebar")
            .resizable(true)
            .default_width(275.0)
            .min_width(215.0)
            .max_width(440.0)
            .frame(
                egui::Frame::new()
                    .fill(p.bg_panel)
                    .inner_margin(Margin::symmetric(12, 12))
                    .stroke(stroke(1.0, p.border_subtle)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("CBZ Library")
                            .size(16.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let open_btn = egui::Button::new(
                            RichText::new("Open Folder").size(12.5).color(Color32::WHITE),
                        )
                        .fill(ACCENT)
                        .corner_radius(CornerRadius::same(6));
                        if ui.add(open_btn).clicked() {
                            self.pick_folder_dialog();
                        }
                    });
                });

                ui.add_space(6.0);

                if let Some(folder) = &self.folder {
                    let folder_str = folder.display().to_string();
                    ui.horizontal(|ui| {
                        let path_w = (ui.available_width() - 68.0).max(60.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(path_w, 22.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&folder_str)
                                            .size(11.5)
                                            .color(p.text_muted),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&folder_str);
                            },
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Refresh").size(11.5).color(p.text_primary),
                                    )
                                    .fill(p.bg_card)
                                    .stroke(stroke(1.0, p.border_subtle))
                                    .corner_radius(CornerRadius::same(5)),
                                )
                                .clicked()
                            {
                                if let Some(dir) = self.folder.clone() {
                                    self.request_open_folder(dir);
                                }
                            }
                        });
                    });
                } else {
                    ui.label(
                        RichText::new("No folder selected")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                }

                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    let has_query = !self.search_query.is_empty();
                    let width = ui.available_width() - if has_query { 28.0 } else { 0.0 };
                    let edit = egui::TextEdit::singleline(&mut self.search_query)
                        .hint_text("Filter CBZ files...")
                        .desired_width(width);
                    ui.add(edit);
                    if has_query && ui.small_button("x").clicked() {
                        self.search_query.clear();
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                let visible_indices = self.filtered_archive_indices();
                let mut clicked_idx: Option<usize> = None;

                let list_height = (ui.available_height() - 26.0).max(80.0);
                egui::ScrollArea::vertical()
                    .id_salt("cbz_list_scroll")
                    .max_height(list_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;

                        for &idx in &visible_indices {
                            let archive = &self.archives[idx];
                            let file_name = archive.file_name();
                            let is_active = self.active_cbz_idx == Some(idx);
                            let page_count = archive.page_count();

                            let fill = if is_active { p.bg_card_selected } else { p.bg_card };
                            let border = if is_active {
                                stroke(1.5, ACCENT)
                            } else {
                                stroke(1.0, Color32::TRANSPARENT)
                            };

                            let row_resp = egui::Frame::new()
                                .fill(fill)
                                .stroke(border)
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let display_name = if archive.dirty {
                                            format!("* {}", file_name)
                                        } else {
                                            file_name.to_string()
                                        };
                                        let text_color = if archive.dirty {
                                            WARNING
                                        } else {
                                            p.text_primary
                                        };

                                        let badge_width = 48.0;
                                        let label_width = (ui.available_width() - badge_width).max(60.0);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(label_width, 18.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(display_name)
                                                            .size(13.0)
                                                            .color(text_color),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );

                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            egui::Frame::new()
                                                .fill(p.bg_thumb_well)
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::symmetric(6, 2))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(format!("{}p", page_count))
                                                            .size(11.0)
                                                            .color(if page_count == 0 {
                                                                DANGER
                                                            } else {
                                                                p.text_muted
                                                            }),
                                                    );
                                                });
                                        });
                                    });
                                })
                                .response
                                .interact(egui::Sense::click())
                                .on_hover_text(format!("Click to scroll to {}", file_name));

                            if row_resp.clicked() {
                                clicked_idx = Some(idx);
                            }
                        }

                        if visible_indices.is_empty() {
                            ui.add_space(16.0);
                            let msg = if self.folder.is_none() {
                                "Open a folder to browse your CBZ archives."
                            } else if self.archives.is_empty() {
                                "No .cbz files in this folder."
                            } else {
                                "No CBZ files match your filter."
                            };
                            ui.label(RichText::new(msg).size(12.5).color(p.text_muted));
                        }
                    });

                if let Some(idx) = clicked_idx {
                    self.scroll_to_cbz(idx);
                }

                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "{} of {} archive{}",
                        visible_indices.len(),
                        self.archives.len(),
                        if self.archives.len() == 1 { "" } else { "s" }
                    ))
                    .size(11.5)
                    .color(p.text_muted),
                );
            });
    }

    fn render_top_bar(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        egui::TopBottomPanel::top("top_toolbar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_panel)
                    .inner_margin(Margin::symmetric(14, 10))
                    .stroke(stroke(1.0, p.border_subtle)),
            )
            .show(ctx, |ui| {
                let visible_cbzs = self.filtered_archive_indices();
                let active_pos = self
                    .active_cbz_idx
                    .and_then(|idx| visible_cbzs.iter().position(|&v| v == idx))
                    .unwrap_or(0);
                let has_prev = !visible_cbzs.is_empty() && active_pos > 0;
                let has_next = !visible_cbzs.is_empty() && active_pos + 1 < visible_cbzs.len();
                let dirty_total = self.dirty_count();

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    if ui
                        .add_enabled(
                            has_prev,
                            egui::Button::new(RichText::new("< Prev").size(12.5))
                                .fill(p.bg_card)
                                .stroke(stroke(1.0, p.border_subtle))
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .on_hover_text("Scroll to previous CBZ (Alt+Left)")
                        .clicked()
                    {
                        self.navigate_cbz(-1);
                    }

                    if ui
                        .add_enabled(
                            has_next,
                            egui::Button::new(RichText::new("Next >").size(12.5))
                                .fill(p.bg_card)
                                .stroke(stroke(1.0, p.border_subtle))
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .on_hover_text("Scroll to next CBZ (Alt+Right)")
                        .clicked()
                    {
                        self.navigate_cbz(1);
                    }

                    ui.separator();

                    if self.archives.is_empty() {
                        ui.label(
                            RichText::new("No CBZ archives loaded")
                                .size(14.5)
                                .color(p.text_muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "All CBZs ({} archive{})",
                                self.archives.len(),
                                if self.archives.len() == 1 { "" } else { "s" }
                            ))
                            .size(15.0)
                            .strong()
                            .color(p.text_primary),
                        );
                        let total_pages = self.total_page_count();
                        egui::Frame::new()
                            .fill(p.bg_card)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} page{}",
                                        total_pages,
                                        if total_pages == 1 { "" } else { "s" }
                                    ))
                                    .size(12.0)
                                    .color(p.text_muted),
                                );
                            });

                        if dirty_total > 0 {
                            egui::Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(227, 179, 65, 35))
                                .stroke(stroke(1.0, WARNING))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!("{} unsaved", dirty_total))
                                            .size(11.5)
                                            .strong()
                                            .color(WARNING),
                                    );
                                });
                        }

                        if self.selected.len() > 1 {
                            ui.separator();
                            egui::Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(79, 140, 255, 35))
                                .stroke(stroke(1.0, ACCENT))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!("{} selected", self.selected.len()))
                                            .size(11.5)
                                            .strong()
                                            .color(ACCENT),
                                    );
                                });

                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Delete Selected")
                                            .size(12.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(DANGER)
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .on_hover_text("Delete all selected pages (Del)")
                                .clicked()
                            {
                                self.remove_selected_pages();
                            }

                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Clear").size(12.0).color(p.text_muted),
                                    )
                                    .fill(p.bg_card)
                                    .stroke(stroke(1.0, p.border_subtle))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .on_hover_text("Clear selection (Esc)")
                                .clicked()
                            {
                                self.selected.clear();
                                self.selection_anchor = None;
                            }
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let save_enabled = dirty_total > 0;
                        let save_label = if dirty_total > 1 {
                            "Save All (Ctrl+S)"
                        } else {
                            "Save (Ctrl+S)"
                        };

                        if ui
                            .add_enabled(
                                save_enabled,
                                egui::Button::new(
                                    RichText::new(save_label)
                                        .size(12.5)
                                        .strong()
                                        .color(if save_enabled {
                                            Color32::WHITE
                                        } else {
                                            p.text_muted
                                        }),
                                )
                                .fill(if save_enabled { ACCENT } else { p.bg_card })
                                .corner_radius(CornerRadius::same(6)),
                            )
                            .clicked()
                        {
                            self.save_all_dirty();
                        }

                        if ui
                            .add_enabled(
                                dirty_total > 0,
                                egui::Button::new(
                                    RichText::new(if dirty_total > 1 {
                                        "Revert All"
                                    } else {
                                        "Revert"
                                    })
                                    .size(12.5),
                                )
                                .fill(p.bg_card)
                                .stroke(stroke(1.0, p.border_subtle))
                                .corner_radius(CornerRadius::same(6)),
                            )
                            .clicked()
                        {
                            self.pending_action = Some(PendingAction::RevertAll);
                        }

                        ui.separator();

                        ui.add(
                            egui::Slider::new(&mut self.thumb_width, 130.0..=280.0)
                                .show_value(false)
                                .text(RichText::new("Zoom").size(12.0).color(p.text_muted)),
                        );

                        ui.separator();

                        let theme_label = if self.oled_black { "OLED Black" } else { "Dark Gray" };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(theme_label).size(12.0).color(p.text_primary),
                                )
                                .fill(p.bg_card)
                                .stroke(stroke(1.0, p.border_subtle))
                                .corner_radius(CornerRadius::same(6)),
                            )
                            .on_hover_text("Toggle between true-black OLED theme and dark slate theme")
                            .clicked()
                        {
                            self.oled_black = !self.oled_black;
                            let next_palette = self.palette();
                            configure_visuals(ctx, next_palette);
                        }
                    });
                });
            });
    }

    fn render_status_bar(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.bg_panel)
                    .inner_margin(Margin::symmetric(14, 6))
                    .stroke(stroke(1.0, p.border_subtle)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(status) = &self.status {
                        let color = match status.kind {
                            StatusKind::Info => p.text_muted,
                            StatusKind::Success => SUCCESS,
                            StatusKind::Error => DANGER,
                        };
                        ui.label(RichText::new(&status.text).size(12.0).color(color));
                        let _ = status.created_at;
                    } else {
                        ui.label(
                            RichText::new(
                                "Right-click any thumbnail to insert, replace, reorder, or remove pages | Double-click to preview",
                            )
                            .size(12.0)
                            .color(p.text_muted),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Cached thumbnails: {}",
                                self.thumbs.cached_count()
                            ))
                            .size(11.5)
                            .color(p.text_muted),
                        );
                    });
                });
            });
    }

    fn render_main_grid(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        let mut action: Option<GridAction> = None;
        let mut visible_ids: HashSet<u64> = HashSet::new();
        let mut drop_target: Option<DropTarget> = None;

        let is_dragging = self.drag_pages.is_some();
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let drag_set: HashSet<(usize, usize)> = self
            .drag_pages
            .as_ref()
            .map(|v| v.iter().copied().collect())
            .unwrap_or_default();

        let displayed_indices: Vec<usize> = self.filtered_archive_indices();

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.bg_base)
                    .inner_margin(Margin::symmetric(16, 14)),
            )
            .show(ctx, |ui| {
                if self.archives.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(ui.available_height() * 0.25);
                            ui.label(
                                RichText::new("CBZ Editor")
                                    .size(28.0)
                                    .strong()
                                    .color(p.text_primary),
                            );
                            ui.add_space(8.0);
                            ui.allocate_ui(Vec2::new(540.0, 48.0), |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "Select a folder with multiple CBZ archives to browse all inner page thumbnails on one fast virtualized grid, and right-click any page to add or remove images with automatic sequential numbering.",
                                            )
                                            .size(14.0)
                                            .color(p.text_muted),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                            ui.add_space(18.0);
                            ui.horizontal(|ui| {
                                let total_btn_w = 290.0;
                                let pad = ((ui.available_width() - total_btn_w) * 0.5).max(0.0);
                                ui.add_space(pad);
                                if ui
                                    .add_sized(
                                        [140.0, 38.0],
                                        egui::Button::new(
                                            RichText::new("Open Folder")
                                                .size(14.0)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(ACCENT)
                                        .corner_radius(CornerRadius::same(8)),
                                    )
                                    .clicked()
                                {
                                    self.pick_folder_dialog();
                                }
                                ui.add_space(10.0);
                                if ui
                                    .add_sized(
                                        [140.0, 38.0],
                                        egui::Button::new(
                                            RichText::new("Open CBZ File")
                                                .size(14.0)
                                                .color(p.text_primary),
                                        )
                                        .fill(p.bg_card)
                                        .stroke(stroke(1.0, p.border_subtle))
                                        .corner_radius(CornerRadius::same(8)),
                                    )
                                    .clicked()
                                {
                                    self.pick_cbz_dialog();
                                }
                            });
                        });
                    });
                    return;
                }

                let spacing = 14.0;
                let card_w = self.thumb_width;
                let thumb_h = (card_w * 1.32).round();
                let card_h = thumb_h + 46.0;
                let header_h = 40.0;
                let section_gap = 18.0;

                let avail_w = (ui.available_width() - 14.0).max(card_w);
                let cols = ((avail_w + spacing) / (card_w + spacing))
                    .floor()
                    .max(1.0) as usize;

                // Build a lightweight virtual row list with exact heights for O(1) viewport culling,
                // and record each CBZ's vertical offset for sidebar jump-to-scroll.
                let mut rows: Vec<VirtualRow> = Vec::new();
                let mut total_content_h = 0.0f32;
                self.section_offsets.clear();
                for &cbz_idx in &displayed_indices {
                    self.section_offsets.insert(cbz_idx, total_content_h);
                    let total_items = self.archives[cbz_idx].page_count() + 1;
                    let h_hdr = header_h + 10.0;
                    rows.push(VirtualRow::SectionHeader {
                        cbz_idx,
                        height: h_hdr,
                    });
                    total_content_h += h_hdr;

                    let row_count = (total_items + cols - 1) / cols;
                    for r in 0..row_count {
                        let start_item = r * cols;
                        let end_item = (start_item + cols).min(total_items);
                        let h_row = card_h + spacing;
                        rows.push(VirtualRow::ThumbRow {
                            cbz_idx,
                            start_item,
                            end_item,
                            height: h_row,
                        });
                        total_content_h += h_row;
                    }
                    rows.push(VirtualRow::SectionGap {
                        height: section_gap,
                    });
                    total_content_h += section_gap;
                }

                let grid_rect = ui.available_rect_before_wrap();
                self.scroll_max_y = (total_content_h - grid_rect.height()).max(0.0);

                if let Some(target_cbz) = self.pending_scroll_to_cbz.take() {
                    if let Some(&y) = self.section_offsets.get(&target_cbz) {
                        self.scroll_target_y = y.clamp(0.0, self.scroll_max_y);
                        self.active_cbz_idx = Some(target_cbz);
                    }
                }

                // Intercept mouse wheel over the grid for smooth, faster exponential-decay scrolling
                // (and Ctrl+Wheel to zoom thumbnails).
                let pointer_in_grid = ctx
                    .input(|i| i.pointer.hover_pos())
                    .map(|pos| grid_rect.contains(pos))
                    .unwrap_or(false);

                if pointer_in_grid && self.preview.is_none() && self.pending_action.is_none() {
                    let (wheel_y, ctrl_held) = ctx.input_mut(|i| {
                        let ctrl = i.modifiers.ctrl;
                        let dy = i.raw_scroll_delta.y;
                        if dy.abs() > 0.0 {
                            i.raw_scroll_delta.y = 0.0;
                            i.smooth_scroll_delta.y = 0.0;
                        }
                        (dy, ctrl)
                    });

                    if wheel_y.abs() > 0.0 {
                        if ctrl_held {
                            self.thumb_width =
                                (self.thumb_width + wheel_y * 0.25).clamp(130.0, 280.0);
                        } else {
                            self.scroll_target_y = (self.scroll_target_y
                                - wheel_y * SCROLL_SPEED_MULTIPLIER)
                                .clamp(0.0, self.scroll_max_y);
                        }
                    }
                }

                self.scroll_target_y = self.scroll_target_y.clamp(0.0, self.scroll_max_y);
                let dt = ctx.input(|i| i.stable_dt).clamp(0.001, 0.05);

                // Auto-scroll when dragging pages near the top or bottom edge of the grid.
                if is_dragging {
                    if let Some(pos) = pointer_pos {
                        let edge_zone = 68.0;
                        if pos.y < grid_rect.min.y + edge_zone && pos.y >= grid_rect.min.y - 40.0 {
                            let factor = ((grid_rect.min.y + edge_zone - pos.y) / edge_zone).clamp(0.0, 1.0);
                            self.scroll_target_y =
                                (self.scroll_target_y - 950.0 * factor * dt).clamp(0.0, self.scroll_max_y);
                            ctx.request_repaint();
                        } else if pos.y > grid_rect.max.y - edge_zone && pos.y <= grid_rect.max.y + 40.0 {
                            let factor = ((pos.y - (grid_rect.max.y - edge_zone)) / edge_zone).clamp(0.0, 1.0);
                            self.scroll_target_y =
                                (self.scroll_target_y + 950.0 * factor * dt).clamp(0.0, self.scroll_max_y);
                            ctx.request_repaint();
                        }
                    }
                }

                let diff = self.scroll_target_y - self.scroll_y;
                let animating = if diff.abs() > 0.5 {
                    let alpha = 1.0 - (-SCROLL_EASE_RATE * dt).exp();
                    self.scroll_y += diff * alpha;
                    ctx.request_repaint();
                    true
                } else {
                    self.scroll_y = self.scroll_target_y;
                    false
                };

                // Highlight in the sidebar whichever CBZ section is currently at the top of the viewport.
                if !displayed_indices.is_empty() {
                    let probe_y = self.scroll_y + 40.0;
                    let mut current = displayed_indices[0];
                    for &cbz_idx in &displayed_indices {
                        if let Some(&sec_y) = self.section_offsets.get(&cbz_idx) {
                            if sec_y <= probe_y {
                                current = cbz_idx;
                            } else {
                                break;
                            }
                        }
                    }
                    self.active_cbz_idx = Some(current);
                }

                let prev_scroll_y = self.scroll_y;
                let scroll_output = egui::ScrollArea::vertical()
                    .id_salt("global_thumb_grid_scroll")
                    .auto_shrink([false, false])
                    .vertical_scroll_offset(self.scroll_y)
                    .show_viewport(ui, |ui, viewport| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                        let prefetch_margin = (card_h + spacing) * 1.6;
                        let vis_top = (viewport.min.y - prefetch_margin).max(0.0);
                        let vis_bottom = viewport.max.y + prefetch_margin;

                        let mut y = 0.0f32;
                        let mut skipped_top = 0.0f32;
                        let mut skipped_bottom = 0.0f32;
                        let mut rendered_any = false;

                        for row in &rows {
                            let h = match *row {
                                VirtualRow::SectionHeader { height, .. } => height,
                                VirtualRow::ThumbRow { height, .. } => height,
                                VirtualRow::SectionGap { height } => height,
                            };
                            let row_top = y;
                            let row_bottom = y + h;
                            y = row_bottom;

                            if row_bottom < vis_top {
                                if !rendered_any {
                                    skipped_top += h;
                                }
                                continue;
                            }
                            if row_top > vis_bottom {
                                skipped_bottom += h;
                                continue;
                            }

                            if !rendered_any && skipped_top > 0.0 {
                                ui.add_space(skipped_top);
                            }
                            rendered_any = true;

                            match *row {
                                VirtualRow::SectionHeader { cbz_idx, .. } => {
                                    let archive = &self.archives[cbz_idx];
                                    let (hdr_rect, act) = render_section_header(
                                        ui,
                                        cbz_idx,
                                        archive,
                                        header_h,
                                        is_dragging,
                                        pointer_pos,
                                        p,
                                    );
                                    if is_dragging {
                                        if let Some(pos) = pointer_pos {
                                            if hdr_rect.contains(pos) {
                                                drop_target = Some(DropTarget {
                                                    cbz_idx,
                                                    insert_idx: archive.page_count(),
                                                    bar_rect: None,
                                                });
                                            }
                                        }
                                    }
                                    if let Some(act) = act {
                                        action = Some(act);
                                    }
                                    ui.add_space(10.0);
                                }
                                VirtualRow::ThumbRow {
                                    cbz_idx,
                                    start_item,
                                    end_item,
                                    ..
                                } => {
                                    let archive = &self.archives[cbz_idx];
                                    let total_pages = archive.page_count();

                                    // Request thumbnails only for pages inside the visible + prefetch band.
                                    for item_idx in start_item..end_item {
                                        if item_idx < total_pages {
                                            let page = &archive.pages[item_idx];
                                            visible_ids.insert(page.id);
                                            self.thumbs.request(page.id, &page.source);
                                        }
                                    }

                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = spacing;
                                        for item_idx in start_item..end_item {
                                            if item_idx < total_pages {
                                                let page = &archive.pages[item_idx];
                                                let target_name = numbered_filename(
                                                    item_idx,
                                                    total_pages,
                                                    &page.extension,
                                                );
                                                let is_selected =
                                                    self.selected.contains(&(cbz_idx, item_idx));
                                                let is_being_dragged =
                                                    drag_set.contains(&(cbz_idx, item_idx));

                                                let (card_rect, card_act) = render_page_card(
                                                    ui,
                                                    cbz_idx,
                                                    item_idx,
                                                    total_pages,
                                                    archive.file_name(),
                                                    &page.original_name,
                                                    &target_name,
                                                    is_selected,
                                                    self.selected.len(),
                                                    is_being_dragged,
                                                    card_w,
                                                    thumb_h,
                                                    card_h,
                                                    self.thumbs.get(page.id),
                                                    p,
                                                );
                                                if is_dragging {
                                                    if let Some(pos) = pointer_pos {
                                                        if card_rect.expand(spacing * 0.5).contains(pos) {
                                                            let on_left = pos.x < card_rect.center().x;
                                                            let insert_idx = if on_left {
                                                                item_idx
                                                            } else {
                                                                item_idx + 1
                                                            };
                                                            let bar_x = if on_left {
                                                                card_rect.min.x - spacing * 0.5
                                                            } else {
                                                                card_rect.max.x + spacing * 0.5
                                                            };
                                                            let bar_rect = egui::Rect::from_center_size(
                                                                egui::pos2(bar_x, card_rect.center().y),
                                                                Vec2::new(4.0, card_rect.height() - 8.0),
                                                            );
                                                            drop_target = Some(DropTarget {
                                                                cbz_idx,
                                                                insert_idx,
                                                                bar_rect: Some(bar_rect),
                                                            });
                                                        }
                                                    }
                                                }
                                                if let Some(act) = card_act {
                                                    action = Some(act);
                                                }
                                            } else if item_idx == total_pages {
                                                let is_drop_hover = is_dragging
                                                    && pointer_pos
                                                        .map(|_| false)
                                                        .unwrap_or(false);
                                                let (add_rect, clicked) = render_add_card(
                                                    ui,
                                                    archive.file_name(),
                                                    card_w,
                                                    card_h,
                                                    is_dragging,
                                                    pointer_pos,
                                                    is_drop_hover,
                                                    p,
                                                );
                                                if is_dragging {
                                                    if let Some(pos) = pointer_pos {
                                                        if add_rect.expand(spacing * 0.5).contains(pos) {
                                                            drop_target = Some(DropTarget {
                                                                cbz_idx,
                                                                insert_idx: total_pages,
                                                                bar_rect: None,
                                                            });
                                                        }
                                                    }
                                                }
                                                if clicked && !is_dragging {
                                                    action = Some(GridAction::AppendEnd(cbz_idx));
                                                }
                                            }
                                        }
                                    });
                                    ui.add_space(spacing);
                                }
                                VirtualRow::SectionGap { height } => {
                                    ui.add_space(height);
                                }
                            }
                        }

                        if !rendered_any && skipped_top > 0.0 {
                            ui.add_space(skipped_top);
                        }
                        if skipped_bottom > 0.0 {
                            ui.add_space(skipped_bottom);
                        }
                    });

                // If the user dragged the scrollbar handle directly, sync immediately with zero lag.
                let actual_y = scroll_output.state.offset.y;
                if (actual_y - prev_scroll_y).abs() > 0.5 && (!animating || ctx.input(|i| i.pointer.primary_down())) {
                    self.scroll_y = actual_y;
                    self.scroll_target_y = actual_y;
                }
            });

        self.thumbs.begin_frame(&visible_ids);

        // Render drag visuals (insertion bar + floating cursor pill) and complete drop on release.
        if let Some(dragging) = self.drag_pages.clone() {
            if let Some(target) = drop_target {
                if let Some(bar_rect) = target.bar_rect {
                    let painter = ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::new("drag_drop_bar"),
                    ));
                    painter.rect_filled(bar_rect, CornerRadius::same(2), ACCENT);
                    painter.circle_filled(egui::pos2(bar_rect.center().x, bar_rect.min.y), 4.5, ACCENT);
                    painter.circle_filled(egui::pos2(bar_rect.center().x, bar_rect.max.y), 4.5, ACCENT);
                }
            }

            if let Some(pos) = pointer_pos {
                let count = dragging.len();
                let label = if let Some(target) = drop_target {
                    let target_name = self
                        .archives
                        .get(target.cbz_idx)
                        .map(|a| short_name(a.file_name(), 28))
                        .unwrap_or_default();
                    format!(
                        "Move {} page{}  ->  {} (pos {})",
                        count,
                        if count == 1 { "" } else { "s" },
                        target_name,
                        target.insert_idx + 1
                    )
                } else {
                    format!("Moving {} page{}", count, if count == 1 { "" } else { "s" })
                };

                egui::Area::new(egui::Id::new("drag_ghost_pill"))
                    .order(egui::Order::Tooltip)
                    .fixed_pos(pos + Vec2::new(16.0, 14.0))
                    .interactable(false)
                    .show(ctx, |ui| {
                        egui::Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(15, 22, 36, 240))
                            .stroke(stroke(1.5, ACCENT))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 7))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(label)
                                        .size(12.5)
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                            });
                    });
            }

            let pointer_released = !ctx.input(|i| i.pointer.primary_down());
            if pointer_released {
                self.drag_pages = None;
                if let Some(target) = drop_target {
                    self.move_pages_to(&dragging, target.cbz_idx, target.insert_idx);
                }
            }
        }

        if let Some(act) = action {
            match act {
                GridAction::ClickPage {
                    cbz_idx,
                    page_idx,
                    ctrl,
                    shift,
                } => {
                    self.handle_page_click(&displayed_indices, cbz_idx, page_idx, ctrl, shift);
                }
                GridAction::StartDrag(cbz_idx, page_idx) => {
                    if !self.selected.contains(&(cbz_idx, page_idx)) {
                        self.selected.clear();
                        self.selected.insert((cbz_idx, page_idx));
                        self.selection_anchor = Some((cbz_idx, page_idx));
                    }
                    self.drag_pages = Some(self.selected.iter().copied().collect());
                }
                GridAction::Preview(cbz_idx, page_idx) => {
                    self.selected.clear();
                    self.selected.insert((cbz_idx, page_idx));
                    self.selection_anchor = Some((cbz_idx, page_idx));
                    self.open_preview(ctx, cbz_idx, page_idx);
                }
                GridAction::FindSimilar(cbz_idx, page_idx) => {
                    self.start_find_similar(ctx, cbz_idx, page_idx);
                }
                GridAction::InsertBefore(cbz_idx, page_idx) => {
                    let cbz_name = self
                        .archives
                        .get(cbz_idx)
                        .map(|a| a.file_name().to_string())
                        .unwrap_or_default();
                    if let Some(files) = self.pick_images_dialog(
                        &format!("Insert image(s) before page {} in {}", page_idx + 1, cbz_name),
                        true,
                    ) {
                        self.insert_images_at(cbz_idx, page_idx, &files);
                    }
                }
                GridAction::InsertAfter(cbz_idx, page_idx) => {
                    let cbz_name = self
                        .archives
                        .get(cbz_idx)
                        .map(|a| a.file_name().to_string())
                        .unwrap_or_default();
                    if let Some(files) = self.pick_images_dialog(
                        &format!("Insert image(s) after page {} in {}", page_idx + 1, cbz_name),
                        true,
                    ) {
                        self.insert_images_at(cbz_idx, page_idx + 1, &files);
                    }
                }
                GridAction::Replace(cbz_idx, page_idx) => {
                    let cbz_name = self
                        .archives
                        .get(cbz_idx)
                        .map(|a| a.file_name().to_string())
                        .unwrap_or_default();
                    if let Some(files) = self.pick_images_dialog(
                        &format!("Replace page {} in {}", page_idx + 1, cbz_name),
                        false,
                    ) {
                        if let Some(first) = files.first() {
                            self.replace_page_at(cbz_idx, page_idx, first);
                        }
                    }
                }
                GridAction::MoveLeft(cbz_idx, page_idx) => {
                    if page_idx > 0 {
                        self.move_page(cbz_idx, page_idx, page_idx - 1);
                    }
                }
                GridAction::MoveRight(cbz_idx, page_idx) => {
                    let total = self
                        .archives
                        .get(cbz_idx)
                        .map(|a| a.page_count())
                        .unwrap_or(0);
                    if page_idx + 1 < total {
                        self.move_page(cbz_idx, page_idx, page_idx + 1);
                    }
                }
                GridAction::Remove(cbz_idx, page_idx) => {
                    self.remove_page_at(cbz_idx, page_idx);
                }
                GridAction::RemoveSelected => {
                    self.remove_selected_pages();
                }
                GridAction::AppendEnd(cbz_idx) => {
                    let cbz_name = self
                        .archives
                        .get(cbz_idx)
                        .map(|a| a.file_name().to_string())
                        .unwrap_or_default();
                    if let Some(files) = self
                        .pick_images_dialog(&format!("Append image(s) to {}", cbz_name), true)
                    {
                        let end = self
                            .archives
                            .get(cbz_idx)
                            .map(|a| a.page_count())
                            .unwrap_or(0);
                        self.insert_images_at(cbz_idx, end, &files);
                    }
                }
                GridAction::SaveArchive(cbz_idx) => {
                    self.save_archive(cbz_idx);
                }
                GridAction::RevertArchive(cbz_idx) => {
                    self.pending_action = Some(PendingAction::RevertArchive(cbz_idx));
                }
            }
        }
    }

    fn render_similar_panel(&mut self, ctx: &egui::Context) {
        let Some(ref_page_id) = self.similar_panel.as_ref().map(|s| s.ref_page_id) else {
            return;
        };

        let p = self.palette();
        let ref_coords = self.find_page_by_id(ref_page_id);
        let ref_fp = self.similarity.get(ref_page_id);
        let max_hamming = self.similar_panel.as_ref().map(|s| s.max_hamming).unwrap_or(8);

        // Compute live sorted matches across all archives.
        struct SimilarMatch {
            cbz_idx: usize,
            page_idx: usize,
            page_id: u64,
            similarity_pct: f32,
        }

        let mut matches: Vec<SimilarMatch> = Vec::new();
        if let Some(ref_fp) = ref_fp {
            for (c, archive) in self.archives.iter().enumerate() {
                for (pg, page) in archive.pages.iter().enumerate() {
                    if let Some(fp) = self.similarity.get(page.id) {
                        if page.id == ref_page_id || ref_fp.is_similar(&fp, max_hamming) {
                            let pct = if page.id == ref_page_id {
                                100.0
                            } else {
                                ref_fp.similarity_percent(&fp)
                            };
                            matches.push(SimilarMatch {
                                cbz_idx: c,
                                page_idx: pg,
                                page_id: page.id,
                                similarity_pct: pct,
                            });
                        }
                    }
                }
            }
            matches.sort_by(|a, b| {
                b.similarity_pct
                    .partial_cmp(&a.similarity_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.cbz_idx.cmp(&b.cbz_idx))
                    .then_with(|| a.page_idx.cmp(&b.page_idx))
            });
        }

        let mut close_panel = false;
        let mut jump_to: Option<(usize, usize)> = None;
        let mut delete_targets: Option<Vec<(usize, usize)>> = None;
        let mut select_in_grid_targets: Option<Vec<(usize, usize)>> = None;

        egui::SidePanel::right("similar_panel")
            .resizable(true)
            .default_width(350.0)
            .min_width(275.0)
            .max_width(520.0)
            .frame(
                egui::Frame::new()
                    .fill(p.bg_panel)
                    .inner_margin(Margin::symmetric(12, 12))
                    .stroke(stroke(1.0, p.border_subtle)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Similar Images")
                            .size(16.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Close").size(12.0).color(p.text_primary),
                                )
                                .fill(p.bg_card)
                                .stroke(stroke(1.0, p.border_subtle))
                                .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            close_panel = true;
                        }
                    });
                });

                ui.add_space(6.0);

                // Reference page summary card.
                if let Some((rc, rp)) = ref_coords {
                    let archive = &self.archives[rc];
                    let page = &archive.pages[rp];
                    let target_name = numbered_filename(rp, archive.page_count(), &page.extension);
                    self.thumbs.request(page.id, &page.source);

                    egui::Frame::new()
                        .fill(p.bg_card)
                        .stroke(stroke(1.0, ACCENT))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                render_mini_thumb(ui, self.thumbs.get(page.id), Vec2::new(42.0, 58.0), p);
                                ui.add_space(6.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new("Reference Image")
                                            .size(11.0)
                                            .strong()
                                            .color(ACCENT),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(archive.file_name())
                                                .size(12.5)
                                                .strong()
                                                .color(p.text_primary),
                                        )
                                        .truncate(),
                                    );
                                    ui.label(
                                        RichText::new(format!("Page {} ({})", rp + 1, target_name))
                                            .size(11.5)
                                            .color(p.text_muted),
                                    );
                                });
                            });
                        });
                } else {
                    ui.label(
                        RichText::new("Reference image was removed.")
                            .size(12.0)
                            .color(WARNING),
                    );
                }

                ui.add_space(8.0);

                // Tolerance slider (Strict <-> Loose).
                if let Some(panel) = self.similar_panel.as_mut() {
                    let tol_label = if panel.max_hamming <= 5 {
                        "Strict"
                    } else if panel.max_hamming <= 11 {
                        "Balanced"
                    } else {
                        "Loose"
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Tolerance")
                                .size(12.0)
                                .color(p.text_muted),
                        );
                        ui.add(
                            egui::Slider::new(&mut panel.max_hamming, 0..=20)
                                .text(RichText::new(tol_label).size(11.5).color(p.text_muted)),
                        );
                    });
                }

                // Live progress bar while scanning un-cached pages.
                if self.similarity.scanning && self.similarity.total_to_scan > 0 {
                    ui.add_space(6.0);
                    let frac = (self.similarity.scanned_so_far as f32
                        / self.similarity.total_to_scan as f32)
                        .clamp(0.0, 1.0);
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .text(format!(
                                "Scanning {} / {} pages...",
                                self.similarity.scanned_so_far, self.similarity.total_to_scan
                            ))
                            .fill(ACCENT),
                    );
                }

                ui.add_space(8.0);

                let selected_matches: Vec<(usize, usize)> = if let Some(panel) = &self.similar_panel {
                    matches
                        .iter()
                        .filter(|m| !panel.excluded_ids.contains(&m.page_id))
                        .map(|m| (m.cbz_idx, m.page_idx))
                        .collect()
                } else {
                    Vec::new()
                };
                let sel_count = selected_matches.len();

                // Action bar: selection summary + All/None + Select in Grid + Delete Selected.
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} / {} selected", sel_count, matches.len()))
                            .size(12.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !matches.is_empty(),
                                egui::Button::new(RichText::new("None").size(11.5))
                                    .fill(p.bg_card)
                                    .stroke(stroke(1.0, p.border_subtle))
                                    .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            if let Some(panel) = self.similar_panel.as_mut() {
                                for m in &matches {
                                    panel.excluded_ids.insert(m.page_id);
                                }
                            }
                        }
                        if ui
                            .add_enabled(
                                !matches.is_empty(),
                                egui::Button::new(RichText::new("All").size(11.5))
                                    .fill(p.bg_card)
                                    .stroke(stroke(1.0, p.border_subtle))
                                    .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            if let Some(panel) = self.similar_panel.as_mut() {
                                panel.excluded_ids.clear();
                            }
                        }
                    });
                });

                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            sel_count > 0,
                            egui::Button::new(
                                RichText::new(format!("Delete Selected ({})", sel_count))
                                    .size(12.0)
                                    .strong()
                                    .color(if sel_count > 0 { Color32::WHITE } else { p.text_muted }),
                            )
                            .fill(if sel_count > 0 { DANGER } else { p.bg_card })
                            .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        delete_targets = Some(selected_matches.clone());
                    }

                    if ui
                        .add_enabled(
                            sel_count > 0,
                            egui::Button::new(
                                RichText::new("Select in Grid")
                                    .size(12.0)
                                    .color(p.text_primary),
                            )
                            .fill(p.bg_card)
                            .stroke(stroke(1.0, p.border_subtle))
                            .corner_radius(CornerRadius::same(6)),
                        )
                        .on_hover_text("Apply this selection to the main thumbnail grid")
                        .clicked()
                    {
                        select_in_grid_targets = Some(selected_matches.clone());
                    }
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .id_salt("similar_matches_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;

                        if matches.is_empty() && !self.similarity.scanning {
                            ui.add_space(16.0);
                            ui.label(
                                RichText::new("No similar images found at this tolerance.")
                                    .size(12.5)
                                    .color(p.text_muted),
                            );
                        }

                        for m in &matches {
                            let archive = &self.archives[m.cbz_idx];
                            let page = &archive.pages[m.page_idx];
                            let target_name =
                                numbered_filename(m.page_idx, archive.page_count(), &page.extension);
                            self.thumbs.request(page.id, &page.source);

                            let mut is_checked = self
                                .similar_panel
                                .as_ref()
                                .map(|s| !s.excluded_ids.contains(&m.page_id))
                                .unwrap_or(false);

                            let fill = if is_checked {
                                p.bg_card_selected
                            } else {
                                p.bg_card
                            };
                            let border = if is_checked {
                                stroke(1.2, ACCENT)
                            } else {
                                stroke(1.0, p.border_subtle)
                            };

                            egui::Frame::new()
                                .fill(fill)
                                .stroke(border)
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        if ui.checkbox(&mut is_checked, "").changed() {
                                            if let Some(panel) = self.similar_panel.as_mut() {
                                                if is_checked {
                                                    panel.excluded_ids.remove(&m.page_id);
                                                } else {
                                                    panel.excluded_ids.insert(m.page_id);
                                                }
                                            }
                                        }

                                        render_mini_thumb(
                                            ui,
                                            self.thumbs.get(page.id),
                                            Vec2::new(48.0, 64.0),
                                            p,
                                        );

                                        ui.add_space(4.0);

                                        ui.vertical(|ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(archive.file_name())
                                                        .size(12.5)
                                                        .strong()
                                                        .color(p.text_primary),
                                                )
                                                .truncate(),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "Page {} ({})",
                                                    m.page_idx + 1,
                                                    target_name
                                                ))
                                                .size(11.5)
                                                .color(p.text_muted),
                                            );
                                            ui.horizontal(|ui| {
                                                let pct_text = format!("{:.0}%", m.similarity_pct);
                                                egui::Frame::new()
                                                    .fill(p.bg_thumb_well)
                                                    .corner_radius(CornerRadius::same(8))
                                                    .inner_margin(Margin::symmetric(6, 1))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            RichText::new(pct_text)
                                                                .size(10.5)
                                                                .color(SUCCESS),
                                                        );
                                                    });

                                                if m.page_id == ref_page_id {
                                                    egui::Frame::new()
                                                        .fill(Color32::from_rgba_unmultiplied(
                                                            79, 140, 255, 35,
                                                        ))
                                                        .corner_radius(CornerRadius::same(8))
                                                        .inner_margin(Margin::symmetric(6, 1))
                                                        .show(ui, |ui| {
                                                            ui.label(
                                                                RichText::new("Reference")
                                                                    .size(10.5)
                                                                    .color(ACCENT),
                                                            );
                                                        });
                                                }

                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("Jump")
                                                                .size(10.5)
                                                                .color(p.text_primary),
                                                        )
                                                        .fill(p.bg_card)
                                                        .stroke(stroke(1.0, p.border_subtle))
                                                        .corner_radius(CornerRadius::same(4)),
                                                    )
                                                    .clicked()
                                                {
                                                    jump_to = Some((m.cbz_idx, m.page_idx));
                                                }
                                            });
                                        });
                                    });
                                });
                        }
                    });
            });

        if close_panel {
            self.similar_panel = None;
        }
        if let Some((c, pg)) = jump_to {
            self.selected.clear();
            self.selected.insert((c, pg));
            self.selection_anchor = Some((c, pg));
            self.scroll_to_cbz(c);
        }
        if let Some(coords) = select_in_grid_targets {
            self.selected.clear();
            for item in &coords {
                self.selected.insert(*item);
            }
            self.selection_anchor = coords.first().copied();
            if let Some(&(first_c, _)) = coords.first() {
                self.scroll_to_cbz(first_c);
            }
            self.set_status(
                format!("Selected {} similar page(s) in the main grid", coords.len()),
                StatusKind::Info,
            );
        }
        if let Some(coords) = delete_targets {
            self.remove_pages_by_coords(coords);
        }
    }

    fn render_preview_modal(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        let Some((cbz_idx, page_idx)) = self.preview.as_ref().map(|p| (p.cbz_idx, p.page_idx))
        else {
            return;
        };
        let Some(archive) = self.archives.get(cbz_idx) else {
            self.preview = None;
            return;
        };
        let total = archive.page_count();
        if total == 0 || page_idx >= total {
            self.preview = None;
            return;
        }

        let cbz_name = archive.file_name().to_string();
        let target_name = numbered_filename(page_idx, total, &archive.pages[page_idx].extension);

        let mut close = false;
        let mut go_to: Option<usize> = None;

        egui::Window::new(format!(
            "{}  —  Page {} of {}  ({})",
            cbz_name,
            page_idx + 1,
            total,
            target_name
        ))
        .collapsible(false)
        .resizable(true)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .default_size(ctx.screen_rect().size() * 0.84)
        .frame(
            egui::Frame::new()
                .fill(p.bg_panel)
                .stroke(stroke(1.5, p.border_subtle))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(14)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(page_idx > 0, egui::Button::new("< Prev Page"))
                    .clicked()
                {
                    go_to = Some(page_idx - 1);
                }
                if ui
                    .add_enabled(page_idx + 1 < total, egui::Button::new("Next Page >"))
                    .clicked()
                {
                    go_to = Some(page_idx + 1);
                }
                if let Some(Some((w, h))) = self.preview.as_ref().map(|p| p.original_size) {
                    ui.label(
                        RichText::new(format!("{} x {} px", w, h))
                            .size(12.0)
                            .color(p.text_muted),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close (Esc)").clicked() {
                        close = true;
                    }
                });
            });

            ui.add_space(8.0);

            let avail = ui.available_size();
            if let Some(preview) = &self.preview {
                if let Some(tex) = &preview.texture {
                    let tex_size = tex.size_vec2();
                    let scale = (avail.x / tex_size.x)
                        .min(avail.y / tex_size.y)
                        .min(1.0);
                    let display_size = tex_size * scale;
                    ui.centered_and_justified(|ui| {
                        ui.image((tex.id(), display_size));
                    });
                } else if let Some(err) = &preview.error {
                    ui.centered_and_justified(|ui| {
                        ui.label(RichText::new(err).color(DANGER));
                    });
                }
                let _ = preview.page_id;
            }
        });

        if close {
            self.preview = None;
        } else if let Some(next_idx) = go_to {
            self.open_preview(ctx, cbz_idx, next_idx);
        }
    }

    fn render_unsaved_modal(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        let Some(pending) = self.pending_action.clone() else {
            return;
        };

        let (title, prompt, allow_save) = match &pending {
            PendingAction::OpenFolder(_) => (
                "Unsaved Changes",
                format!(
                    "You have {} CBZ archive(s) with unsaved edits. Save all before switching folders?",
                    self.dirty_count()
                ),
                true,
            ),
            PendingAction::RevertArchive(idx) => {
                let name = self
                    .archives
                    .get(*idx)
                    .map(|a| a.file_name())
                    .unwrap_or("archive.cbz");
                (
                    "Revert Archive",
                    format!(
                        "Discard all unsaved edits to '{}' and reload from disk?",
                        name
                    ),
                    false,
                )
            }
            PendingAction::RevertAll => (
                "Revert All Changes",
                format!(
                    "Discard unsaved edits across {} CBZ archive(s) and reload from disk?",
                    self.dirty_count()
                ),
                false,
            ),
        };

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(420.0, 140.0))
            .frame(
                egui::Frame::new()
                    .fill(p.bg_panel)
                    .stroke(stroke(1.5, WARNING))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                ui.label(RichText::new(prompt).size(13.5).color(p.text_primary));
                ui.add_space(18.0);

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if allow_save
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Save All & Continue")
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(ACCENT)
                                .corner_radius(CornerRadius::same(6)),
                            )
                            .clicked()
                    {
                        if self.save_all_dirty() {
                            self.pending_action = None;
                            self.execute_pending_action(pending.clone());
                        }
                    }

                    let discard_label = if allow_save { "Discard All" } else { "Revert" };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(discard_label).color(Color32::WHITE))
                                .fill(DANGER)
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        self.pending_action = None;
                        self.execute_pending_action(pending.clone());
                    }

                    if ui
                        .add(
                            egui::Button::new(RichText::new("Cancel").color(p.text_primary))
                                .fill(p.bg_card)
                                .stroke(stroke(1.0, p.border_subtle))
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        self.pending_action = None;
                    }
                });
            });
    }

    fn execute_pending_action(&mut self, action: PendingAction) {
        match action {
            PendingAction::OpenFolder(folder) => self.load_folder(folder, None),
            PendingAction::RevertArchive(idx) => self.revert_archive(idx),
            PendingAction::RevertAll => self.revert_all_dirty(),
        }
    }

    fn render_drag_overlay(&self, ctx: &egui::Context) {
        let p = self.palette();
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let rect = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("drop_overlay"),
        ));
        painter.rect_filled(
            rect,
            0.0,
            Color32::from_rgba_unmultiplied(18, 20, 25, 200),
        );
        painter.rect_stroke(
            rect.shrink(24.0),
            CornerRadius::same(12),
            stroke(2.5, ACCENT),
            egui::StrokeKind::Inside,
        );
        let msg = if self.archives.is_empty() {
            "Drop a folder or CBZ file to open"
        } else {
            "Drop a folder / CBZ to open, or drop images to append to the active CBZ"
        };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            msg,
            FontId::proportional(20.0),
            p.text_primary,
        );
    }
}

impl eframe::App for CbzEditorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.thumbs.poll(ctx);
        if self.similarity.poll() {
            ctx.request_repaint();
        }
        self.handle_shortcuts(ctx);
        self.handle_dropped_files(ctx);

        self.render_top_bar(ctx);
        self.render_status_bar(ctx);
        self.render_sidebar(ctx);
        self.render_similar_panel(ctx);
        self.render_main_grid(ctx);
        self.render_preview_modal(ctx);
        self.render_unsaved_modal(ctx);
        self.render_drag_overlay(ctx);
    }
}

fn render_mini_thumb(
    ui: &mut egui::Ui,
    thumb_entry: Option<&ThumbEntry>,
    size: Vec2,
    p: ThemePalette,
) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), p.bg_thumb_well);
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        stroke(1.0, p.border_subtle),
        egui::StrokeKind::Inside,
    );

    if let Some(ThumbEntry::Ready { texture, .. }) = thumb_entry {
        let tex_size = texture.size_vec2();
        let inner = rect.shrink(2.0);
        let scale = (inner.width() / tex_size.x).min(inner.height() / tex_size.y);
        let draw_size = tex_size * scale;
        let img_rect = egui::Rect::from_center_size(inner.center(), draw_size);
        painter.image(
            texture.id(),
            img_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "...",
            FontId::proportional(11.0),
            p.text_muted,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_section_header(
    ui: &mut egui::Ui,
    cbz_idx: usize,
    archive: &CbzArchive,
    height: f32,
    is_dragging: bool,
    pointer_pos: Option<egui::Pos2>,
    p: ThemePalette,
) -> (egui::Rect, Option<GridAction>) {
    let mut action: Option<GridAction> = None;

    let frame_resp = egui::Frame::new()
        .fill(p.bg_section_header)
        .stroke(stroke(
            1.0,
            if archive.dirty { WARNING } else { p.border_subtle },
        ))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_min_height((height - 12.0).max(24.0));
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                ui.label(
                    RichText::new(archive.file_name())
                        .size(14.0)
                        .strong()
                        .color(if archive.dirty { WARNING } else { p.text_primary }),
                );

                egui::Frame::new()
                    .fill(p.bg_card)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        let count = archive.page_count();
                        ui.label(
                            RichText::new(format!(
                                "{} page{}",
                                count,
                                if count == 1 { "" } else { "s" }
                            ))
                            .size(11.5)
                            .color(if count == 0 { DANGER } else { p.text_muted }),
                        );
                    });

                if archive.page_count() == 0 && archive.dirty {
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(248, 81, 73, 35))
                        .stroke(stroke(1.0, DANGER))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Empty — will delete file on save")
                                    .size(11.0)
                                    .strong()
                                    .color(DANGER),
                            );
                        });
                } else if archive.dirty {
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(227, 179, 65, 35))
                        .stroke(stroke(1.0, WARNING))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Unsaved").size(11.0).strong().color(WARNING),
                            );
                        });
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if archive.dirty {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Save").size(12.0).strong().color(Color32::WHITE),
                                )
                                .fill(ACCENT)
                                .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            action = Some(GridAction::SaveArchive(cbz_idx));
                        }

                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Revert").size(12.0).color(p.text_primary),
                                )
                                .fill(p.bg_card)
                                .stroke(stroke(1.0, p.border_subtle))
                                .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            action = Some(GridAction::RevertArchive(cbz_idx));
                        }
                    }

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("+ Add Images").size(12.0).color(p.text_primary),
                            )
                            .fill(p.bg_card)
                            .stroke(stroke(1.0, p.border_subtle))
                            .corner_radius(CornerRadius::same(5)),
                        )
                        .clicked()
                    {
                        action = Some(GridAction::AppendEnd(cbz_idx));
                    }
                });
            });
        });

    let rect = frame_resp.response.rect;
    if is_dragging {
        if let Some(pos) = pointer_pos {
            if rect.contains(pos) {
                ui.painter().rect_stroke(
                    rect,
                    CornerRadius::same(7),
                    stroke(2.0, ACCENT),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }

    (rect, action)
}

#[allow(clippy::too_many_arguments)]
fn render_page_card(
    ui: &mut egui::Ui,
    cbz_idx: usize,
    page_idx: usize,
    total: usize,
    cbz_name: &str,
    original_name: &str,
    target_name: &str,
    is_selected: bool,
    selected_count: usize,
    is_being_dragged: bool,
    card_w: f32,
    thumb_h: f32,
    card_h: f32,
    thumb_entry: Option<&ThumbEntry>,
    p: ThemePalette,
) -> (egui::Rect, Option<GridAction>) {
    let mut action: Option<GridAction> = None;

    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(card_w, card_h), egui::Sense::click_and_drag());

    let fill = if is_selected {
        p.bg_card_selected
    } else if response.hovered() {
        p.bg_card_hover
    } else {
        p.bg_card
    };
    let border = if is_being_dragged {
        stroke(1.5, p.border_subtle)
    } else if is_selected {
        stroke(2.0, ACCENT)
    } else if response.hovered() {
        stroke(1.0, ACCENT_HOVER)
    } else {
        stroke(1.0, p.border_subtle)
    };

    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(8),
        fill,
        border,
        egui::StrokeKind::Inside,
    );

    let well_rect = egui::Rect::from_min_size(
        rect.min + Vec2::new(8.0, 8.0),
        Vec2::new(card_w - 16.0, thumb_h - 8.0),
    );
    painter.rect_filled(well_rect, CornerRadius::same(5), p.bg_thumb_well);

    let tint = if is_being_dragged {
        Color32::from_rgba_unmultiplied(255, 255, 255, 110)
    } else {
        Color32::WHITE
    };

    let mut dims_label: Option<String> = None;
    match thumb_entry {
        Some(ThumbEntry::Ready {
            texture,
            original_size,
            ..
        }) => {
            dims_label = Some(format!("{}x{}", original_size.0, original_size.1));
            let tex_size = texture.size_vec2();
            let scale = (well_rect.width() / tex_size.x).min(well_rect.height() / tex_size.y);
            let draw_size = tex_size * scale;
            let img_rect = egui::Rect::from_center_size(well_rect.center(), draw_size);
            painter.image(
                texture.id(),
                img_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                tint,
            );
        }
        Some(ThumbEntry::Loading) | None => {
            painter.text(
                well_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Loading...",
                FontId::proportional(12.0),
                p.text_muted,
            );
        }
        Some(ThumbEntry::Error(err)) => {
            dims_label = Some("Error".to_string());
            painter.text(
                well_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Preview error",
                FontId::proportional(12.0),
                DANGER,
            );
            let _ = err;
        }
    }

    // Sequential page number badge in top-left corner of thumbnail.
    let badge_width = total.max(1).to_string().len().max(3);
    let badge_text = format!("{:0width$}", page_idx + 1, width = badge_width);
    let badge_rect = egui::Rect::from_min_size(
        well_rect.min + Vec2::new(6.0, 6.0),
        Vec2::new(38.0, 20.0),
    );
    painter.rect_filled(
        badge_rect,
        CornerRadius::same(5),
        Color32::from_rgba_unmultiplied(15, 18, 24, 215),
    );
    painter.text(
        badge_rect.center(),
        egui::Align2::CENTER_CENTER,
        badge_text,
        FontId::monospace(11.5),
        p.text_primary,
    );

    // Bottom caption area inside card.
    let caption_y = well_rect.max.y + 7.0;
    let renamed = original_name != target_name;
    let name_color = if renamed { WARNING } else { p.text_primary };
    painter.text(
        egui::pos2(rect.min.x + 10.0, caption_y),
        egui::Align2::LEFT_TOP,
        target_name,
        FontId::proportional(12.5),
        name_color,
    );

    if let Some(dims) = dims_label {
        painter.text(
            egui::pos2(rect.max.x - 10.0, caption_y + 1.0),
            egui::Align2::RIGHT_TOP,
            dims,
            FontId::proportional(11.0),
            p.text_muted,
        );
    }

    let sub_text = if renamed {
        format!("was: {}", short_name(original_name, 22))
    } else {
        format!("Page {} of {}", page_idx + 1, total)
    };
    painter.text(
        egui::pos2(rect.min.x + 10.0, caption_y + 18.0),
        egui::Align2::LEFT_TOP,
        sub_text,
        FontId::proportional(11.0),
        p.text_muted,
    );

    let hover_tip = if renamed {
        format!(
            "{}\nPage {} of {}\nWill save as: {}\nOriginal: {}\nRight-click for options | Double-click to preview",
            cbz_name,
            page_idx + 1,
            total,
            target_name,
            original_name
        )
    } else {
        format!(
            "{}\nPage {} of {} ({})\nRight-click for options | Double-click to preview",
            cbz_name,
            page_idx + 1,
            total,
            target_name
        )
    };

    let response = response.on_hover_text(hover_tip);

    if response.drag_started_by(egui::PointerButton::Primary) {
        action = Some(GridAction::StartDrag(cbz_idx, page_idx));
    } else if response.double_clicked() {
        action = Some(GridAction::Preview(cbz_idx, page_idx));
    } else if response.clicked() {
        let (ctrl, shift) = ui.ctx().input(|i| (i.modifiers.ctrl, i.modifiers.shift));
        action = Some(GridAction::ClickPage {
            cbz_idx,
            page_idx,
            ctrl,
            shift,
        });
    }

    response.context_menu(|ui| {
        ui.set_min_width(220.0);
        ui.label(
            RichText::new(short_name(cbz_name, 28))
                .size(11.5)
                .color(p.text_muted),
        );
        ui.label(
            RichText::new(format!("Page {}  ({})", page_idx + 1, target_name))
                .size(12.5)
                .strong()
                .color(p.text_primary),
        );
        ui.separator();

        if ui.button("Insert Image(s) Before").clicked() {
            action = Some(GridAction::InsertBefore(cbz_idx, page_idx));
            ui.close_menu();
        }
        if ui.button("Insert Image(s) After").clicked() {
            action = Some(GridAction::InsertAfter(cbz_idx, page_idx));
            ui.close_menu();
        }
        if ui.button("Replace Image...").clicked() {
            action = Some(GridAction::Replace(cbz_idx, page_idx));
            ui.close_menu();
        }

        ui.separator();

        if ui
            .add_enabled(page_idx > 0, egui::Button::new("Move Left"))
            .clicked()
        {
            action = Some(GridAction::MoveLeft(cbz_idx, page_idx));
            ui.close_menu();
        }
        if ui
            .add_enabled(page_idx + 1 < total, egui::Button::new("Move Right"))
            .clicked()
        {
            action = Some(GridAction::MoveRight(cbz_idx, page_idx));
            ui.close_menu();
        }

        ui.separator();

        if ui.button("Preview Full Size").clicked() {
            action = Some(GridAction::Preview(cbz_idx, page_idx));
            ui.close_menu();
        }
        if ui.button("Find Similar Images...").clicked() {
            action = Some(GridAction::FindSimilar(cbz_idx, page_idx));
            ui.close_menu();
        }

        ui.separator();

        if is_selected && selected_count > 1 {
            if ui
                .button(
                    RichText::new(format!("Remove {} Selected Pages", selected_count))
                        .color(DANGER)
                        .strong(),
                )
                .clicked()
            {
                action = Some(GridAction::RemoveSelected);
                ui.close_menu();
            }
        } else if ui
            .button(RichText::new("Remove Page").color(DANGER).strong())
            .clicked()
        {
            action = Some(GridAction::Remove(cbz_idx, page_idx));
            ui.close_menu();
        }
    });

    (rect, action)
}

#[allow(clippy::too_many_arguments)]
fn render_add_card(
    ui: &mut egui::Ui,
    cbz_name: &str,
    card_w: f32,
    card_h: f32,
    is_dragging: bool,
    pointer_pos: Option<egui::Pos2>,
    _is_drop_hover: bool,
    p: ThemePalette,
) -> (egui::Rect, bool) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(card_w, card_h), egui::Sense::click());

    let drop_hover = is_dragging
        && pointer_pos
            .map(|pos| rect.expand(7.0).contains(pos))
            .unwrap_or(false);

    let fill = if drop_hover {
        p.bg_card_selected
    } else if response.hovered() {
        p.bg_card_hover
    } else {
        p.bg_add_card
    };
    let stroke_color = if drop_hover || response.hovered() {
        ACCENT
    } else {
        p.border_subtle
    };

    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(8),
        fill,
        stroke(if drop_hover { 2.0 } else { 1.5 }, stroke_color),
        egui::StrokeKind::Inside,
    );

    let center = rect.center();
    painter.text(
        center - Vec2::new(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        "+",
        FontId::proportional(34.0),
        if drop_hover || response.hovered() {
            ACCENT
        } else {
            p.text_muted
        },
    );
    painter.text(
        center + Vec2::new(0.0, 18.0),
        egui::Align2::CENTER_CENTER,
        if drop_hover {
            "Drop to Append"
        } else {
            "Add Image(s)"
        },
        FontId::proportional(13.0),
        if drop_hover || response.hovered() {
            p.text_primary
        } else {
            p.text_muted
        },
    );

    let response = response.on_hover_text(format!(
        "Click to append new image(s) to the end of {}",
        cbz_name
    ));
    let mut clicked = response.clicked();

    response.context_menu(|ui| {
        if ui.button("Add Image(s) at End").clicked() {
            clicked = true;
            ui.close_menu();
        }
    });

    (rect, clicked)
}

fn short_name(name: &str, max_chars: usize) -> String {
    let file_part = name
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .to_string();
    if file_part.chars().count() <= max_chars {
        file_part
    } else {
        let truncated: String = file_part
            .chars()
            .take(max_chars.saturating_sub(3))
            .collect();
        format!("{}...", truncated)
    }
}

fn configure_visuals(ctx: &egui::Context, p: ThemePalette) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = p.bg_panel;
    visuals.panel_fill = p.bg_panel;
    visuals.extreme_bg_color = p.bg_thumb_well;
    visuals.faint_bg_color = p.bg_card;
    visuals.override_text_color = Some(p.text_primary);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = stroke(1.0, Color32::WHITE);
    visuals.widgets.noninteractive.bg_fill = p.bg_card;
    visuals.widgets.noninteractive.bg_stroke = stroke(1.0, p.border_subtle);
    visuals.widgets.inactive.bg_fill = p.bg_card;
    visuals.widgets.inactive.bg_stroke = stroke(1.0, p.border_subtle);
    visuals.widgets.hovered.bg_fill = p.bg_card_hover;
    visuals.widgets.hovered.bg_stroke = stroke(1.0, ACCENT);
    visuals.widgets.active.bg_fill = p.bg_card_selected;
    visuals.widgets.active.bg_stroke = stroke(1.5, ACCENT);
    ctx.set_visuals(visuals);
}
