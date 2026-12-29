use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use eframe::egui;
use image::imageops::FilterType;
use zip::ZipArchive;

use crate::cbz::PageSource;

#[derive(Clone, Copy, Debug)]
pub struct ImageFingerprint {
    pub dhash: u64,
    pub quadrants_rgb: [[u8; 3]; 4],
}

impl ImageFingerprint {
    pub fn hamming_distance(&self, other: &Self) -> u32 {
        (self.dhash ^ other.dhash).count_ones()
    }

    pub fn color_distance(&self, other: &Self) -> u32 {
        let mut total = 0u32;
        for q in 0..4 {
            for c in 0..3 {
                total += self.quadrants_rgb[q][c].abs_diff(other.quadrants_rgb[q][c]) as u32;
            }
        }
        total / 12
    }

    pub fn is_similar(&self, other: &Self, max_hamming: u32) -> bool {
        let hamming = self.hamming_distance(other);
        let color = self.color_distance(other);
        let max_color = 14 + max_hamming * 2;
        hamming <= max_hamming && color <= max_color
    }

    pub fn similarity_percent(&self, other: &Self) -> f32 {
        let h_sim = 1.0 - (self.hamming_distance(other) as f32 / 64.0);
        let c_sim = 1.0 - (self.color_distance(other) as f32 / 255.0);
        ((h_sim * 0.75 + c_sim * 0.25) * 100.0).clamp(0.0, 100.0)
    }
}

pub fn compute_fingerprint(bytes: &[u8]) -> Result<ImageFingerprint, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("Decode error: {}", e))?;

    // 9x8 grayscale for 64-bit horizontal difference hash (dHash).
    let gray = img.resize_exact(9, 8, FilterType::Triangle).to_luma8();
    let mut dhash = 0u64;
    let mut bit = 0u32;
    for y in 0..8 {
        for x in 0..8 {
            let left = gray.get_pixel(x, y)[0];
            let right = gray.get_pixel(x + 1, y)[0];
            if left > right {
                dhash |= 1u64 << bit;
            }
            bit += 1;
        }
    }

    // 2x2 RGB average quadrants to distinguish different solid/minimal pages.
    let small_rgb = img.resize_exact(2, 2, FilterType::Triangle).to_rgb8();
    let mut quadrants_rgb = [[0u8; 3]; 4];
    for (idx, pixel) in small_rgb.pixels().take(4).enumerate() {
        quadrants_rgb[idx] = pixel.0;
    }

    Ok(ImageFingerprint {
        dhash,
        quadrants_rgb,
    })
}

struct ScanResult {
    generation: u64,
    page_id: u64,
    fingerprint: Option<ImageFingerprint>,
}

pub struct SimilarityScanner {
    cache: HashMap<u64, ImageFingerprint>,
    generation: Arc<AtomicU64>,
    rx: Option<mpsc::Receiver<ScanResult>>,
    pub total_to_scan: usize,
    pub scanned_so_far: usize,
    pub scanning: bool,
}

