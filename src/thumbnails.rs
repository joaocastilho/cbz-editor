use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, RwLock};
use std::thread;

use eframe::egui;
use image::imageops::FilterType;
use zip::ZipArchive;

use crate::cbz::PageSource;

const THUMB_MAX_DIM: u32 = 360;
const MAX_CACHED_TEXTURES: usize = 360;
const MAX_UPLOADS_PER_FRAME: usize = 4;

struct ThumbJob {
    generation: u64,
    page_id: u64,
    source: PageSource,
}

struct ThumbResult {
    generation: u64,
    page_id: u64,
    outcome: Option<Result<DecodedThumb, String>>,
}

struct DecodedThumb {
    color_image: egui::ColorImage,
    original_size: (u32, u32),
}

pub enum ThumbEntry {
    Loading,
    Ready {
        texture: egui::TextureHandle,
        original_size: (u32, u32),
        last_used: u64,
    },
    Error(String),
}

pub struct ThumbnailManager {
    queue: Arc<(Mutex<VecDeque<ThumbJob>>, Condvar)>,
    wanted: Arc<Mutex<HashSet<u64>>>,
    io_lock: Arc<RwLock<()>>,
    rx: mpsc::Receiver<ThumbResult>,
    generation: Arc<AtomicU64>,
    entries: HashMap<u64, ThumbEntry>,
    queued: HashSet<u64>,
    tick: u64,
}

