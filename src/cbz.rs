use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff"];

static GLOBAL_PAGE_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_global_page_id() -> u64 {
    GLOBAL_PAGE_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    DeletedEmpty,
}

#[derive(Clone, Debug)]
pub enum PageSource {
    /// Stored inside the CBZ archive on disk under this exact ZIP entry name.
    ZipEntry {
        archive_path: PathBuf,
        entry_name: String,
    },
    /// Newly added or replaced image stored as a standalone file on disk (or in memory).
    InMemory(Vec<u8>),
}

#[derive(Clone)]
pub struct CbzPage {
    pub id: u64,
    pub original_name: String,
    pub extension: String,
    pub source: PageSource,
}

impl CbzPage {
    pub fn read_bytes(&self) -> Result<Vec<u8>, String> {
        match &self.source {
            PageSource::ZipEntry {
                archive_path,
                entry_name,
            } => read_zip_entry_bytes(archive_path, entry_name),
            PageSource::InMemory(bytes) => Ok(bytes.clone()),
        }
    }
}

pub fn read_zip_entry_bytes(archive_path: &Path, entry_name: &str) -> Result<Vec<u8>, String> {
    let file = File::open(archive_path)
        .map_err(|e| format!("Failed to open '{}': {}", archive_path.display(), e))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| format!("Failed to read CBZ '{}': {}", archive_path.display(), e))?;
    let mut entry = archive
        .by_name(entry_name)
        .map_err(|e| format!("Entry '{}' not found in '{}': {}", entry_name, archive_path.display(), e))?;
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Failed to read '{}': {}", entry_name, e))?;
    Ok(bytes)
}

pub struct CbzArchive {
    pub path: PathBuf,
    pub pages: Vec<CbzPage>,
    pub extra_entry_names: Vec<String>,
    pub dirty: bool,
}

pub fn is_image_filename(name: &str) -> bool {
    let normalized = name.replace('\\', "/");
    if normalized.ends_with('/') {
        return false;
    }
    if normalized.starts_with("__MACOSX/") || normalized.contains("/__MACOSX/") {
        return false;
    }
    let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
    if file_name.starts_with("._") || file_name.starts_with('.') {
        return false;
    }
    match Path::new(file_name)
        .extension()
        .and_then(|ext| ext.to_str())
    {
        Some(ext) => {
            let lower = ext.to_ascii_lowercase();
            IMAGE_EXTENSIONS.contains(&lower.as_str())
        }
        None => false,
    }
}

pub fn is_cbz_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("cbz"))
            .unwrap_or(false)
}

pub fn list_cbz_files(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(folder)
        .map_err(|e| format!("Failed to read folder '{}': {}", folder.display(), e))?;

    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if is_cbz_path(&path) {
            files.push(path);
        }
    }

    files.sort_by(|a, b| {
        let a_name = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let b_name = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
        natord::compare_ignore_case(a_name, b_name)
    });

    Ok(files)
}

pub fn numbered_filename(index: usize, total: usize, ext: &str) -> String {
    let width = total.max(1).to_string().len().max(3);
    format!("{:0width$}.{}", index + 1, ext, width = width)
}

fn extension_from_path_or_bytes(path: &Path, bytes: &[u8]) -> Result<String, String> {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let lower = ext.to_ascii_lowercase();
        if IMAGE_EXTENSIONS.contains(&lower.as_str()) {
            return Ok(lower);
        }
    }
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Jpeg) => Ok("jpg".to_string()),
        Ok(image::ImageFormat::Png) => Ok("png".to_string()),
        Ok(image::ImageFormat::WebP) => Ok("webp".to_string()),
        Ok(image::ImageFormat::Gif) => Ok("gif".to_string()),
        Ok(image::ImageFormat::Bmp) => Ok("bmp".to_string()),
        Ok(image::ImageFormat::Tiff) => Ok("tiff".to_string()),
        _ => Err(format!(
            "Unsupported image format for '{}'",
            path.display()
        )),
    }
}

