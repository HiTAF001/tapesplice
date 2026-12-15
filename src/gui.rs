//! Editing-bench desktop window for Ekyeri (eframe/egui 0.31).

use crate::engine::{self, Event, Report};
use crate::ff::{Caps, Encoder, Tools};
use crate::frames::FrameCache;
use crate::i18n::{
    checking_sentence, done_sentence, fmt_bytes, fmt_hms, fmt_timecode, light_label, picture_label,
    progress_sentence, sound_label, summary_sentence, unreadable_sentence, why_sentence, Lang,
    SavedSettings,
};
use crate::plan::{plan, Mode, Options, Plan, Take};
use crate::probe::{probe, Clip};
use crate::shorts;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Key, Layout, Margin, Pos2, Rect, Response, RichText, Sense, Shadow, Stroke, StrokeKind,
    TextStyle, Vec2, ViewportCommand,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

// Editing bench palette — no other hues anywhere.
const TABLE: Color32 = Color32::from_rgb(0xBD, 0xBF, 0xBA);
const WELL: Color32 = Color32::from_rgb(0xA6, 0xA9, 0xA3);
const INK: Color32 = Color32::from_rgb(0x19, 0x1A, 0x18);
const INK2: Color32 = Color32::from_rgb(0x50, 0x53, 0x4D);
const TAPE: Color32 = Color32::from_rgb(0xF1, 0xF1, 0xEC);
const RED: Color32 = Color32::from_rgb(0xC4, 0x30, 0x1C);
const DIM: Color32 = Color32::from_rgba_premultiplied(0x19 / 2, 0x1A / 2, 0x18 / 2, 130);

const MIN_STRIP_W: f32 = 70.0;
const STRIP_GAP: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RightPanel {
    Sheet,
    Settings,
    Short,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrubDrag {
    None,
    Playhead,
    CutIn,
    CutOut,
}

enum UiMsg {
    CapsReady(Caps),
    ProbeDone { clips: Vec<Clip>, failed: Vec<String> },
    JobEvent(Event),
    PickedAddFiles(Vec<PathBuf>),
    PickedFfmpegDir(PathBuf),
    PickedJoinOut(PathBuf),
    PickedShortOut(PathBuf),
    DialogClosed,
}

struct RunningJob {
    is_short: bool,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    done: f64,
    at: f64,
    left: Option<f64>,
    take: usize,
    checking: Option<f64>,
}

enum FinishState {
    None,
    Done { report: Report, is_short: bool },
    Failed(String),
}

struct ShotState {
    path: PathBuf,
    idle_since: Option<Instant>,
    requested: bool,
    frames_after_ready: u32,
}

struct App {
    lang: Lang,
    saved: SavedSettings,
    tools: Option<Tools>,
    caps: Option<Caps>,
    caps_loading: bool,
    frames: Option<FrameCache>,

    takes: Vec<Take>,
    options: Options,
    plan: Option<Plan>,
    free_bytes: Option<u64>,
    selected: usize,
    playhead: f64,
    short_pos: f64,

    right_panel: RightPanel,
    scrub_drag: ScrubDrag,
    dragging_clip: Option<usize>,

    probing: usize,
    dialog_open: bool,
    unreadable: Vec<String>,
    pending_initial: Vec<PathBuf>,

    job: Option<RunningJob>,
    finish: FinishState,
    closing_since: Option<Instant>,

    tx: mpsc::Sender<UiMsg>,
    rx: mpsc::Receiver<UiMsg>,

    shot: Option<ShotState>,
    initial_view: Option<RightPanel>,
}

pub fn run(initial_files: Vec<String>) -> i32 {
    let paths: Vec<PathBuf> = initial_files.into_iter().map(PathBuf::from).collect();
    let viewport = egui::ViewportBuilder::default()
        .with_title("ekyeri")
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([900.0, 600.0])
        .with_drag_and_drop(true);
    let options = eframe::NativeOptions { viewport, ..Default::default() };

    match eframe::run_native(
        "ekyeri",
        options,
        Box::new(move |cc| {
            setup_style(&cc.egui_ctx);
            Ok(Box::new(App::new(cc.egui_ctx.clone(), paths)))
        }),
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ekyeri: {e}");
            1
        }
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut loaded = Vec::new();
    for (name, path) in [
        ("bahnschrift", r"C:\Windows\Fonts\bahnschrift.ttf"),
        ("segoeui", r"C:\Windows\Fonts\segoeui.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
            loaded.push(name.to_owned());
        }
    }
    if !loaded.is_empty() {
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
            for name in loaded.into_iter().rev() {
                fam.insert(0, name);
            }
        }
    }
    ctx.set_fonts(fonts);

    ctx.style_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::proportional(13.0));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(13.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(20.0));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0));

        let mut v = egui::Visuals::light();
        v.window_corner_radius = CornerRadius::ZERO;
        v.menu_corner_radius = CornerRadius::ZERO;
        v.window_shadow = Shadow::NONE;
        v.popup_shadow = Shadow::NONE;
        v.panel_fill = TABLE;
        v.window_fill = TABLE;
        v.extreme_bg_color = TAPE;
        v.faint_bg_color = WELL;
        v.override_text_color = Some(INK);
        v.selection.bg_fill = INK;
        v.selection.stroke = stroke(1.0, TAPE);

        let flat = |bg: Color32, fg: Color32, border: Color32| egui::style::WidgetVisuals {
            bg_fill: bg,
            weak_bg_fill: bg,
            bg_stroke: stroke(1.0, border),
            corner_radius: CornerRadius::ZERO,
            fg_stroke: stroke(1.0, fg),
            expansion: 0.0,
        };
        v.widgets.noninteractive = flat(TABLE, INK, INK);
        v.widgets.inactive = flat(TAPE, INK, INK);
        v.widgets.hovered = flat(INK, TAPE, INK);
        v.widgets.active = flat(INK, TAPE, INK);
        v.widgets.open = flat(TAPE, INK, INK);

        style.visuals = v;
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
    });
}

impl App {
    fn new(ctx: egui::Context, initial_files: Vec<PathBuf>) -> App {
        let saved = SavedSettings::load();
        let lang = Lang::from_env().or(saved.lang).unwrap_or_else(Lang::detect);
        let tools = Tools::locate(saved.ffmpeg_dir.as_deref());
        let (tx, rx) = mpsc::channel();

        let initial_view = std::env::var("EKYERI_VIEW").ok().and_then(|v| {
            match v.trim().to_ascii_lowercase().as_str() {
                "settings" => Some(RightPanel::Settings),
                "short" => Some(RightPanel::Short),
                _ => None,
            }
        });
        let shot = std::env::var("EKYERI_SHOT")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|p| ShotState {
                path: PathBuf::from(p),
                idle_since: None,
                requested: false,
                frames_after_ready: 0,
            });

        let mut app = App {
            lang,
            saved,
            tools: None,
            caps: None,
            caps_loading: false,
            frames: None,
            takes: Vec::new(),
            options: Options::default(),
            plan: None,
            free_bytes: None,
            selected: 0,
            playhead: 0.0,
            short_pos: 0.5,
            right_panel: if initial_view == Some(RightPanel::Settings) {
                RightPanel::Settings
            } else {
                RightPanel::Sheet
            },
            scrub_drag: ScrubDrag::None,
            dragging_clip: None,
            probing: 0,
            dialog_open: false,
            unreadable: Vec::new(),
            pending_initial: initial_files,
            job: None,
            finish: FinishState::None,
            closing_since: None,
            tx,
            rx,
            shot,
            initial_view,
        };