impl SimilarityScanner {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            generation: Arc::new(AtomicU64::new(1)),
            rx: None,
            total_to_scan: 0,
            scanned_so_far: 0,
            scanning: false,
        }
    }

    pub fn clear(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.cache.clear();
        self.rx = None;
        self.total_to_scan = 0;
        self.scanned_so_far = 0;
        self.scanning = false;
    }

    pub fn remove_page(&mut self, page_id: u64) {
        self.cache.remove(&page_id);
    }

    pub fn get(&self, page_id: u64) -> Option<ImageFingerprint> {
        self.cache.get(&page_id).copied()
    }

    pub fn start_scan(&mut self, ctx: egui::Context, items: Vec<(u64, PageSource)>) {
        let missing: VecDeque<(u64, PageSource)> = items
            .into_iter()
            .filter(|(id, _)| !self.cache.contains_key(id))
            .collect();

        let next_gen = self.generation.fetch_add(1, Ordering::Relaxed) + 1;

        if missing.is_empty() {
            self.rx = None;
            self.total_to_scan = 0;
            self.scanned_so_far = 0;
            self.scanning = false;
            return;
        }

        self.total_to_scan = missing.len();
        self.scanned_so_far = 0;
        self.scanning = true;

        let queue = Arc::new(Mutex::new(missing));
        let (tx, rx) = mpsc::channel::<ScanResult>();
        self.rx = Some(rx);

        let worker_count = thread::available_parallelism()
            .map(|n| n.get().clamp(2, 6))
            .unwrap_or(4)
            .min(self.total_to_scan);

        for _ in 0..worker_count {
            let queue_ref = Arc::clone(&queue);
            let gen_ref = Arc::clone(&self.generation);
            let tx_ref = tx.clone();
            let ctx_ref = ctx.clone();

            thread::spawn(move || {
                let mut cached_zip: Option<(PathBuf, ZipArchive<File>)> = None;
                let mut batch_counter = 0usize;

                loop {
                    if gen_ref.load(Ordering::Relaxed) != next_gen {
                        break;
                    }
                    let job = {
                        let Ok(mut guard) = queue_ref.lock() else {
                            break;
                        };
                        guard.pop_front()
                    };
                    let Some((page_id, source)) = job else {
                        break;
                    };

                    let fp = read_bytes_cached(&source, &mut cached_zip)
                        .and_then(|bytes| compute_fingerprint(&bytes))
                        .ok();

                    if gen_ref.load(Ordering::Relaxed) != next_gen {
                        break;
                    }

                    if tx_ref
                        .send(ScanResult {
                            generation: next_gen,
                            page_id,
                            fingerprint: fp,
                        })
                        .is_err()
                    {
                        break;
                    }

                    batch_counter += 1;
                    if batch_counter % 4 == 0 {
                        ctx_ref.request_repaint();
                    }
                }
                // Drop ZIP handle explicitly and wake UI for final batch.
                drop(cached_zip);
                ctx_ref.request_repaint();
            });
        }
    }

    /// Drains completed fingerprints. Returns true if any new results arrived.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let current_gen = self.generation.load(Ordering::Relaxed);
        let mut updated = false;

        loop {
            match rx.try_recv() {
                Ok(res) => {
                    if res.generation != current_gen {
                        continue;
                    }
                    if let Some(fp) = res.fingerprint {
                        self.cache.insert(res.page_id, fp);
                    }
                    self.scanned_so_far += 1;
                    updated = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scanning = false;
                    self.rx = None;
                    updated = true;
                    break;
                }
            }
        }

        if self.scanning && self.scanned_so_far >= self.total_to_scan {
            self.scanning = false;
            self.rx = None;
        }
        updated
    }
}

fn read_bytes_cached(
    source: &PageSource,
    cached_zip: &mut Option<(PathBuf, ZipArchive<File>)>,
) -> Result<Vec<u8>, String> {
    match source {
        PageSource::InMemory(bytes) => Ok(bytes.clone()),
        PageSource::ZipEntry {
            archive_path,
            entry_name,
        } => {
            let need_open = match cached_zip {
                Some((path, _)) => path != archive_path,
                None => true,
            };
            if need_open {
                let file = File::open(archive_path)
                    .map_err(|e| format!("Failed to open '{}': {}", archive_path.display(), e))?;
                let archive = ZipArchive::new(file)
                    .map_err(|e| format!("Failed to read CBZ '{}': {}", archive_path.display(), e))?;
                *cached_zip = Some((archive_path.clone(), archive));
            }
            let (_, archive) = cached_zip.as_mut().unwrap();
            let mut entry = archive
                .by_name(entry_name)
                .map_err(|e| format!("Entry '{}' not found: {}", entry_name, e))?;
            let mut bytes = Vec::with_capacity(entry.size() as usize);
            entry
                .read_to_end(&mut bytes)
                .map_err(|e| format!("Failed to read '{}': {}", entry_name, e))?;
            Ok(bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};
    use std::io::Cursor;

    fn make_pattern_png(seed: u8, invert: bool) -> Vec<u8> {
        let img = ImageBuffer::from_fn(64, 64, |x, y| {
            let v = ((x * 4 + y * 2) as u8).wrapping_add(seed);
            if invert {
                Rgb([255 - v, v / 2, 200])
            } else {
                Rgb([v, 255 - v, 40])
            }
        });
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn similar_images_match_and_distinct_images_do_not() {
        let a = compute_fingerprint(&make_pattern_png(0, false)).unwrap();
        let a_near = compute_fingerprint(&make_pattern_png(4, false)).unwrap();
        let b = compute_fingerprint(&make_pattern_png(0, true)).unwrap();

        assert!(a.is_similar(&a_near, 10));
        assert!(a.similarity_percent(&a_near) > 90.0);
        assert!(!a.is_similar(&b, 10));
    }
}