fn update_comic_info_page_count(bytes: &[u8], page_count: usize) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return bytes.to_vec();
    };
    let open_tag = "<PageCount>";
    let close_tag = "</PageCount>";
    if let (Some(start), Some(end)) = (text.find(open_tag), text.find(close_tag)) {
        if start + open_tag.len() <= end {
            let mut updated = String::with_capacity(text.len() + 8);
            updated.push_str(&text[..start + open_tag.len()]);
            updated.push_str(&page_count.to_string());
            updated.push_str(&text[end..]);
            return updated.into_bytes();
        }
    }
    bytes.to_vec()
}

impl CbzArchive {
    /// Lightweight open: reads only the ZIP central directory (zero image decompression).
    pub fn open_index(path: &Path) -> Result<Self, String> {
        let file = File::open(path)
            .map_err(|e| format!("Failed to open '{}': {}", path.display(), e))?;
        let archive = ZipArchive::new(file)
            .map_err(|e| format!("Failed to read CBZ/ZIP '{}': {}", path.display(), e))?;

        let mut raw_images: Vec<(String, String)> = Vec::new();
        let mut extra_entry_names: Vec<String> = Vec::new();

        for name in archive.file_names() {
            let normalized = name.replace('\\', "/");
            if normalized.ends_with('/') {
                continue;
            }
            if normalized.starts_with("__MACOSX/") || normalized.contains("/__MACOSX/") {
                continue;
            }

            if is_image_filename(name) {
                let ext = Path::new(&normalized)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .unwrap_or_else(|| "jpg".to_string());
                raw_images.push((name.to_string(), ext));
            } else {
                extra_entry_names.push(name.to_string());
            }
        }

        raw_images.sort_by(|a, b| natord::compare_ignore_case(&a.0, &b.0));

        let archive_path = path.to_path_buf();
        let pages = raw_images
            .into_iter()
            .map(|(original_name, extension)| CbzPage {
                id: next_global_page_id(),
                source: PageSource::ZipEntry {
                    archive_path: archive_path.clone(),
                    entry_name: original_name.clone(),
                },
                original_name,
                extension,
            })
            .collect();

        Ok(Self {
            path: archive_path,
            pages,
            extra_entry_names,
            dirty: false,
        })
    }