        if let Some(t) = tools {
            app.set_tools(&ctx, t);
        }
        app
    }

    fn set_tools(&mut self, ctx: &egui::Context, tools: Tools) {
        self.tools = Some(tools.clone());
        self.caps = None;
        self.caps_loading = true;
        self.frames = Some(FrameCache::new(ctx.clone(), tools.clone(), false));

        let tx = self.tx.clone();
        let ctx_c = ctx.clone();
        std::thread::spawn(move || {
            let caps = Caps::detect(&tools);
            let _ = tx.send(UiMsg::CapsReady(caps));
            ctx_c.request_repaint();
        });

        if !self.pending_initial.is_empty() {
            let files = std::mem::take(&mut self.pending_initial);
            self.enqueue_probe(ctx, files);
        }
    }

    fn enqueue_probe(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let Some(tools) = self.tools.clone() else {
            self.pending_initial.extend(paths);
            return;
        };
        self.probing += 1;
        self.finish = FinishState::None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let expanded = expand_paths(&paths);
            let mut clips = Vec::new();
            let mut failed = Vec::new();
            for p in expanded {
                match probe(&tools, &p) {
                    Ok(c) => clips.push(c),
                    Err(_) => {
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| p.display().to_string());
                        failed.push(name);
                    }
                }
            }
            let _ = tx.send(UiMsg::ProbeDone { clips, failed });
            ctx.request_repaint();
        });
    }

    fn recompute_plan(&mut self) {
        self.plan = plan(&self.takes, &self.options);
        self.free_bytes = self
            .takes
            .first()
            .and_then(|t| {
                let p = t.clip.path.parent().filter(|p| !p.as_os_str().is_empty());
                p.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok())
            })
            .and_then(|p| engine::free_space(&p));
        if self.takes.is_empty() {
            self.selected = 0;
            self.playhead = 0.0;
            if self.right_panel == RightPanel::Short {
                self.right_panel = RightPanel::Sheet;
            }
        } else {
            self.selected = self.selected.min(self.takes.len() - 1);
            let dur = self.takes[self.selected].clip.duration;
            self.playhead = self.playhead.clamp(0.0, dur);
        }
    }

    fn poll_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                UiMsg::CapsReady(caps) => {
                    let placebo = caps.placebo;
                    self.caps = Some(caps);
                    self.caps_loading = false;
                    if let Some(fc) = &mut self.frames {
                        fc.set_placebo(placebo);
                    }
                }
                UiMsg::ProbeDone { mut clips, failed } => {
                    self.probing = self.probing.saturating_sub(1);
                    let was_empty = self.takes.is_empty();
                    if was_empty {
                        clips.sort_by(|a, b| {
                            (a.created.is_empty(), a.created.as_str(), a.name().to_lowercase())
                                .cmp(&(
                                    b.created.is_empty(),
                                    b.created.as_str(),
                                    b.name().to_lowercase(),
                                ))
                        });
                    }
                    for c in clips {
                        self.takes.push(Take::new(c));
                    }
                    self.unreadable = failed;
                    if was_empty && !self.takes.is_empty() {
                        self.selected = 0;
                        self.playhead = 0.0;
                        if let Some(view) = self.initial_view.take() {
                            self.right_panel = view;
                        }
                    }
                    self.recompute_plan();
                }
                UiMsg::JobEvent(ev) => match ev {
                    Event::Progress { done, at, left, take } => {
                        if let Some(j) = &mut self.job {
                            j.done = done;
                            j.at = at;
                            j.left = left;
                            j.take = take;
                            j.checking = None;
                        }
                    }
                    Event::Checking(frac) => {
                        if let Some(j) = &mut self.job {
                            j.checking = Some(frac);
                        }
                    }
                    Event::Done(report) => {
                        let is_short = self.job.as_ref().is_some_and(|j| j.is_short);
                        self.finish_job();
                        self.finish = FinishState::Done { report, is_short };
                    }
                    Event::Cancelled => {
                        self.finish_job();
                        self.finish = FinishState::None;
                    }
                    Event::Failed(err) => {
                        self.finish_job();
                        self.finish = FinishState::Failed(err);
                    }
                },
                UiMsg::PickedAddFiles(files) => {
                    self.dialog_open = false;
                    self.enqueue_probe(ctx, files);
                }
                UiMsg::PickedFfmpegDir(dir) => {
                    self.dialog_open = false;
                    if let Some(t) = Tools::in_dir(&dir) {
                        self.saved.ffmpeg_dir = Some(dir);
                        self.saved.save();
                        self.finish = FinishState::None;
                        self.set_tools(ctx, t);
                    } else {
                        self.finish = FinishState::Failed(
                            self.lang
                                .t(
                                    "Seçilen klasörde ffmpeg ve ffprobe bulunamadı.",
                                    "Could not find ffmpeg and ffprobe in the selected folder.",
                                )
                                .to_string(),
                        );
                    }
                }
                UiMsg::PickedJoinOut(out) => {
                    self.dialog_open = false;
                    self.start_join(ctx, out);
                }
                UiMsg::PickedShortOut(out) => {
                    self.dialog_open = false;
                    self.start_short(ctx, out);
                }
                UiMsg::DialogClosed => {
                    self.dialog_open = false;
                }
            }
        }
    }

    fn finish_job(&mut self) {
        if let Some(mut j) = self.job.take() {
            if let Some(h) = j.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn open_add_files_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_open || self.job.is_some() {
            return;
        }
        self.dialog_open = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let label = self.lang.t("Video dosyaları", "Video files").to_string();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .add_filter(
                    &label,
                    &["mp4", "mov", "mkv", "m4v", "avi", "mts", "m2ts", "webm", "ts", "3gp"],
                )
                .pick_files();
            match picked {
                Some(v) if !v.is_empty() => {
                    let _ = tx.send(UiMsg::PickedAddFiles(v));
                }
                _ => {
                    let _ = tx.send(UiMsg::DialogClosed);
                }
            }
            ctx.request_repaint();
        });
    }

    fn open_ffmpeg_dir_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_open {
            return;
        }
        self.dialog_open = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            match rfd::FileDialog::new().pick_folder() {
                Some(dir) => {
                    let _ = tx.send(UiMsg::PickedFfmpegDir(dir));
                }
                None => {
                    let _ = tx.send(UiMsg::DialogClosed);
                }
            }
            ctx.request_repaint();
        });
    }

    fn open_join_save_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_open || self.job.is_some() || self.takes.is_empty() {
            return;
        }
        self.dialog_open = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let dir = self.takes[0]
            .clip
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok());
        let default_name = self.lang.t("birlesik.mp4", "joined.mp4").to_string();
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new()
                .add_filter("MP4", &["mp4"])
                .set_file_name(&default_name);
            if let Some(dir) = dir.filter(|p| p.is_dir()) {
                d = d.set_directory(dir);
            }
            match d.save_file() {
                Some(p) => {
                    let _ = tx.send(UiMsg::PickedJoinOut(p));
                }
                None => {
                    let _ = tx.send(UiMsg::DialogClosed);
                }
            }
            ctx.request_repaint();
        });
    }

    fn open_short_save_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_open || self.job.is_some() || self.selected >= self.takes.len() {
            return;
        }
        self.dialog_open = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let clip_path = self.takes[self.selected].clip.path.clone();
        let dir = clip_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok());
        let stem = clip_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
        let suffix = self.lang.t("dikey", "short");
        let default_name = format!("{stem}_{suffix}.mp4");
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new()
                .add_filter("MP4", &["mp4"])
                .set_file_name(&default_name);
            if let Some(dir) = dir.filter(|p| p.is_dir()) {
                d = d.set_directory(dir);
            }
            match d.save_file() {
                Some(p) => {
                    let _ = tx.send(UiMsg::PickedShortOut(p));
                }
                None => {
                    let _ = tx.send(UiMsg::DialogClosed);
                }
            }
            ctx.request_repaint();
        });
    }

    fn start_join(&mut self, ctx: &egui::Context, out: PathBuf) {
        let (Some(tools), Some(caps), Some(p)) =
            (self.tools.clone(), self.caps.clone(), self.plan.clone())
        else {
            return;
        };
        let takes = self.takes.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.finish = FinishState::None;

        let handle = std::thread::spawn(move || {
            let send = |ev: Event| {
                let _ = tx.send(UiMsg::JobEvent(ev));
                ctx.request_repaint();
            };
            engine::join(&tools, &caps, &takes, &p, &out, &stop_bg, &send);
        });
        self.job = Some(RunningJob {
            is_short: false,
            stop,
            handle: Some(handle),
            done: 0.0,
            at: 0.0,
            left: None,
            take: 0,
            checking: None,
        });
    }

    fn start_short(&mut self, ctx: &egui::Context, out: PathBuf) {
        let (Some(tools), Some(caps)) = (self.tools.clone(), self.caps.clone()) else {
            return;
        };
        let Some(take) = self.takes.get(self.selected).cloned() else {
            return;
        };
        let pos = self.short_pos;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.finish = FinishState::None;

        let handle = std::thread::spawn(move || {
            let send = |ev: Event| {
                let _ = tx.send(UiMsg::JobEvent(ev));
                ctx.request_repaint();
            };
            shorts::export(&tools, &caps, &take, pos, &out, &stop_bg, &send);
        });
        self.job = Some(RunningJob {
            is_short: true,
            stop,
            handle: Some(handle),
            done: 0.0,
            at: 0.0,
            left: None,
            take: self.selected,
            checking: None,
        });
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.takes.is_empty() || ctx.wants_keyboard_input() {
            return;
        }
        let running = self.job.is_some();
        let (left, right, shift, key_i, key_o, del) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.modifiers.shift,
                i.key_pressed(Key::I),
                i.key_pressed(Key::O),
                i.key_pressed(Key::Delete),
            )
        });

        let Some(take) = self.takes.get_mut(self.selected) else {
            return;
        };
        let dur = take.clip.duration;
        let step = if shift { 1.0 } else { take.clip.fps.step() };
        let min_len = take.clip.fps.step().max(0.1);
        let mut dirty = false;

        if left {
            self.playhead = (self.playhead - step).clamp(0.0, dur);
        }
        if right {
            self.playhead = (self.playhead + step).clamp(0.0, dur);
        }
        if key_i && !running {
            take.cut_in = self.playhead.clamp(0.0, (take.cut_out - min_len).max(0.0));
            dirty = true;
        }
        if key_o && !running {
            take.cut_out = self.playhead.clamp((take.cut_in + min_len).min(dur), dur);
            dirty = true;
        }
        if del && !running {
            remove_take(&mut self.takes, self.selected, &mut self.selected, &mut self.options.reference);
            self.playhead = self.takes.get(self.selected).map_or(0.0, |t| t.cut_in);
            dirty = true;
        }
        if dirty {
            self.finish = FinishState::None;
            self.recompute_plan();
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect()
        });
        if !dropped.is_empty() && self.job.is_none() {
            self.enqueue_probe(ctx, dropped);
        }
    }

    fn handle_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            if let Some(j) = &self.job {
                j.stop.store(true, Relaxed);
                let since = *self.closing_since.get_or_insert_with(Instant::now);
                if since.elapsed() < Duration::from_secs(3) {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
            }
        } else if let Some(since) = self.closing_since {
            if self.job.is_none() || since.elapsed() >= Duration::from_secs(3) {
                self.closing_since = None;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    fn handle_shot(&mut self, ctx: &egui::Context) {
        // Check for screenshot result event.
        let shot_image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let (Some(img), Some(st)) = (shot_image, &self.shot) {
            write_ppm(&st.path, &img);
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }

        let busy = self.probing > 0
            || self.caps_loading
            || self.frames.as_ref().is_some_and(FrameCache::is_busy);
        if let Some(st) = &mut self.shot {
            if st.requested {
                ctx.request_repaint_after(Duration::from_millis(50));
                return;
            }
            if busy {
                st.idle_since = None;
                st.frames_after_ready = 0;
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                st.frames_after_ready += 1;
                if st.frames_after_ready >= 2 {
                    let since = *st.idle_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(1500) {
                        st.requested = true;
                        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(100));
                    }
                } else {
                    ctx.request_repaint();
                }
            }
        }
    }

    fn ui_top(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::NONE
            .fill(TABLE)
            .inner_margin(Margin::symmetric(14, 0));
        egui::TopBottomPanel::top("top")
            .exact_height(34.0)
            .show_separator_line(false)
            .frame(frame)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new("ekyeri").size(15.0).strong().color(INK));

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let lang_label = match self.lang {
                            Lang::Tr => "TR / EN",
                            Lang::En => "EN / TR",
                        };
                        if plain_text_button(ui, lang_label, false).clicked() {
                            self.lang = self.lang.toggle();
                            self.saved.lang = Some(self.lang);
                            self.saved.save();
                        }
                        ui.add_space(6.0);
                        let settings_open = self.right_panel == RightPanel::Settings;
                        if plain_text_button(
                            ui,
                            self.lang.t("Ayarlar", "Settings"),
                            settings_open,
                        )
                        .clicked()
                        {
                            self.right_panel = if settings_open {
                                RightPanel::Sheet
                            } else {
                                RightPanel::Settings
                            };
                        }
                        ui.add_space(6.0);
                        if plain_text_button(ui, self.lang.t("Dosya ekle", "Add files"), false)
                            .clicked()
                        {
                            self.open_add_files_dialog(ctx);
                        }
                    });
                });
                ui.painter().hline(rect.x_range(), rect.bottom(), stroke(1.0, INK));
            });
    }

    fn ui_bottom(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::NONE
            .fill(TABLE)
            .inner_margin(Margin::symmetric(14, 8));
        egui::TopBottomPanel::bottom("bottom")
            .exact_height(56.0)
            .show_separator_line(false)
            .frame(frame)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(rect.x_range(), rect.top(), stroke(1.0, INK));

                let mut start_join_dialog = false;
                let mut stop_job = false;
                let mut reveal_path: Option<PathBuf> = None;

                let (summary_text, space_short) = match &self.plan {
                    Some(p) => summary_sentence(self.lang, p, self.free_bytes),
                    None => (String::new(), false),
                };

                ui.horizontal_centered(|ui| {
                    // Right-aligned action button(s).
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.job.is_some() {
                            if tape_button(ui, self.lang.t("Durdur", "Stop"), true, false).clicked()
                            {
                                stop_job = true;
                            }
                        } else {
                            let can_join = self.tools.is_some()
                                && self.caps.is_some()
                                && !self.takes.is_empty()
                                && !space_short
                                && self.probing == 0;
                            if red_button(ui, self.lang.t("Birleştir…", "Join…"), can_join)
                                .clicked()
                            {
                                start_join_dialog = true;
                            }
                            if let FinishState::Done { report, .. } = &self.finish {
                                ui.add_space(6.0);
                                if tape_button(
                                    ui,
                                    self.lang.t("Klasörde göster", "Show in folder"),
                                    true,
                                    false,
                                )
                                .clicked()
                                {
                                    reveal_path = Some(report.path.clone());
                                }
                            }
                        }

                        // Left-aligned status text in remaining width.
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if let Some(j) = &self.job {
                                let msg = if let Some(frac) = j.checking {
                                    checking_sentence(self.lang, frac)
                                } else {
                                    let total = if j.is_short { 1 } else { self.takes.len() };
                                    progress_sentence(self.lang, j.done, j.left, j.take, total)
                                };
                                ui.add(egui::Label::new(RichText::new(msg).size(13.0).color(INK)).wrap());
                            } else {
                                let main_msg: Option<(String, Color32)> = match &self.finish {
                                    FinishState::Failed(err) => Some((err.clone(), RED)),
                                    FinishState::Done { report, is_short } => {
                                        let msg = done_sentence(self.lang, report, *is_short);
                                        let col = if *is_short || report.clean() { INK } else { RED };
                                        Some((msg, col))
                                    }
                                    FinishState::None => {
                                        if !summary_text.is_empty() {
                                            let col = if space_short { RED } else { INK };
                                            Some((summary_text.clone(), col))
                                        } else if self.probing > 0 {
                                            Some((
                                                self.lang
                                                    .t("Dosyalar okunuyor…", "Reading files…")
                                                    .to_string(),
                                                INK2,
                                            ))
                                        } else {
                                            None
                                        }
                                    }
                                };
                                if !self.unreadable.is_empty() {
                                    let unread = unreadable_sentence(self.lang, &self.unreadable);
                                    if let Some((text, col)) = main_msg {
                                        ui.vertical(|ui| {
                                            ui.add(egui::Label::new(RichText::new(text).size(13.0).color(col)).wrap());
                                            ui.add(egui::Label::new(RichText::new(unread).size(11.0).color(RED)).wrap());
                                        });
                                    } else {
                                        ui.add(egui::Label::new(RichText::new(unread).size(13.0).color(RED)).wrap());
                                    }
                                } else if let Some((text, col)) = main_msg {
                                    ui.add(egui::Label::new(RichText::new(text).size(13.0).color(col)).wrap());
                                }
                            }
                        });
                    });
                });

                if start_join_dialog {
                    self.open_join_save_dialog(ctx);
                }
                if stop_job {
                    if let Some(j) = &self.job {
                        j.stop.store(true, Relaxed);
                    }
                }
                if let Some(path) = reveal_path {
                    show_in_folder(&path);
                }
            });
    }

    fn ui_strip(&mut self, ctx: &egui::Context) {
        if self.takes.is_empty() || self.tools.is_none() {
            return;
        }
        let frame = egui::Frame::NONE
            .fill(WELL)
            .inner_margin(Margin::symmetric(12, 6));
        egui::TopBottomPanel::bottom("strip")
            .exact_height(150.0)
            .show_separator_line(false)
            .frame(frame)
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().hline(panel_rect.x_range(), panel_rect.top(), stroke(1.0, INK));

                // Top legend row inside strip well.
                ui.horizontal(|ui| {
                    if self.probing > 0 {
                        ui.label(
                            RichText::new(self.lang.t("Okunuyor…", "Reading…"))
                                .size(11.0)
                                .color(INK2),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(self.lang.t("Çevrilecek", "Re-encoded"))
                                .size(11.0)
                                .color(INK2),
                        );
                        let (swatch, _) = ui.allocate_exact_size(Vec2::new(18.0, 8.0), Sense::hover());
                        ui.painter().rect_filled(swatch, CornerRadius::ZERO, TAPE);
                        draw_hatch(ui.painter(), swatch, 4.5, INK);
                        ui.painter().rect_stroke(
                            swatch,
                            CornerRadius::ZERO,
                            stroke(1.0, INK),
                            StrokeKind::Inside,
                        );
                    });
                });

                ui.add_space(4.0);

                let avail_w = ui.available_width().max(100.0);
                let lengths: Vec<f64> = self.takes.iter().map(Take::len).collect();
                let widths = compute_strip_widths(&lengths, avail_w, MIN_STRIP_W, STRIP_GAP);
                let total_w: f32 = widths.iter().sum::<f32>()
                    + STRIP_GAP * self.takes.len().saturating_sub(1) as f32;
                let strip_h = 114.0;
                let running = self.job.is_some();

                let mut clicked_idx: Option<usize> = None;
                let mut drop_move: Option<(usize, usize)> = None;

                egui::ScrollArea::horizontal()
                    .id_salt("film_strip_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let (canvas, _) = ui.allocate_exact_size(
                            Vec2::new(total_w.max(avail_w), strip_h),
                            Sense::hover(),
                        );

                        let mut clip_rects = Vec::with_capacity(self.takes.len());
                        let mut x = canvas.left();
                        for &w in &widths {
                            clip_rects.push(Rect::from_min_size(
                                Pos2::new(x, canvas.top()),
                                Vec2::new(w, strip_h),
                            ));
                            x += w + STRIP_GAP;
                        }

                        // Draw each clip strip.
                        for (i, rect) in clip_rects.iter().copied().enumerate() {
                            let id = ui.id().with(("strip_clip", i));
                            let resp = ui.interact(rect, id, Sense::click_and_drag());
                            if resp.clicked() {
                                clicked_idx = Some(i);
                            }
                            if resp.drag_started() && !running {
                                self.dragging_clip = Some(i);
                            }

                            let take = &self.takes[i];
                            let is_copy = self
                                .plan
                                .as_ref()
                                .and_then(|p| p.items.get(i))
                                .is_none_or(|it| it.copy);
                            let is_selected = i == self.selected;

                            // Tape header (22 px)
                            let tape_h = 22.0;
                            let tape_rect = Rect::from_min_size(
                                rect.min,
                                Vec2::new(rect.width(), tape_h),
                            );
                            ui.painter().rect_filled(tape_rect, CornerRadius::ZERO, TAPE);
                            ui.painter().hline(
                                tape_rect.x_range(),
                                tape_rect.bottom(),
                                stroke(1.0, INK),
                            );

                            let dur_s = fmt_hms(take.len());
                            let dur_galley = ui.painter().layout_no_wrap(
                                dur_s,
                                FontId::proportional(11.0),
                                INK2,
                            );
                            let dur_w = dur_galley.size().x;
                            let show_dur = rect.width() >= 90.0;
                            let name_right = if show_dur {
                                tape_rect.right() - dur_w - 8.0
                            } else {
                                tape_rect.right() - 4.0
                            };

                            let label_text = format!("{}  {}", i + 1, take.clip.name());
                            let name_clip = Rect::from_min_max(
                                Pos2::new(tape_rect.left() + 5.0, tape_rect.top()),
                                Pos2::new(name_right.max(tape_rect.left() + 12.0), tape_rect.bottom()),
                            );
                            ui.painter().with_clip_rect(name_clip).text(
                                Pos2::new(tape_rect.left() + 5.0, tape_rect.center().y),
                                Align2::LEFT_CENTER,
                                label_text,
                                FontId::proportional(11.0),
                                INK,
                            );
                            if show_dur {
                                ui.painter().galley(
                                    Pos2::new(
                                        tape_rect.right() - dur_w - 5.0,
                                        tape_rect.center().y - dur_galley.size().y * 0.5,
                                    ),
                                    dur_galley,
                                    INK2,
                                );
                            }

                            // Film frames area
                            let hatch_h = if is_copy { 0.0 } else { 6.0 };
                            let film_rect = Rect::from_min_max(
                                Pos2::new(rect.left(), tape_rect.bottom()),
                                Pos2::new(rect.right(), rect.bottom() - hatch_h),
                            );
                            ui.painter().rect_filled(film_rect, CornerRadius::ZERO, INK);

                            let tile_count = ((film_rect.width() / 110.0).round() as usize).max(1);
                            let tile_w = film_rect.width() / tile_count as f32;
                            let thumb_h = film_rect.height().round().max(32.0) as u32;
                            if let Some(fc) = &mut self.frames {
                                for k in 0..tile_count {
                                    let t = take.cut_in
                                        + ((k as f64 + 0.5) / tile_count as f64) * take.len();
                                    let tile = Rect::from_min_size(
                                        Pos2::new(film_rect.left() + k as f32 * tile_w, film_rect.top()),
                                        Vec2::new(tile_w, film_rect.height()),
                                    );
                                    if let Some((tid, size)) = fc.get_thumb(&take.clip, t, thumb_h) {
                                        draw_cover_image(ui.painter(), tid, size, tile);
                                    }
                                }
                            }

                            // 5–6 px diagonal ink hatch band along bottom edge for re-encoded clips
                            if !is_copy {
                                let band = Rect::from_min_max(
                                    Pos2::new(rect.left(), rect.bottom() - hatch_h),
                                    rect.max,
                                );
                                ui.painter().rect_filled(band, CornerRadius::ZERO, TAPE);
                                draw_hatch(ui.painter(), band, 5.0, INK);
                                ui.painter().hline(
                                    band.x_range(),
                                    band.top(),
                                    stroke(1.0, INK),
                                );
                            }

                            // Selection / normal border
                            let border_stroke = if self.dragging_clip == Some(i) {
                                stroke(2.0, RED)
                            } else if is_selected {
                                stroke(2.0, INK)
                            } else {
                                stroke(1.0, INK)
                            };
                            ui.painter().rect_stroke(
                                rect,
                                CornerRadius::ZERO,
                                border_stroke,
                                StrokeKind::Inside,
                            );

                            // Red tick in the 1.5 px gap at every join
                            if i + 1 < clip_rects.len() {
                                let gx = rect.right() + STRIP_GAP * 0.5;
                                ui.painter().vline(
                                    gx,
                                    rect.y_range(),
                                    stroke(1.5, RED),
                                );
                            }
                        }

                        // Drag reorder insertion mark
                        if let Some(from) = self.dragging_clip {
                            if let Some(ptr) = ui.ctx().pointer_interact_pos() {
                                let mut slot = clip_rects.len();
                                for (i, r) in clip_rects.iter().enumerate() {
                                    if ptr.x < r.center().x {
                                        slot = i;
                                        break;
                                    }
                                }
                                let mark_x = if slot == 0 {
                                    clip_rects[0].left()
                                } else if slot >= clip_rects.len() {
                                    clip_rects[clip_rects.len() - 1].right()
                                } else {
                                    clip_rects[slot - 1].right() + STRIP_GAP * 0.5
                                };
                                ui.painter().vline(
                                    mark_x,
                                    (canvas.top() - 2.0)..=(canvas.bottom() + 2.0),
                                    stroke(2.5, RED),
                                );
                                if !ui.ctx().input(|i| i.pointer.primary_down()) {
                                    drop_move = Some((from, slot));
                                }
                            } else if !ui.ctx().input(|i| i.pointer.primary_down()) {
                                self.dragging_clip = None;
                            }
                        }

                        // Travelling red progress line while joining
                        if let Some(j) = &self.job {
                            if !j.is_short && !clip_rects.is_empty() {
                                let px = time_to_strip_x(&self.takes, &clip_rects, j.at);
                                ui.painter().vline(
                                    px,
                                    canvas.y_range(),
                                    stroke(2.0, RED),
                                );
                                let tc = fmt_hms(j.at);
                                let galley = ui.painter().layout_no_wrap(
                                    tc,
                                    FontId::proportional(11.0),
                                    TAPE,
                                );
                                let tag_w = galley.size().x + 8.0;
                                let tag_h = galley.size().y + 4.0;
                                let tag_x = (px - tag_w * 0.5)
                                    .clamp(canvas.left(), (canvas.right() - tag_w).max(canvas.left()));
                                let tag_rect = Rect::from_min_size(
                                    Pos2::new(tag_x, canvas.top()),
                                    Vec2::new(tag_w, tag_h),
                                );
                                ui.painter().rect_filled(tag_rect, CornerRadius::ZERO, RED);
                                ui.painter().galley(
                                    Pos2::new(tag_rect.left() + 4.0, tag_rect.top() + 2.0),
                                    galley,
                                    TAPE,
                                );
                            }
                        }
                    });

                if let Some(idx) = clicked_idx {
                    if self.selected != idx {
                        self.selected = idx;
                        self.playhead = self.takes[idx].cut_in;
                    }
                }
                if let Some((from, slot)) = drop_move {
                    self.dragging_clip = None;
                    if reorder_takes(
                        &mut self.takes,
                        from,
                        slot,
                        &mut self.selected,
                        &mut self.options.reference,
                    ) {
                        self.finish = FinishState::None;
                        self.recompute_plan();
                    }
                }
            });
    }

    fn ui_center(&mut self, ctx: &egui::Context) {
        if self.tools.is_none() {
            self.ui_ffmpeg_missing(ctx);
            return;
        }
        if self.takes.is_empty() && self.right_panel != RightPanel::Settings {
            self.ui_empty_well(ctx);
            return;
        }

        let frame = egui::Frame::NONE.fill(TABLE).inner_margin(Margin::ZERO);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let full = ui.max_rect();
            let split_x = (full.left() + full.width() * 0.65).round();
            let left_rect = Rect::from_min_max(full.min, Pos2::new(split_x, full.bottom()));
            let right_rect = Rect::from_min_max(Pos2::new(split_x + 1.0, full.top()), full.max);

            ui.painter().vline(split_x, full.y_range(), stroke(1.0, INK));

            ui.scope_builder(egui::UiBuilder::new().max_rect(left_rect), |ui| {
                if self.takes.is_empty() {
                    ui.painter().rect_filled(left_rect, CornerRadius::ZERO, WELL);
                    self.draw_empty_prompt(ui, left_rect);
                } else {
                    self.ui_monitor(ui);
                }
            });

            ui.scope_builder(egui::UiBuilder::new().max_rect(right_rect), |ui| {
                egui::Frame::NONE
                    .fill(TABLE)
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("right_panel_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| match self.right_panel {
                                RightPanel::Sheet => self.ui_sheet(ui),
                                RightPanel::Settings => self.ui_settings(ui, ctx),
                                RightPanel::Short => self.ui_short_panel(ui, ctx),
                            });
                    });
            });
        });
    }

    fn ui_ffmpeg_missing(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::NONE.fill(WELL).inner_margin(Margin::same(48));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.add_space(32.0);
            ui.label(
                RichText::new(self.lang.t("FFmpeg bulunamadı", "FFmpeg not found"))
                    .size(28.0)
                    .color(INK),
            );
            ui.add_space(10.0);
            ui.label(
                RichText::new(self.lang.t(
                    "Ekyeri videoları okumak ve birleştirmek için FFmpeg kullanır.",
                    "Ekyeri uses FFmpeg to read and join videos.",
                ))
                .size(13.0)
                .color(INK2),
            );
            ui.add_space(18.0);
            if tape_button(
                ui,
                self.lang.t("FFmpeg klasörünü göster", "Locate FFmpeg folder"),
                !self.dialog_open,
                false,
            )
            .clicked()
            {
                self.open_ffmpeg_dir_dialog(ctx);
            }
            ui.add_space(22.0);
            ui.label(
                RichText::new(self.lang.t("Ya da kurmak için:", "Or install with:"))
                    .size(11.0)
                    .color(INK2),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let mut cmd = "winget install Gyan.FFmpeg".to_string();
                ui.add(
                    egui::TextEdit::singleline(&mut cmd)
                        .font(FontId::monospace(13.0))
                        .desired_width(240.0)
                        .interactive(true),
                );
                if tape_button(ui, self.lang.t("Kopyala", "Copy"), true, false).clicked() {
                    ctx.copy_text("winget install Gyan.FFmpeg".to_string());
                }
            });
        });
    }

    fn ui_empty_well(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::NONE.fill(WELL).inner_margin(Margin::ZERO);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let rect = ui.max_rect();
            self.draw_empty_prompt(ui, rect);
        });
    }

    fn draw_empty_prompt(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let top_pad = (rect.height() * 0.34).clamp(40.0, 180.0);
        let ctx = ui.ctx().clone();
        egui::Frame::NONE
            .inner_margin(Margin { left: 56, right: 32, top: 0, bottom: 24 })
            .show(ui, |ui| {
                ui.add_space(top_pad);
                ui.label(
                    RichText::new(self.lang.t("Videoları buraya bırak", "Drop videos here"))
                        .size(28.0)
                        .color(INK),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(self.lang.t("ya da", "or")).size(13.0).color(INK2));
                    ui.add_space(4.0);
                    if tape_button(
                        ui,
                        self.lang.t("Dosya seç", "Choose files"),
                        !self.dialog_open,
                        false,
                    )
                    .clicked()
                    {
                        self.open_add_files_dialog(&ctx);
                    }
                });
            });
    }

    fn ui_monitor(&mut self, ui: &mut egui::Ui) {
        let running = self.job.is_some();
        let avail = ui.available_rect_before_wrap();
        let scrub_h = 68.0;
        let pad = 12.0;

        let monitor_rect = Rect::from_min_max(
            Pos2::new(avail.left() + pad, avail.top() + pad),
            Pos2::new(avail.right() - pad, (avail.bottom() - scrub_h - pad).max(avail.top() + 80.0)),
        );
        ui.painter().rect_filled(monitor_rect, CornerRadius::ZERO, INK);

        let take = self.takes[self.selected].clone();
        let (dw, dh) = take.clip.display();
        let img_rect = fit_rect(monitor_rect, dw, dh);

        if let Some(fc) = &mut self.frames {
            let mw = monitor_rect.width().round().max(64.0) as u32;
            let mh = monitor_rect.height().round().max(64.0) as u32;
            if let Some((tid, _)) = fc.get_monitor(&take.clip, self.playhead, mw, mh) {
                ui.painter().image(
                    tid,
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }

        // 9:16 vertical short crop overlay on the monitor.
        if self.right_panel == RightPanel::Short {
            let (wx, wy, ww, wh) = shorts::window(dw, dh, self.short_pos);
            let sx = img_rect.width() / dw.max(1) as f32;
            let sy = img_rect.height() / dh.max(1) as f32;
            let crop_rect = Rect::from_min_size(
                Pos2::new(img_rect.left() + wx as f32 * sx, img_rect.top() + wy as f32 * sy),
                Vec2::new(ww as f32 * sx, wh as f32 * sy),
            );
            // Dim outside crop window
            let p = ui.painter();
            if crop_rect.left() > img_rect.left() {
                p.rect_filled(
                    Rect::from_min_max(img_rect.min, Pos2::new(crop_rect.left(), img_rect.bottom())),
                    CornerRadius::ZERO,
                    DIM,
                );
            }
            if crop_rect.right() < img_rect.right() {
                p.rect_filled(
                    Rect::from_min_max(Pos2::new(crop_rect.right(), img_rect.top()), img_rect.max),
                    CornerRadius::ZERO,
                    DIM,
                );
            }
            if crop_rect.top() > img_rect.top() {
                p.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(crop_rect.left(), img_rect.top()),
                        Pos2::new(crop_rect.right(), crop_rect.top()),
                    ),
                    CornerRadius::ZERO,
                    DIM,
                );
            }
            if crop_rect.bottom() < img_rect.bottom() {
                p.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(crop_rect.left(), crop_rect.bottom()),
                        Pos2::new(crop_rect.right(), img_rect.bottom()),
                    ),
                    CornerRadius::ZERO,
                    DIM,
                );
            }
            p.rect_stroke(crop_rect, CornerRadius::ZERO, stroke(2.0, RED), StrokeKind::Inside);

            let drag_resp = ui.interact(img_rect, ui.id().with("short_crop_drag"), Sense::drag());
            if drag_resp.dragged() {
                let d = drag_resp.drag_delta();
                let slack_x = img_rect.width() - crop_rect.width();
                let slack_y = img_rect.height() - crop_rect.height();
                if slack_x > 1.0 {
                    self.short_pos = (self.short_pos + (d.x / slack_x) as f64).clamp(0.0, 1.0);
                } else if slack_y > 1.0 {
                    self.short_pos = (self.short_pos + (d.y / slack_y) as f64).clamp(0.0, 1.0);
                }
            }
        }

        // Scrub section under monitor.
        let scrub_area = Rect::from_min_max(
            Pos2::new(avail.left() + pad, monitor_rect.bottom() + 6.0),
            Pos2::new(avail.right() - pad, avail.bottom() - 8.0),
        );
        // Timecode readout row
        let tc_text = fmt_timecode(self.playhead);
        ui.painter().text(
            Pos2::new(scrub_area.left(), scrub_area.top() + 12.0),
            Align2::LEFT_CENTER,
            tc_text,
            FontId::proportional(20.0),
            INK,
        );
        let range_text = format!(
            "{} – {}  ({})",
            fmt_timecode(take.cut_in),
            fmt_timecode(take.cut_out),
            fmt_timecode(take.len())
        );
        ui.painter().text(
            Pos2::new(scrub_area.right(), scrub_area.top() + 14.0),
            Align2::RIGHT_CENTER,
            range_text,
            FontId::proportional(11.0),
            INK2,
        );

        // Scrub track bar
        let hit_rect = Rect::from_min_max(
            Pos2::new(scrub_area.left(), scrub_area.top() + 28.0),
            Pos2::new(scrub_area.right(), (scrub_area.top() + 56.0).min(scrub_area.bottom())),
        );
        let track = Rect::from_min_max(
            Pos2::new(hit_rect.left(), hit_rect.center().y - 8.0),
            Pos2::new(hit_rect.right(), hit_rect.center().y + 8.0),
        );
        let dur = take.clip.duration.max(0.001);
        let t_to_x = |t: f64| track.left() + ((t / dur).clamp(0.0, 1.0) as f32) * track.width();
        let x_to_t = |x: f32| (((x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0) as f64) * dur;

        let x_in = t_to_x(take.cut_in);
        let x_out = t_to_x(take.cut_out);

        let resp = ui.interact(hit_rect, ui.id().with("monitor_scrub"), Sense::click_and_drag());
        let mut plan_dirty = false;
        if resp.drag_started() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let d_in = (pos.x - x_in).abs();
                let d_out = (pos.x - x_out).abs();
                if !running && d_in <= 9.0 && d_in <= d_out {
                    self.scrub_drag = ScrubDrag::CutIn;
                } else if !running && d_out <= 9.0 {
                    self.scrub_drag = ScrubDrag::CutOut;
                } else {
                    self.scrub_drag = ScrubDrag::Playhead;
                }
            }
        }
        if (resp.dragged() || resp.clicked()) && self.scrub_drag != ScrubDrag::None {
            if let Some(pos) = resp.interact_pointer_pos() {
                let t = x_to_t(pos.x);
                let min_len = take.clip.fps.step().max(0.1);
                let cur = &mut self.takes[self.selected];
                match self.scrub_drag {
                    ScrubDrag::Playhead => self.playhead = t,
                    ScrubDrag::CutIn => {
                        cur.cut_in = t.clamp(0.0, (cur.cut_out - min_len).max(0.0));
                        self.playhead = cur.cut_in;
                        plan_dirty = true;
                    }
                    ScrubDrag::CutOut => {
                        cur.cut_out = t.clamp((cur.cut_in + min_len).min(dur), dur);
                        self.playhead = cur.cut_out;
                        plan_dirty = true;
                    }
                    ScrubDrag::None => {}
                }
            }
        }
        if resp.drag_stopped() {
            self.scrub_drag = ScrubDrag::None;
        }
        if plan_dirty {
            self.finish = FinishState::None;
            self.recompute_plan();
        }

        // Paint scrub track (re-read updated cut points)
        let cur = &self.takes[self.selected];
        let x_in = t_to_x(cur.cut_in);
        let x_out = t_to_x(cur.cut_out);
        let x_play = t_to_x(self.playhead);

        let p = ui.painter();
        p.rect_filled(track, CornerRadius::ZERO, WELL);
        let active_rect = Rect::from_min_max(
            Pos2::new(x_in, track.top()),
            Pos2::new(x_out, track.bottom()),
        );
        p.rect_filled(active_rect, CornerRadius::ZERO, TAPE);
        if x_in > track.left() + 0.5 {
            draw_hatch(
                p,
                Rect::from_min_max(track.min, Pos2::new(x_in, track.bottom())),
                5.0,
                INK,
            );
        }
        if x_out < track.right() - 0.5 {
            draw_hatch(
                p,
                Rect::from_min_max(Pos2::new(x_out, track.top()), track.max),
                5.0,
                INK,
            );
        }
        p.rect_stroke(track, CornerRadius::ZERO, stroke(1.0, INK), StrokeKind::Inside);

        // Red cut-in bracket `[` and cut-out bracket `]`
        let cut_top = track.top() - 4.0;
        let cut_bot = track.bottom() + 4.0;
        p.vline(x_in, cut_top..=cut_bot, stroke(2.0, RED));
        p.hline(x_in..=(x_in + 5.0), cut_top, stroke(2.0, RED));
        p.hline(x_in..=(x_in + 5.0), cut_bot, stroke(2.0, RED));

        p.vline(x_out, cut_top..=cut_bot, stroke(2.0, RED));
        p.hline((x_out - 5.0)..=x_out, cut_top, stroke(2.0, RED));
        p.hline((x_out - 5.0)..=x_out, cut_bot, stroke(2.0, RED));

        // Thin red playhead
        p.vline(x_play, (track.top() - 5.0)..=(track.bottom() + 3.0), stroke(1.5, RED));
        p.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(x_play - 4.0, track.top() - 6.0),
                Pos2::new(x_play + 4.0, track.top() - 6.0),
                Pos2::new(x_play, track.top() - 1.0),
            ],
            RED,
            Stroke::NONE,
        ));
    }

    fn ui_sheet(&mut self, ui: &mut egui::Ui) {
        let Some(take) = self.takes.get(self.selected).cloned() else {
            return;
        };
        let clip = &take.clip;
        let running = self.job.is_some();

        let len_val = if take.trimmed_start() || take.trimmed_end() {
            format!("{} / {}", fmt_timecode(take.len()), fmt_timecode(clip.duration))
        } else {
            fmt_timecode(clip.duration)
        };

        sheet_row(ui, self.lang.t("Dosya", "File"), &clip.name());
        sheet_row(ui, self.lang.t("Süre", "Length"), &len_val);
        sheet_row(ui, self.lang.t("Görüntü", "Picture"), &picture_label(self.lang, clip));
        sheet_row(ui, self.lang.t("Işık", "Light"), &light_label(self.lang, clip));
        sheet_row(ui, self.lang.t("Ses", "Sound"), &sound_label(self.lang, clip));
        sheet_row(ui, self.lang.t("Boyut", "Size"), &fmt_bytes(self.lang, clip.size));

        ui.add_space(10.0);
        if let Some(p) = &self.plan {
            if let Some(item) = p.items.get(self.selected) {
                let sentence = why_sentence(self.lang, clip, &p.target, item);
                ui.label(RichText::new(sentence).size(13.0).color(INK));
            }
            if p.reference == self.selected && self.takes.len() > 1 {
                ui.add_space(2.0);
                let ref_note = if self.options.reference == Some(self.selected) {
                    self.lang.t("Ölçü klip (seçildi).", "Reference clip (pinned).")
                } else {
                    self.lang.t("Ölçü klip (otomatik).", "Reference clip (automatic).")
                };
                ui.label(RichText::new(ref_note).size(11.0).color(INK2));
            }
        }

        ui.add_space(14.0);
        let min_len = clip.fps.step().max(0.1);
        let dur = clip.duration;
        let is_trimmed = take.trimmed_start() || take.trimmed_end();
        let is_ref = self.options.reference == Some(self.selected);
        let mut plan_dirty = false;

        ui.horizontal_wrapped(|ui| {
            if tape_button(ui, self.lang.t("Başı buradan", "Start here"), !running, false).clicked()
            {
                let cur = &mut self.takes[self.selected];
                cur.cut_in = self.playhead.clamp(0.0, (cur.cut_out - min_len).max(0.0));
                plan_dirty = true;
            }
            if tape_button(ui, self.lang.t("Sonu burada", "End here"), !running, false).clicked() {
                let cur = &mut self.takes[self.selected];
                cur.cut_out = self.playhead.clamp((cur.cut_in + min_len).min(dur), dur);
                plan_dirty = true;
            }
            if tape_button(
                ui,
                self.lang.t("Kesimi geri al", "Reset trim"),
                !running && is_trimmed,
                false,
            )
            .clicked()
            {
                let cur = &mut self.takes[self.selected];
                cur.cut_in = 0.0;
                cur.cut_out = dur;
                plan_dirty = true;
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if tape_button(
                ui,
                self.lang.t("Dikey kısa video…", "Vertical short…"),
                !running,
                false,
            )
            .clicked()
            {
                self.right_panel = RightPanel::Short;
            }
            if tape_button(
                ui,
                self.lang.t("Diğerleri buna uysun", "Match others to this"),
                !running,
                is_ref,
            )
            .clicked()
            {
                self.options.reference = if is_ref { None } else { Some(self.selected) };
                plan_dirty = true;
            }
        });

        if plan_dirty {
            self.finish = FinishState::None;
            self.recompute_plan();
        }
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let running = self.job.is_some();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(self.lang.t("Ayarlar", "Settings"))
                    .size(16.0)
                    .strong()
                    .color(INK),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tape_button(ui, self.lang.t("Kapat", "Close"), true, false).clicked() {
                    self.right_panel = RightPanel::Sheet;
                }
            });
        });
        hairline(ui);
        ui.add_space(6.0);

        let mut plan_dirty = false;
        ui.add_enabled_ui(!running, |ui| {
            if ui
                .radio_value(
                    &mut self.options.mode,
                    Mode::Keep,
                    self.lang.t("Mevcut formatı koru", "Keep original format"),
                )
                .changed()
            {
                plan_dirty = true;
            }
            ui.label(
                RichText::new(self.lang.t(
                    "Hedefe uyan klipler yeniden kodlanmadan kopyalanır.",
                    "Clips matching the target are copied without re-encoding.",
                ))
                .size(11.0)
                .color(INK2),
            );

            ui.add_space(8.0);
            if ui
                .radio_value(
                    &mut self.options.mode,
                    Mode::Everywhere,
                    self.lang.t("Her yerde oynatılsın", "Play everywhere"),
                )
                .changed()
            {
                plan_dirty = true;
            }
            ui.label(
                RichText::new(self.lang.t(
                    "Tüm klipler H.264 SDR olarak yeniden kodlanır.",
                    "All clips are re-encoded to H.264 SDR.",
                ))
                .size(11.0)
                .color(INK2),
            );

            ui.add_space(10.0);
            hairline(ui);
            ui.add_space(8.0);

            if ui
                .checkbox(
                    &mut self.options.force_steady,
                    self.lang.t(
                        "Kare aralığı düzensiz olanları da çevir",
                        "Also re-encode clips with uneven frame spacing",
                    ),
                )
                .changed()
            {
                plan_dirty = true;
            }
        });

        ui.add_space(10.0);
        hairline(ui);
        ui.add_space(8.0);

        ui.label(RichText::new(self.lang.t("FFmpeg klasörü", "FFmpeg folder")).size(11.0).color(INK2));
        let ff_path = self
            .tools
            .as_ref()
            .and_then(|t| t.ffmpeg.parent())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| self.lang.t("Bulunamadı", "Not found").to_string());
        ui.label(RichText::new(ff_path).size(12.0).color(INK));
        ui.add_space(4.0);
        if tape_button(
            ui,
            self.lang.t("Değiştir", "Change"),
            !running && !self.dialog_open,
            false,
        )
        .clicked()
        {
            self.open_ffmpeg_dir_dialog(ctx);
        }

        if let Some(caps) = &self.caps {
            ui.add_space(10.0);
            hairline(ui);
            ui.add_space(6.0);
            let enc = |e: Encoder| match e {
                Encoder::Nvenc => "NVENC",
                Encoder::Qsv => "QSV",
                Encoder::Amf => "AMF",
                Encoder::Software => "CPU",
            };
            let pl = if caps.placebo {
                self.lang.t("evet", "yes")
            } else {
                self.lang.t("hayır", "no")
            };
            ui.label(
                RichText::new(format!(
                    "H.264: {}, HEVC: {}, HEVC 10-bit: {}, libplacebo: {pl}",
                    enc(caps.h264),
                    enc(caps.hevc),
                    enc(caps.hevc10),
                ))
                .size(11.0)
                .color(INK2),
            );
        }

        if plan_dirty {
            self.finish = FinishState::None;
            self.recompute_plan();
        }
    }

    fn ui_short_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let running = self.job.is_some();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(self.lang.t("Dikey kısa video", "Vertical short"))
                    .size(16.0)
                    .strong()
                    .color(INK),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tape_button(ui, self.lang.t("Geri", "Back"), true, false).clicked() {
                    self.right_panel = RightPanel::Sheet;
                }
            });
        });
        hairline(ui);

        let Some(take) = self.takes.get(self.selected).cloned() else {
            return;
        };
        sheet_row(ui, self.lang.t("Klip", "Clip"), &take.clip.name());
        sheet_row(
            ui,
            self.lang.t("Çıktı", "Output"),
            &format!("{} x {} (9:16), H.264 SDR", shorts::W, shorts::H),
        );
        sheet_row(
            ui,
            self.lang.t("Aralık", "Range"),
            &format!(
                "{} – {} ({})",
                fmt_timecode(take.cut_in),
                fmt_timecode(take.cut_out),
                fmt_timecode(take.len())
            ),
        );

        ui.add_space(10.0);
        ui.label(
            RichText::new(self.lang.t(
                "Monitördeki kırmızı çerçeveyi sürükleyerek kadrajı ayarlayın. Klibin kesim noktaları kullanılır.",
                "Drag the red frame on the monitor to position the crop. Uses the clip's trim points.",
            ))
            .size(12.0)
            .color(INK2),
        );

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.lang.t("Konum", "Position")).size(12.0).color(INK2));
            ui.add(egui::Slider::new(&mut self.short_pos, 0.0..=1.0).show_value(false));
            ui.label(
                RichText::new(format!("%{}", (self.short_pos * 100.0).round() as i32))
                    .size(12.0)
                    .color(INK),
            );
        });

        ui.add_space(14.0);
        let can_export = !running && !self.dialog_open && self.tools.is_some() && self.caps.is_some();
        if red_button(
            ui,
            self.lang.t("Dikey videoyu kaydet…", "Save vertical video…"),
            can_export,
        )
        .clicked()
        {
            self.open_short_save_dialog(ctx);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_messages(ctx);
        if let Some(fc) = &mut self.frames {
            fc.poll(ctx);
        }
        self.handle_close(ctx);
        self.handle_drops(ctx);
        self.handle_keys(ctx);

        self.ui_top(ctx);
        self.ui_bottom(ctx);
        self.ui_strip(ctx);
        self.ui_center(ctx);

        // Visual feedback while dragging external files over the window.
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            let screen = ctx.screen_rect();
            ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop_outline")))
                .rect_stroke(screen.shrink(1.0), CornerRadius::ZERO, stroke(2.0, RED), StrokeKind::Inside);
        }

        self.handle_shot(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(mut j) = self.job.take() {
            j.stop.store(true, Relaxed);
            if let Some(h) = j.handle.take() {
                let start = Instant::now();
                while !h.is_finished() && start.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(25));
                }
                if h.is_finished() {
                    let _ = h.join();
                }
            }
        }
    }
}

fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

fn plain_text_button(ui: &mut egui::Ui, text: &str, active: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(13.0), INK);
    let size = galley.size() + Vec2::new(12.0, 8.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    if active || hovered {
        ui.painter().rect_filled(rect, CornerRadius::ZERO, INK);
    }
    let fg = if active || hovered { TAPE } else { INK };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(13.0),
        fg,
    );
    resp
}

fn tape_button(ui: &mut egui::Ui, text: &str, enabled: bool, active: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(13.0), INK);
    let size = Vec2::new(galley.size().x + 18.0, (galley.size().y + 10.0).max(26.0));
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hovered = enabled && resp.hovered();
    let (bg, fg, border) = if !enabled {
        (WELL, INK2, INK2)
    } else if active || hovered {
        (INK, TAPE, INK)
    } else {
        (TAPE, INK, INK)
    };
    ui.painter().rect_filled(rect, CornerRadius::ZERO, bg);
    ui.painter().rect_stroke(rect, CornerRadius::ZERO, stroke(1.0, border), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), fg);
    resp
}

fn red_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(13.0), TAPE);
    let size = Vec2::new((galley.size().x + 24.0).max(96.0), (galley.size().y + 12.0).max(30.0));
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hovered = enabled && resp.hovered();
    let (bg, fg, border) = if !enabled {
        (WELL, INK2, INK2)
    } else if hovered {
        (INK, TAPE, INK)
    } else {
        (RED, TAPE, INK)
    };
    ui.painter().rect_filled(rect, CornerRadius::ZERO, bg);
    ui.painter().rect_stroke(rect, CornerRadius::ZERO, stroke(1.0, border), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), fg);
    resp
}