impl ThumbnailManager {
    pub fn new(ctx: egui::Context) -> Self {
        let queue: Arc<(Mutex<VecDeque<ThumbJob>>, Condvar)> =
            Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let wanted: Arc<Mutex<HashSet<u64>>> = Arc::new(Mutex::new(HashSet::new()));
        let io_lock: Arc<RwLock<()>> = Arc::new(RwLock::new(()));
        let (tx, rx) = mpsc::channel::<ThumbResult>();
        let generation = Arc::new(AtomicU64::new(1));

        let worker_count = thread::available_parallelism()
            .map(|n| n.get().clamp(2, 6))
            .unwrap_or(4);

        for _ in 0..worker_count {
            let queue_ref = Arc::clone(&queue);
            let wanted_ref = Arc::clone(&wanted);
            let io_lock_ref = Arc::clone(&io_lock);
            let tx_ref = tx.clone();
            let gen_ref = Arc::clone(&generation);
            let ctx_ref = ctx.clone();

            thread::spawn(move || {
                // Keep the last opened ZIP archive handle while actively draining jobs so
                // consecutive pages in the same CBZ don't re-parse the ZIP central directory.
                // Always dropped before blocking/idling so Windows saves never hit file locks.
                let mut cached_zip: Option<(PathBuf, ZipArchive<File>)> = None;

                loop {
                    let job = {
                        let (lock, cvar) = &*queue_ref;
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while guard.is_empty() {
                            cached_zip = None;
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        guard.pop_front()
                    };

                    let Some(job) = job else { continue };
                    let current_gen = gen_ref.load(Ordering::Relaxed);
                    if job.generation != current_gen {
                        cached_zip = None;
                        continue;
                    }

                    let still_wanted = wanted_ref
                        .lock()
                        .map(|w| w.contains(&job.page_id))
                        .unwrap_or(true);
                    if !still_wanted {
                        let _ = tx_ref.send(ThumbResult {
                            generation: job.generation,
                            page_id: job.page_id,
                            outcome: None,
                        });
                        continue;
                    }

                    // Hold shared read lock while reading bytes from disk/ZIP.
                    let bytes_res = {
                        let _io_guard = io_lock_ref.read().ok();
                        read_source_bytes(&job.source, &mut cached_zip)
                    };

                    // Drop cached ZIP handle immediately if queue is drained so file handles aren't held open.
                    if let Ok(guard) = queue_ref.0.lock() {
                        if guard.is_empty() {
                            cached_zip = None;
                        }
                    }

                    let outcome = bytes_res.and_then(|bytes| decode_thumbnail(&bytes));

                    if job.generation != gen_ref.load(Ordering::Relaxed) {
                        continue;
                    }

                    if tx_ref
                        .send(ThumbResult {
                            generation: job.generation,
                            page_id: job.page_id,
                            outcome: Some(outcome),
                        })
                        .is_err()
                    {
                        break;
                    }
                    ctx_ref.request_repaint();
                }
            });
        }

        Self {
            queue,
            wanted,
            io_lock,
            rx,
            generation,
            entries: HashMap::new(),
            queued: HashSet::new(),
            tick: 1,
        }
    }

    pub fn clear(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = self.queue.0.lock() {
            guard.clear();
        }
        if let Ok(mut w) = self.wanted.lock() {
            w.clear();
        }
        while self.rx.try_recv().is_ok() {}
        self.entries.clear();
        self.queued.clear();
    }

    /// Update the set of page IDs currently visible (plus prefetch buffer).
    /// Also evicts least-recently-used textures when the cache exceeds the cap.
    pub fn begin_frame(&mut self, visible_ids: &HashSet<u64>) {
        self.tick = self.tick.wrapping_add(1);
        if let Ok(mut w) = self.wanted.lock() {
            *w = visible_ids.clone();
        }

        // Remove stale Loading placeholders for pages that scrolled away and are no longer queued.
        self.entries.retain(|id, entry| {
            if matches!(entry, ThumbEntry::Loading) && !visible_ids.contains(id) && !self.queued.contains(id) {
                false
            } else {
                true
            }
        });

        let ready_count = self
            .entries
            .values()
            .filter(|e| matches!(e, ThumbEntry::Ready { .. }))
            .count();

        if ready_count > MAX_CACHED_TEXTURES {
            let mut evictable: Vec<(u64, u64)> = self
                .entries
                .iter()
                .filter_map(|(&id, entry)| match entry {
                    ThumbEntry::Ready { last_used, .. } if !visible_ids.contains(&id) => {
                        Some((id, *last_used))
                    }
                    _ => None,
                })
                .collect();

            evictable.sort_by_key(|&(_, last_used)| last_used);
            let to_remove = ready_count.saturating_sub(MAX_CACHED_TEXTURES);
            for (id, _) in evictable.into_iter().take(to_remove) {
                self.entries.remove(&id);
            }
        }
    }

    pub fn request(&mut self, page_id: u64, source: &PageSource) {
        if let Some(ThumbEntry::Ready { last_used, .. }) = self.entries.get_mut(&page_id) {
            *last_used = self.tick;
            return;
        }
        if self.entries.contains_key(&page_id) || self.queued.contains(&page_id) {
            return;
        }

        self.queued.insert(page_id);
        self.entries.insert(page_id, ThumbEntry::Loading);

        let current_gen = self.generation.load(Ordering::Relaxed);
        if let Ok(mut guard) = self.queue.0.lock() {
            guard.push_back(ThumbJob {
                generation: current_gen,
                page_id,
                source: source.clone(),
            });
            self.queue.1.notify_one();
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let current_gen = self.generation.load(Ordering::Relaxed);
        let mut uploaded = 0usize;

        while uploaded < MAX_UPLOADS_PER_FRAME {
            let Ok(res) = self.rx.try_recv() else {
                break;
            };
            if res.generation != current_gen {
                continue;
            }
            self.queued.remove(&res.page_id);
            match res.outcome {
                None => {
                    if matches!(self.entries.get(&res.page_id), Some(ThumbEntry::Loading)) {
                        self.entries.remove(&res.page_id);
                    }
                }
                Some(Ok(decoded)) => {
                    let texture = ctx.load_texture(
                        format!("thumb_{}_{}", res.generation, res.page_id),
                        decoded.color_image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.entries.insert(
                        res.page_id,
                        ThumbEntry::Ready {
                            texture,
                            original_size: decoded.original_size,
                            last_used: self.tick,
                        },
                    );
                    uploaded += 1;
                }
                Some(Err(err)) => {
                    self.entries.insert(res.page_id, ThumbEntry::Error(err));
                }
            }
        }

        // If we hit the per-frame upload budget, request another frame immediately so remaining
        // decoded thumbnails upload on the next frame without causing a scroll stutter.
        if uploaded >= MAX_UPLOADS_PER_FRAME {
            ctx.request_repaint();
        }
    }

    pub fn get(&self, page_id: u64) -> Option<&ThumbEntry> {
        self.entries.get(&page_id)
    }

    pub fn remove(&mut self, page_id: u64) {
        self.entries.remove(&page_id);
        self.queued.remove(&page_id);
    }

    /// Clears queued jobs and acquires exclusive I/O lock while saving a CBZ so no worker
    /// holds a file handle to it on Windows.
    pub fn with_io_pause<R>(&mut self, f: impl FnOnce() -> R) -> R {
        self.generation.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = self.queue.0.lock() {
            guard.clear();
        }
        self.queued.clear();
        self.entries
            .retain(|_, entry| !matches!(entry, ThumbEntry::Loading));
        let _guard = self.io_lock.write().ok();
        f()
    }

    pub fn cached_count(&self) -> usize {
        self.entries
            .values()
            .filter(|e| matches!(e, ThumbEntry::Ready { .. }))
            .count()
    }
}

fn read_source_bytes(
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
                Some((cached_path, _)) => cached_path != archive_path,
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

fn decode_thumbnail(bytes: &[u8]) -> Result<DecodedThumb, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("Decode error: {}", e))?;
    let original_size = (img.width(), img.height());
    let thumb = if img.width() > THUMB_MAX_DIM || img.height() > THUMB_MAX_DIM {
        img.resize(THUMB_MAX_DIM, THUMB_MAX_DIM, FilterType::Triangle)
    } else {
        img
    };
    let rgba = thumb.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Ok(DecodedThumb {
        color_image,
        original_size,
    })
}

pub fn decode_full_image(
    ctx: &egui::Context,
    page_id: u64,
    bytes: &[u8],
) -> Result<(egui::TextureHandle, (u32, u32)), String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("Decode error: {}", e))?;
    let original_size = (img.width(), img.height());
    let display = if img.width() > 2048 || img.height() > 2048 {
        img.resize(2048, 2048, FilterType::Triangle)
    } else {
        img
    };
    let rgba = display.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    let texture = ctx.load_texture(
        format!("preview_{}", page_id),
        color_image,
        egui::TextureOptions::LINEAR,
    );
    Ok((texture, original_size))
}
