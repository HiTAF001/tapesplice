//! Background frame extraction (strip thumbnails and monitor preview) and bounded texture cache.

use crate::engine::picture_filter;
use crate::ff::{command, Codec, Tools};
use crate::plan::Target;
use crate::probe::{Clip, Color, Light};
use eframe::egui;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Condvar, Mutex};

const MAX_CACHE: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrameKey {
    pub path: PathBuf,
    pub ms: u64,
    pub height: u32,
}

#[derive(Clone)]
struct FrameReq {
    key: FrameKey,
    clip: Clip,
    time_s: f64,
    w: u32,
    h: u32,
    fast_seek: bool,
}

struct FrameMsg {
    key: FrameKey,
    is_monitor: bool,
    hdr: bool,
    image: Option<egui::ColorImage>,
}

struct Cached {
    tex: Option<egui::TextureHandle>,
    hdr: bool,
    stamp: u64,
}

struct ThumbQueue {
    items: VecDeque<FrameReq>,
    stop: bool,
}

struct MonitorSlot {
    latest: Option<FrameReq>,
    stop: bool,
}

pub struct FrameCache {
    thumb_q: Arc<(Mutex<ThumbQueue>, Condvar)>,
    monitor_slot: Arc<(Mutex<MonitorSlot>, Condvar)>,
    placebo: Arc<AtomicBool>,
    rx: mpsc::Receiver<FrameMsg>,
    cache: HashMap<FrameKey, Cached>,
    pending_thumbs: HashSet<FrameKey>,
    pending_monitor: Option<FrameKey>,
    last_monitor: HashMap<PathBuf, egui::TextureHandle>,
    stamp: u64,
    _workers: Vec<std::thread::JoinHandle<()>>,
}

/// Compute exact even `(w, h)` preserving `display` aspect ratio inside `(max_w, max_h)`.
pub fn exact_size(display: (u32, u32), max_w: u32, max_h: u32) -> (u32, u32) {
    let (dw, dh) = (display.0.max(2) as f64, display.1.max(2) as f64);
    let mw = max_w.max(2) as f64;
    let mh = max_h.max(2) as f64;
    let k = (mw / dw).min(mh / dh).min(1.0);
    let even = |v: f64, lim: u32| (((v / 2.0).round() as u32) * 2).clamp(2, (lim & !1).max(2));
    (even(dw * k, max_w.max(2)), even(dh * k, max_h.max(2)))
}