fn hairline(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, stroke(1.0, INK));
}

fn sheet_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(68.0, 18.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(RichText::new(label).size(12.0).color(INK2));
            },
        );
        ui.add(egui::Label::new(RichText::new(value).size(13.0).color(INK)).wrap());
    });
    ui.add_space(2.0);
    hairline(ui);
    ui.add_space(4.0);
}

fn draw_hatch(painter: &egui::Painter, rect: Rect, spacing: f32, color: Color32) {
    if rect.width() <= 0.5 || rect.height() <= 0.5 {
        return;
    }
    let clipped = painter.with_clip_rect(rect);
    let h = rect.height();
    let s = stroke(1.0, color);
    let mut x = rect.left() - h;
    while x < rect.right() + h {
        clipped.line_segment(
            [Pos2::new(x, rect.bottom()), Pos2::new(x + h, rect.top())],
            s,
        );
        x += spacing;
    }
}

fn fit_rect(bounds: Rect, w: u32, h: u32) -> Rect {
    let bw = bounds.width().max(1.0);
    let bh = bounds.height().max(1.0);
    let ar = w.max(1) as f32 / h.max(1) as f32;
    let (rw, rh) = if bw / bh > ar { (bh * ar, bh) } else { (bw, bw / ar) };
    Rect::from_center_size(bounds.center(), Vec2::new(rw, rh))
}