    pub fn file_name(&self) -> &str {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archive.cbz")
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn insert_image_files(&mut self, index: usize, files: &[PathBuf]) -> Result<usize, String> {
        let mut insert_at = index.min(self.pages.len());
        let mut inserted = 0usize;

        for file_path in files {
            let bytes = fs::read(file_path)
                .map_err(|e| format!("Failed to read '{}': {}", file_path.display(), e))?;
            let ext = extension_from_path_or_bytes(file_path, &bytes)?;
            let original_name = file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("image")
                .to_string();

            self.pages.insert(
                insert_at,
                CbzPage {
                    id: next_global_page_id(),
                    original_name,
                    extension: ext,
                    source: PageSource::InMemory(bytes),
                },
            );
            insert_at += 1;
            inserted += 1;
        }

        if inserted > 0 {
            self.dirty = true;
        }
        Ok(inserted)
    }

    pub fn replace_page(&mut self, index: usize, file_path: &Path) -> Result<(), String> {
        if index >= self.pages.len() {
            return Err("Page index out of range".to_string());
        }
        let bytes = fs::read(file_path)
            .map_err(|e| format!("Failed to read '{}': {}", file_path.display(), e))?;
        let ext = extension_from_path_or_bytes(file_path, &bytes)?;
        let original_name = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
            .to_string();

        self.pages[index] = CbzPage {
            id: next_global_page_id(),
            original_name,
            extension: ext,
            source: PageSource::InMemory(bytes),
        };
        self.dirty = true;
        Ok(())
    }

    pub fn remove_page(&mut self, index: usize) -> bool {
        if index >= self.pages.len() {
            return false;
        }
        self.pages.remove(index);
        self.dirty = true;
        true
    }

    pub fn move_page(&mut self, from: usize, to: usize) -> bool {
        if from >= self.pages.len() || to >= self.pages.len() || from == to {
            return false;
        }
        let page = self.pages.remove(from);
        self.pages.insert(to, page);
        self.dirty = true;
        true
    }

    /// Streams existing ZIP entries and newly added images into a fresh sequentially-numbered CBZ,
    /// then atomically replaces the original file. If the archive has 0 pages, deletes the file.
    pub fn save(&mut self) -> Result<SaveOutcome, String> {
        if self.pages.is_empty() {
            if self.path.exists() {
                fs::remove_file(&self.path).map_err(|e| {
                    format!("Failed to delete empty CBZ '{}': {}", self.path.display(), e)
                })?;
            }
            self.dirty = false;
            return Ok(SaveOutcome::DeletedEmpty);
        }

        let parent = self
            .path
            .parent()
            .ok_or_else(|| "Invalid CBZ path: no parent directory".to_string())?;
        let file_name = self.file_name().to_string();

        let pid = std::process::id();
        let tmp_path = parent.join(format!(".{}.tmp.{}", file_name, pid));
        let bak_path = parent.join(format!(".{}.bak.{}", file_name, pid));

        let write_result = (|| -> Result<Vec<String>, String> {
            // Open the source archive once if it exists, so copying unchanged entries is fast.
            let mut source_zip = if self.path.exists() {
                let f = File::open(&self.path)
                    .map_err(|e| format!("Failed to open source CBZ '{}': {}", self.path.display(), e))?;
                Some(
                    ZipArchive::new(f)
                        .map_err(|e| format!("Failed to read source CBZ '{}': {}", self.path.display(), e))?,
                )
            } else {
                None
            };

            let tmp_file = File::create(&tmp_path)
                .map_err(|e| format!("Failed to create temporary file: {}", e))?;
            let mut writer = ZipWriter::new(tmp_file);

            let image_options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            let meta_options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

            let total = self.pages.len();
            let mut new_names = Vec::with_capacity(total);
            let mut buf = Vec::new();

            for (i, page) in self.pages.iter().enumerate() {
                let numbered = numbered_filename(i, total, &page.extension);
                writer
                    .start_file(&numbered, image_options)
                    .map_err(|e| format!("Failed to add '{}' to archive: {}", numbered, e))?;

                match &page.source {
                    PageSource::ZipEntry {
                        archive_path,
                        entry_name,
                    } => {
                        if archive_path == &self.path {
                            let zip = source_zip
                                .as_mut()
                                .ok_or_else(|| "Source CBZ missing while saving".to_string())?;
                            let mut entry = zip.by_name(entry_name).map_err(|e| {
                                format!("Failed to locate '{}' in source CBZ: {}", entry_name, e)
                            })?;
                            buf.clear();
                            entry.read_to_end(&mut buf).map_err(|e| {
                                format!("Failed to read '{}' from source CBZ: {}", entry_name, e)
                            })?;
                            writer
                                .write_all(&buf)
                                .map_err(|e| format!("Failed to write '{}': {}", numbered, e))?;
                        } else {
                            let bytes = read_zip_entry_bytes(archive_path, entry_name)?;
                            writer
                                .write_all(&bytes)
                                .map_err(|e| format!("Failed to write '{}': {}", numbered, e))?;
                        }
                    }
                    PageSource::InMemory(bytes) => {
                        writer
                            .write_all(bytes)
                            .map_err(|e| format!("Failed to write '{}': {}", numbered, e))?;
                    }
                }

                new_names.push(numbered);
            }

            if let Some(zip) = source_zip.as_mut() {
                for extra_name in &self.extra_entry_names {
                    let mut entry = zip.by_name(extra_name).map_err(|e| {
                        format!("Failed to locate metadata '{}': {}", extra_name, e)
                    })?;
                    buf.clear();
                    entry
                        .read_to_end(&mut buf)
                        .map_err(|e| format!("Failed to read metadata '{}': {}", extra_name, e))?;

                    writer
                        .start_file(extra_name, meta_options)
                        .map_err(|e| format!("Failed to add metadata '{}': {}", extra_name, e))?;

                    let normalized_extra = extra_name.replace('\\', "/");
                    let file_part = normalized_extra
                        .rsplit('/')
                        .next()
                        .unwrap_or(&normalized_extra);

                    if file_part.eq_ignore_ascii_case("ComicInfo.xml") {
                        let updated = update_comic_info_page_count(&buf, total);
                        writer
                            .write_all(&updated)
                            .map_err(|e| format!("Failed to write '{}': {}", extra_name, e))?;
                    } else {
                        writer
                            .write_all(&buf)
                            .map_err(|e| format!("Failed to write '{}': {}", extra_name, e))?;
                    }
                }
            }

            writer
                .finish()
                .map_err(|e| format!("Failed to finalize CBZ archive: {}", e))?;
            Ok(new_names)
        })();

        let new_names = match write_result {
            Ok(names) => names,
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        };

        // Atomically replace target CBZ on Windows & Unix.
        let had_original = self.path.exists();
        if had_original {
            if bak_path.exists() {
                let _ = fs::remove_file(&bak_path);
            }
            fs::rename(&self.path, &bak_path).map_err(|e| {
                let _ = fs::remove_file(&tmp_path);
                format!("Failed to prepare target CBZ for overwrite: {}", e)
            })?;
        }

        if let Err(e) = fs::rename(&tmp_path, &self.path) {
            if had_original {
                let _ = fs::rename(&bak_path, &self.path);
            }
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed to replace CBZ file: {}", e));
        }

        if had_original {
            let _ = fs::remove_file(&bak_path);
        }

        // Point all pages cleanly to the newly written ZIP entries (releasing any in-memory bytes).
        let archive_path = self.path.clone();
        for (page, new_name) in self.pages.iter_mut().zip(new_names.into_iter()) {
            page.source = PageSource::ZipEntry {
                archive_path: archive_path.clone(),
                entry_name: new_name.clone(),
            };
            page.original_name = new_name;
        }
        self.dirty = false;
        Ok(SaveOutcome::Saved)
    }
}

/// Moves one or more pages (specified as `(cbz_idx, page_idx)` pairs) into `target_cbz`
/// at `target_index`. Preserves relative order of moved pages, materializes bytes for
/// cross-archive moves so saving archives in any order is always safe, and returns the
/// new `(target_cbz, new_page_idx)` positions.
pub fn move_pages_between_archives(
    archives: &mut [CbzArchive],
    sources: &[(usize, usize)],
    target_cbz: usize,
    target_index: usize,
) -> Result<Vec<(usize, usize)>, String> {
    if target_cbz >= archives.len() || sources.is_empty() {
        return Ok(Vec::new());
    }

    // Deduplicate and sort sources in global order.
    let mut sorted: Vec<(usize, usize)> = sources
        .iter()
        .copied()
        .filter(|&(c, p)| c < archives.len() && p < archives[c].pages.len())
        .collect();
    sorted.sort_unstable();
    sorted.dedup();

    if sorted.is_empty() {
        return Ok(Vec::new());
    }

    // Materialize bytes for any page moving into a different archive before mutating anything,
    // so errors leave archives untouched and saving the source archive first stays safe.
    let mut materialized: Vec<Option<Vec<u8>>> = Vec::with_capacity(sorted.len());
    for &(c, p) in &sorted {
        if c != target_cbz {
            let bytes = archives[c].pages[p].read_bytes()?;
            materialized.push(Some(bytes));
        } else {
            materialized.push(None);
        }
    }

    // Compute adjusted target insertion index after removing items earlier in the same archive.
    let removed_before_target = sorted
        .iter()
        .filter(|&&(c, p)| c == target_cbz && p < target_index)
        .count();
    let adjusted_target = target_index.saturating_sub(removed_before_target);

    // Check if this is a no-op (all pages already contiguous right at adjusted_target in target_cbz).
    let is_noop = sorted.iter().enumerate().all(|(offset, &(c, p))| {
        c == target_cbz && p == adjusted_target + offset
    });
    if is_noop {
        return Ok(sorted);
    }

    // Extract pages in reverse order so indices stay valid, then reverse to keep original order.
    let mut extracted: Vec<CbzPage> = Vec::with_capacity(sorted.len());
    for ((c, p), bytes_opt) in sorted.iter().copied().zip(materialized.into_iter()).rev() {
        let mut page = archives[c].pages.remove(p);
        archives[c].dirty = true;
        if let Some(bytes) = bytes_opt {
            page.source = PageSource::InMemory(bytes);
        }
        extracted.push(page);
    }
    extracted.reverse();

    let insert_at = adjusted_target.min(archives[target_cbz].pages.len());
    let moved_len = extracted.len();
    for (offset, page) in extracted.into_iter().enumerate() {
        archives[target_cbz].pages.insert(insert_at + offset, page);
    }
    archives[target_cbz].dirty = true;

    Ok((0..moved_len).map(|offset| (target_cbz, insert_at + offset)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};
    use std::io::Cursor;

    fn make_png_bytes(r: u8, g: u8, b: u8) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(32, 48, Rgb([r, g, b]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn create_test_cbz(path: &Path, entries: &[(&str, Vec<u8>)]) {
        let file = File::create(path).unwrap();
        let mut writer = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in entries {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn natural_sorting_and_macosx_filtering() {
        let dir = tempfile::tempdir().unwrap();
        let cbz_path = dir.path().join("sample.cbz");
        create_test_cbz(
            &cbz_path,
            &[
                ("10.png", make_png_bytes(10, 0, 0)),
                ("2.png", make_png_bytes(2, 0, 0)),
                ("1.png", make_png_bytes(1, 0, 0)),
                ("__MACOSX/._1.png", b"junk".to_vec()),
                (
                    "ComicInfo.xml",
                    b"<ComicInfo><PageCount>3</PageCount></ComicInfo>".to_vec(),
                ),
            ],
        );

        let archive = CbzArchive::open_index(&cbz_path).unwrap();
        assert_eq!(archive.page_count(), 3);
        let names: Vec<&str> = archive
            .pages
            .iter()
            .map(|p| p.original_name.as_str())
            .collect();
        assert_eq!(names, vec!["1.png", "2.png", "10.png"]);
        assert_eq!(archive.extra_entry_names, vec!["ComicInfo.xml"]);
    }

    #[test]
    fn insert_remove_and_save_keeps_sequential_numbering_and_comicinfo_count() {
        let dir = tempfile::tempdir().unwrap();
        let cbz_path = dir.path().join("chapter.cbz");
        let extra_img_path = dir.path().join("inserted.png");

        let p1 = make_png_bytes(255, 0, 0);
        let p2 = make_png_bytes(0, 255, 0);
        let p3 = make_png_bytes(0, 0, 255);
        let p_new = make_png_bytes(255, 255, 0);
        fs::write(&extra_img_path, &p_new).unwrap();

        create_test_cbz(
            &cbz_path,
            &[
                ("001.png", p1.clone()),
                ("002.png", p2.clone()),
                ("003.png", p3.clone()),
                (
                    "ComicInfo.xml",
                    b"<ComicInfo><PageCount>3</PageCount></ComicInfo>".to_vec(),
                ),
            ],
        );

        let mut archive = CbzArchive::open_index(&cbz_path).unwrap();
        assert_eq!(archive.page_count(), 3);

        // Insert a new image at position 1 (between page 1 and page 2).
        archive.insert_image_files(1, &[extra_img_path]).unwrap();
        assert!(archive.dirty);
        assert_eq!(archive.page_count(), 4);

        // Remove original page 2 (now at index 2).
        assert!(archive.remove_page(2));
        assert_eq!(archive.page_count(), 3);

        archive.save().unwrap();
        assert!(!archive.dirty);

        // Re-open from disk and verify sequential filenames, bytes, and ComicInfo.xml PageCount.
        let reloaded = CbzArchive::open_index(&cbz_path).unwrap();
        assert_eq!(reloaded.page_count(), 3);
        let names: Vec<&str> = reloaded
            .pages
            .iter()
            .map(|p| p.original_name.as_str())
            .collect();
        assert_eq!(names, vec!["001.png", "002.png", "003.png"]);
        assert_eq!(reloaded.pages[0].read_bytes().unwrap(), p1);
        assert_eq!(reloaded.pages[1].read_bytes().unwrap(), p_new);
        assert_eq!(reloaded.pages[2].read_bytes().unwrap(), p3);

        let xml_bytes = read_zip_entry_bytes(&cbz_path, "ComicInfo.xml").unwrap();
        let xml = String::from_utf8(xml_bytes).unwrap();
        assert!(xml.contains("<PageCount>3</PageCount>"));
    }

    #[test]
    fn list_cbz_files_sorts_naturally() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Vol 10.cbz", "Vol 2.cbz", "Vol 1.CBZ", "notes.txt"] {
            fs::write(dir.path().join(name), b"").unwrap();
        }
        let files = list_cbz_files(dir.path()).unwrap();
        let names: Vec<&str> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, vec!["Vol 1.CBZ", "Vol 2.cbz", "Vol 10.cbz"]);
    }

    #[test]
    fn move_pages_across_archives_and_save_source_first() {
        let dir = tempfile::tempdir().unwrap();
        let cbz1_path = dir.path().join("ch1.cbz");
        let cbz2_path = dir.path().join("ch2.cbz");

        let a1 = make_png_bytes(10, 0, 0);
        let a2 = make_png_bytes(20, 0, 0);
        let a3 = make_png_bytes(30, 0, 0);
        let b1 = make_png_bytes(0, 10, 0);
        let b2 = make_png_bytes(0, 20, 0);

        create_test_cbz(&cbz1_path, &[("001.png", a1.clone()), ("002.png", a2.clone()), ("003.png", a3.clone())]);
        create_test_cbz(&cbz2_path, &[("001.png", b1.clone()), ("002.png", b2.clone())]);

        let mut archives = vec![
            CbzArchive::open_index(&cbz1_path).unwrap(),
            CbzArchive::open_index(&cbz2_path).unwrap(),
        ];

        // Move pages 1 and 3 (indices 0 and 2) from ch1 into ch2 at index 1 (between b1 and b2).
        let new_pos = move_pages_between_archives(&mut archives, &[(0, 0), (0, 2)], 1, 1).unwrap();
        assert_eq!(new_pos, vec![(1, 1), (1, 2)]);
        assert!(archives[0].dirty);
        assert!(archives[1].dirty);
        assert_eq!(archives[0].page_count(), 1);
        assert_eq!(archives[1].page_count(), 4);

        // Save source archive FIRST, then destination archive — moved bytes must remain intact!
        archives[0].save().unwrap();
        archives[1].save().unwrap();

        let reloaded1 = CbzArchive::open_index(&cbz1_path).unwrap();
        let reloaded2 = CbzArchive::open_index(&cbz2_path).unwrap();
        assert_eq!(reloaded1.page_count(), 1);
        assert_eq!(reloaded1.pages[0].read_bytes().unwrap(), a2);
        assert_eq!(reloaded2.page_count(), 4);
        assert_eq!(reloaded2.pages[0].read_bytes().unwrap(), b1);
        assert_eq!(reloaded2.pages[1].read_bytes().unwrap(), a1);
        assert_eq!(reloaded2.pages[2].read_bytes().unwrap(), a3);
        assert_eq!(reloaded2.pages[3].read_bytes().unwrap(), b2);
    }

    #[test]
    fn saving_empty_cbz_deletes_file() {
        let dir = tempfile::tempdir().unwrap();
        let cbz_path = dir.path().join("empty_soon.cbz");
        create_test_cbz(&cbz_path, &[("001.png", make_png_bytes(50, 100, 150))]);
        assert!(cbz_path.exists());

        let mut archive = CbzArchive::open_index(&cbz_path).unwrap();
        assert!(archive.remove_page(0));
        assert_eq!(archive.page_count(), 0);

        let outcome = archive.save().unwrap();
        assert_eq!(outcome, SaveOutcome::DeletedEmpty);
        assert!(!archive.dirty);
        assert!(!cbz_path.exists());
    }
}