fn decode_frame(tools: &Tools, req: &FrameReq, placebo: bool) -> Option<egui::ColorImage> {
    let c = &req.clip;
    let max_t = (c.duration - c.fps.step().max(0.05)).max(0.0);
    let t = req.time_s.clamp(0.0, max_t);
    let use_placebo = c.color.light != Light::Sdr && placebo;

    let vf = if use_placebo {
        let target = Target {
            codec: Codec::H264,
            ten_bit: false,
            w: req.w,
            h: req.h,
            rotation: 0,
            fps: c.fps,
            color: Color::sdr(),
            steady: true,
            audio: None,
        };
        format!("{},format=rgba", picture_filter(c, &target, req.w, req.h, true))
    } else {
        format!("scale={}:{},format=rgba", req.w, req.h)
    };

    let mut cmd = command(&tools.ffmpeg);
    cmd.args(["-nostdin", "-v", "error"]);
    if use_placebo {
        cmd.args(["-init_hw_device", "vulkan"]);
    }
    if req.fast_seek {
        cmd.arg("-noaccurate_seek");
    }
    cmd.args(["-ss", &format!("{t:.3}"), "-i"])
        .arg(&c.path)
        .args(["-frames:v", "1", "-vf", &vf, "-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let out = cmd.output().ok()?;
    let need = (req.w as usize) * (req.h as usize) * 4;
    if !out.status.success() || out.stdout.len() < need {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [req.w as usize, req.h as usize],
        &out.stdout[..need],
    ))
}

impl FrameCache {
    pub fn new(ctx: egui::Context, tools: Tools, placebo: bool) -> FrameCache {
        let thumb_q = Arc::new((
            Mutex::new(ThumbQueue { items: VecDeque::new(), stop: false }),
            Condvar::new(),
        ));
        let monitor_slot = Arc::new((
            Mutex::new(MonitorSlot { latest: None, stop: false }),
            Condvar::new(),
        ));
        let placebo_flag = Arc::new(AtomicBool::new(placebo));
        let (tx, rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(3);

        // Two workers for strip thumbnails.
        for _ in 0..2 {
            let q = thumb_q.clone();
            let t = tools.clone();
            let p = placebo_flag.clone();
            let tx = tx.clone();
            let ctx = ctx.clone();
            workers.push(std::thread::spawn(move || loop {
                let req = {
                    let (lock, cv) = &*q;
                    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while !guard.stop && guard.items.is_empty() {
                        guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                    }
                    if guard.stop {
                        return;
                    }
                    guard.items.pop_front()
                };
                if let Some(req) = req {
                    let hdr = req.clip.color.light != Light::Sdr;
                    let image = decode_frame(&t, &req, p.load(Relaxed));
                    let _ = tx.send(FrameMsg { key: req.key, is_monitor: false, hdr, image });
                    ctx.request_repaint();
                }
            }));
        }

        // One separate worker for the monitor that always takes only the newest request.
        {
            let slot = monitor_slot.clone();
            let t = tools;
            let p = placebo_flag.clone();
            let tx = tx;
            let ctx = ctx;
            workers.push(std::thread::spawn(move || loop {
                let req = {
                    let (lock, cv) = &*slot;
                    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while !guard.stop && guard.latest.is_none() {
                        guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                    }
                    if guard.stop {
                        return;
                    }
                    guard.latest.take()
                };
                if let Some(req) = req {
                    let hdr = req.clip.color.light != Light::Sdr;
                    let image = decode_frame(&t, &req, p.load(Relaxed));
                    let _ = tx.send(FrameMsg { key: req.key, is_monitor: true, hdr, image });
                    ctx.request_repaint();
                }
            }));
        }

        FrameCache {
            thumb_q,
            monitor_slot,
            placebo: placebo_flag,
            rx,
            cache: HashMap::new(),
            pending_thumbs: HashSet::new(),
            pending_monitor: None,
            last_monitor: HashMap::new(),
            stamp: 0,
            _workers: workers,
        }
    }

    /// Update libplacebo availability after `Caps::detect`; drops any HDR frames decoded before it.
    pub fn set_placebo(&mut self, placebo: bool) {
        let prev = self.placebo.swap(placebo, Relaxed);
        if prev != placebo && placebo {
            self.cache.retain(|_, v| !v.hdr);
            self.last_monitor.clear();
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            if msg.is_monitor {
                if self.pending_monitor.as_ref() == Some(&msg.key) {
                    self.pending_monitor = None;
                }
            } else {
                self.pending_thumbs.remove(&msg.key);
            }
            self.stamp += 1;
            let tex = msg.image.map(|img| {
                let name = format!("f:{}:{}:{}", msg.key.path.display(), msg.key.ms, msg.key.height);
                ctx.load_texture(name, img, egui::TextureOptions::LINEAR)
            });
            if msg.is_monitor {
                if let Some(t) = &tex {
                    self.last_monitor.insert(msg.key.path.clone(), t.clone());
                }
            }
            self.cache.insert(msg.key, Cached { tex, hdr: msg.hdr, stamp: self.stamp });
        }
        self.evict();
    }

    fn evict(&mut self) {
        while self.cache.len() > MAX_CACHE {
            let oldest = self
                .cache
                .iter()
                .min_by_key(|(_, v)| v.stamp)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                self.cache.remove(&k);
            } else {
                break;
            }
        }
    }

    pub fn is_busy(&self) -> bool {
        !self.pending_thumbs.is_empty() || self.pending_monitor.is_some()
    }

    /// Get or request a strip thumbnail at `time_s` with target `height`.
    pub fn get_thumb(&mut self, clip: &Clip, time_s: f64, height: u32) -> Option<(egui::TextureId, [usize; 2])> {
        let (w, h) = exact_size(clip.display(), 512, height);
        let ms = (time_s.max(0.0) * 1000.0).round() as u64;
        let key = FrameKey { path: clip.path.clone(), ms, height: h };
        if let Some(entry) = self.cache.get_mut(&key) {
            self.stamp += 1;
            entry.stamp = self.stamp;
            return entry.tex.as_ref().map(|t| (t.id(), t.size()));
        }
        if !self.pending_thumbs.contains(&key) {
            self.pending_thumbs.insert(key.clone());
            let req = FrameReq {
                key,
                clip: clip.clone(),
                time_s,
                w,
                h,
                fast_seek: true,
            };
            let (lock, cv) = &*self.thumb_q;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            if guard.items.len() > 160 {
                if let Some(dropped) = guard.items.pop_front() {
                    self.pending_thumbs.remove(&dropped.key);
                }
            }
            guard.items.push_back(req);
            cv.notify_one();
        }
        None
    }

    /// Get or request a monitor frame at `time_s` fitting inside `(max_w, max_h)`.
    /// Falls back to the last decoded frame of the same clip while a new scrub frame is decoding.
    pub fn get_monitor(
        &mut self,
        clip: &Clip,
        time_s: f64,
        max_w: u32,
        max_h: u32,
    ) -> Option<(egui::TextureId, [usize; 2])> {
        // Quantize box slightly so tiny window drags do not re-decode unnecessarily.
        let qmax_w = ((max_w.max(64) / 16) * 16).max(64);
        let qmax_h = ((max_h.max(64) / 16) * 16).max(64);
        let (w, h) = exact_size(clip.display(), qmax_w, qmax_h);
        let ms = (time_s.max(0.0) * 1000.0).round() as u64;
        let key = FrameKey { path: clip.path.clone(), ms, height: h };

        if let Some(entry) = self.cache.get_mut(&key) {
            self.stamp += 1;
            entry.stamp = self.stamp;
            if let Some(t) = &entry.tex {
                self.last_monitor.insert(clip.path.clone(), t.clone());
                return Some((t.id(), t.size()));
            }
            return self.last_monitor.get(&clip.path).map(|t| (t.id(), t.size()));
        }

        if self.pending_monitor.as_ref() != Some(&key) {
            self.pending_monitor = Some(key.clone());
            let req = FrameReq {
                key,
                clip: clip.clone(),
                time_s,
                w,
                h,
                fast_seek: false,
            };
            let (lock, cv) = &*self.monitor_slot;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.latest = Some(req);
            cv.notify_one();
        }

        self.last_monitor.get(&clip.path).map(|t| (t.id(), t.size()))
    }
}

impl Drop for FrameCache {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.thumb_q;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.stop = true;
            cv.notify_all();
        }
        {
            let (lock, cv) = &*self.monitor_slot;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.stop = true;
            cv.notify_all();
        }
    }
}