fn draw_cover_image(painter: &egui::Painter, tid: egui::TextureId, tex_size: [usize; 2], dst: Rect) {
    let tw = tex_size[0].max(1) as f32;
    let th = tex_size[1].max(1) as f32;
    let src_ar = tw / th;
    let dst_ar = dst.width().max(1.0) / dst.height().max(1.0);
    let uv = if src_ar > dst_ar {
        let keep = dst_ar / src_ar;
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(Pos2::new(pad, 0.0), Pos2::new(1.0 - pad, 1.0))
    } else {
        let keep = src_ar / dst_ar;
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(Pos2::new(0.0, pad), Pos2::new(1.0, 1.0 - pad))
    };
    painter.image(tid, dst, uv, Color32::WHITE);
}

/// Compute proportional strip widths with a minimum width per clip; fits `avail_w` whenever possible.
pub fn compute_strip_widths(lengths: &[f64], avail_w: f32, min_w: f32, gap: f32) -> Vec<f32> {
    let n = lengths.len();
    if n == 0 {
        return Vec::new();
    }
    let usable = (avail_w - gap * (n.saturating_sub(1)) as f32).max(0.0);
    if (n as f32) * min_w >= usable {
        return vec![min_w; n];
    }
    let mut fixed = vec![false; n];
    let mut out = vec![min_w; n];
    loop {
        let fixed_sum: f32 = out.iter().zip(&fixed).filter(|(_, f)| **f).map(|(w, _)| *w).sum();
        let rem_w = (usable - fixed_sum).max(0.0);
        let rem_len: f64 = lengths
            .iter()
            .zip(&fixed)
            .filter(|(_, f)| !**f)
            .map(|(l, _)| l.max(0.01))
            .sum();
        if rem_len <= 0.0 {
            break;
        }
        let mut newly_fixed = false;
        for i in 0..n {
            if !fixed[i] {
                let w = ((lengths[i].max(0.01) / rem_len) as f32) * rem_w;
                if w < min_w {
                    out[i] = min_w;
                    fixed[i] = true;
                    newly_fixed = true;
                } else {
                    out[i] = w;
                }
            }
        }
        if !newly_fixed {
            break;
        }
    }
    out
}

