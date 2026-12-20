//! Lädt Dateisymbole und Miniaturansichten im Hintergrund und hält sie als Texturen vor.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions, Vec2};

use crate::model::Entry;
use crate::shell::{self, RgbaImage};

type Key = (String, u32);

struct Request {
    key: Key,
    path: PathBuf,
    icon_only: bool,
}

enum Slot {
    Pending,
    Ready(TextureHandle),
    Failed,
}

pub struct IconCache {
    map: HashMap<Key, (Slot, u64)>,
    queue: Arc<(Mutex<Vec<Request>>, Condvar)>,
    rx: Receiver<(Key, Option<RgbaImage>)>,
    frame: u64,
}

const WORKERS: usize = 3;
const MAX_QUEUE: usize = 300;
const MAX_TEXTURES: usize = 1200;

impl IconCache {
    pub fn new(ctx: &Context) -> Self {
        let queue: Arc<(Mutex<Vec<Request>>, Condvar)> = Arc::default();
        let (tx, rx) = channel();
        for _ in 0..WORKERS {
            let (queue, tx, ctx): (_, Sender<_>, _) = (queue.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                shell::init_com();
                loop {
                    let req = {
                        let mut q = queue.0.lock().unwrap();
                        loop {
                            // Neueste Anfrage zuerst: das ist, was gerade sichtbar ist.
                            if let Some(r) = q.pop() {
                                break r;
                            }
                            q = queue.1.wait(q).unwrap();
                        }
                    };
                    let img = shell::load_image(&req.path, req.key.1 as i32, req.icon_only);
                    if tx.send((req.key, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { map: HashMap::new(), queue, rx, frame: 0 }
    }

    /// Einmal pro Bild: fertige Bilder übernehmen, alte Texturen freigeben.
    pub fn begin_frame(&mut self, ctx: &Context) {
        self.frame += 1;
        while let Ok((key, img)) = self.rx.try_recv() {
            let slot = match img {
                Some(i) => {
                    let image = ColorImage::from_rgba_premultiplied(i.size, &i.data);
                    Slot::Ready(ctx.load_texture(&key.0, image, TextureOptions::LINEAR))
                }
                None => Slot::Failed,
            };
            self.map.insert(key, (slot, self.frame));
        }
        if self.map.len() > MAX_TEXTURES {
            let limit = self.frame.saturating_sub(120);
            self.map.retain(|_, (slot, used)| matches!(slot, Slot::Pending) || *used > limit);
        }
    }

    /// `px` ist die Zielgröße in echten Pixeln.
    pub fn get(&mut self, e: &Entry, px: u32) -> Option<(TextureId, Vec2)> {
        let px = [16, 20, 24, 32, 40, 48, 64, 96, 128, 192, 256, 512].into_iter().find(|&s| s >= px).unwrap_or(512);
        let thumbnail = px >= 40 && !e.offline;
        let key: Key = if thumbnail || e.has_own_icon() {
            (format!("{}|{}", e.path.display(), e.modified), px)
        } else {
            (format!("*.{}", e.ext), px)
        };
        let frame = self.frame;
        if let Some((slot, used)) = self.map.get_mut(&key) {
            *used = frame;
            return match slot {
                Slot::Ready(t) => Some((t.id(), t.resolution_vec2())),
                _ => None,
            };
        }
        self.map.insert(key.clone(), (Slot::Pending, frame));
        let mut q = self.queue.0.lock().unwrap();
        q.push(Request { key, path: e.path.clone(), icon_only: !thumbnail });
        if q.len() > MAX_QUEUE {
            // Längst weggescrollt: verwerfen, wird bei Bedarf neu angefragt.
            for old in q.drain(..MAX_QUEUE / 2) {
                self.map.remove(&old.key);
            }
        }
        self.queue.1.notify_one();
        None
    }
}