fn time_to_strip_x(takes: &[Take], rects: &[Rect], at: f64) -> f32 {
    let mut acc = 0.0;
    for (take, rect) in takes.iter().zip(rects) {
        let len = take.len().max(0.001);
        if at <= acc + len {
            let frac = ((at - acc) / len).clamp(0.0, 1.0) as f32;
            return rect.left() + frac * rect.width();
        }
        acc += len;
    }
    rects.last().map_or(0.0, |r| r.right())
}

/// Reorder an item from `from` to insertion `slot` (`0..=items.len()`), remapping `selected` and `reference`.
pub fn reorder_takes<T>(
    items: &mut Vec<T>,
    from: usize,
    slot: usize,
    selected: &mut usize,
    reference: &mut Option<usize>,
) -> bool {
    if from >= items.len() || slot > items.len() {
        return false;
    }
    let target = if slot > from { slot - 1 } else { slot };
    if target == from {
        return false;
    }
    let item = items.remove(from);
    items.insert(target, item);
    *selected = remap_index(*selected, from, target);
    if let Some(r) = reference {
        *r = remap_index(*r, from, target);
    }
    true
}

fn remap_index(idx: usize, from: usize, target: usize) -> usize {
    if idx == from {
        target
    } else if from < target && idx > from && idx <= target {
        idx - 1
    } else if target < from && idx >= target && idx < from {
        idx + 1
    } else {
        idx
    }
}

fn remove_take<T>(
    items: &mut Vec<T>,
    idx: usize,
    selected: &mut usize,
    reference: &mut Option<usize>,
) {
    if idx >= items.len() {
        return;
    }
    items.remove(idx);
    *selected = if items.is_empty() { 0 } else { idx.min(items.len() - 1) };
    *reference = match *reference {
        Some(r) if r == idx => None,
        Some(r) if r > idx => Some(r - 1),
        other => other,
    };
}

fn expand_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            collect_dir(p, &mut out);
        } else if p.is_file() {
            out.push(p.clone());
        }
    }
    out
}

fn collect_dir(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_dir(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn show_in_folder(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(dir) = path.parent() {
            let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
        }
    }
}

fn write_ppm(path: &Path, image: &egui::ColorImage) {
    use std::io::Write;
    let [w, h] = image.size;
    let mut buf = Vec::with_capacity(32 + w * h * 3);
    let _ = write!(&mut buf, "P6\n{w} {h}\n255\n");
    for p in &image.pixels {
        buf.push(p.r());
        buf.push(p.g());
        buf.push(p.b());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, buf);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorder_forward_and_backward_tracks_indices() {
        let mut items = vec!['A', 'B', 'C', 'D'];
        let mut sel = 1; // B
        let mut r = Some(0); // A

        // Moving A (0) to slot 0 or 1 is a no-op.
        assert!(!reorder_takes(&mut items, 0, 0, &mut sel, &mut r));
        assert!(!reorder_takes(&mut items, 0, 1, &mut sel, &mut r));

        // Move A (0) after C (slot 3 -> lands at index 2).
        assert!(reorder_takes(&mut items, 0, 3, &mut sel, &mut r));
        assert_eq!(items, vec!['B', 'C', 'A', 'D']);
        assert_eq!(sel, 0); // still B
        assert_eq!(r, Some(2)); // still A

        // Move D (3) before C (slot 1 -> lands at index 1).
        assert!(reorder_takes(&mut items, 3, 1, &mut sel, &mut r));
        assert_eq!(items, vec!['B', 'D', 'C', 'A']);
        assert_eq!(sel, 0); // still B
        assert_eq!(r, Some(3)); // still A
    }

    #[test]
    fn strip_widths_respect_min_and_fit() {
        let w = compute_strip_widths(&[1.0, 99.0], 1000.0, 70.0, 1.5);
        assert_eq!(w.len(), 2);
        assert!((w[0] - 70.0).abs() < 1e-3);
        assert!((w[0] + w[1] + 1.5 - 1000.0).abs() < 1e-2);

        // Many clips exceed avail_w -> each stays at min_w so horizontal scroll activates.
        let many = compute_strip_widths(&[10.0; 20], 800.0, 70.0, 1.5);
        assert!(many.iter().all(|x| (*x - 70.0).abs() < 1e-3));
    }
}
