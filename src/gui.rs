//! Editing-bench desktop window for Tapesplice (eframe/egui 0.31).

use crate::engine::{self, Event, Report};
use crate::ff::{Caps, Codec, Tools};
use crate::frames::FrameCache;
use crate::i18n::{
    checking_sentence, done_sentence, encoder_label, fmt_bytes, fmt_hms, fmt_percent, fmt_timecode,
    light_label, picture_label, progress_sentence, sound_label, summary_sentence,
    system_time_to_iso, unreadable_sentence, why_sentence, Lang, SavedSettings,
};
use crate::plan::{plan, Mode, Options, Plan, Take};
use crate::probe::{probe, Clip};
use crate::shorts;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    FontTweak, IconData, Key, Layout, Margin, Pos2, Rect, Response, RichText, Sense, Shadow,
    Stroke, StrokeKind, TextStyle, Vec2, ViewportCommand,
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
const STRIP_H: f32 = 114.0;
const LABEL_COL_W: f32 = 92.0;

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

enum AutoRun {
    Join(PathBuf),
    Short(PathBuf),
}

enum ShotTrigger {
    Idle,
    Progress(f64),
    Done,
}

enum UiMsg {
    ToolsLocated(Option<Tools>),
    CapsReady(Caps),
    FreeSpace(PathBuf, Option<u64>),
    ProbeDone { clips: Vec<(Clip, String)>, failed: Vec<String> },
    JobEvent(Event),
    PickedAddFiles(Vec<PathBuf>),
    PickedFfmpegDir(PathBuf, Option<Tools>),
    PickedJoinOut(PathBuf),
    PickedShortOut(PathBuf),
    DialogClosed,
}

struct RunningJob {
    is_short: bool,
    hevc_note: bool,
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
    Done { report: Report, is_short: bool, hevc_note: bool },
    Failed(String),
}

struct ShotState {
    path: PathBuf,
    trigger: ShotTrigger,
    timer_since: Option<Instant>,
    requested: bool,
    captured: bool,
    frames_after_ready: u32,
}

#[cfg(test)]
struct TestRects {
    strip_clips: Vec<Rect>,
    scrub_track: Rect,
    scrub_in_x: f32,
    scrub_out_x: f32,
    reset_trim_btn: Rect,
    short_btn: Rect,
    lang_btn: Rect,
    short_crop_rect: Rect,
    monitor_img_rect: Rect,
}

#[cfg(test)]
impl Default for TestRects {
    fn default() -> Self {
        Self {
            strip_clips: Vec::new(),
            scrub_track: Rect::NOTHING,
            scrub_in_x: 0.0,
            scrub_out_x: 0.0,
            reset_trim_btn: Rect::NOTHING,
            short_btn: Rect::NOTHING,
            lang_btn: Rect::NOTHING,
            short_crop_rect: Rect::NOTHING,
            monitor_img_rect: Rect::NOTHING,
        }
    }
}

struct App {
    lang: Lang,
    saved: SavedSettings,
    persist_settings: bool,
    tools: Option<Tools>,
    tools_locating: bool,
    caps: Option<Caps>,
    caps_loading: bool,
    frames: Option<FrameCache>,

    takes: Vec<Take>,
    options: Options,
    plan: Option<Plan>,
    free_bytes: Option<u64>,
    free_dir: Option<PathBuf>,
    free_loading: bool,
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
    initial_cut: Option<(f64, f64)>,
    auto_run: Option<AutoRun>,
    #[cfg(test)]
    rects: TestRects,
}

pub fn run(initial_files: Vec<String>) -> i32 {
    let saved = SavedSettings::load();
    let paths: Vec<PathBuf> = initial_files.into_iter().map(PathBuf::from).collect();
    let viewport = egui::ViewportBuilder::default()
        .with_title("tapesplice")
        .with_icon(Arc::new(make_icon()))
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([900.0, 600.0])
        .with_drag_and_drop(true);
    let options = eframe::NativeOptions { viewport, ..Default::default() };

    match eframe::run_native(
        "tapesplice",
        options,
        Box::new(move |cc| {
            setup_style(&cc.egui_ctx);
            Ok(Box::new(App::new(cc.egui_ctx.clone(), saved, paths)))
        }),
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("tapesplice: {e}");
            1
        }
    }
}

/// 64x64 RGBA icon: tape-white square with ink border, two grey film pieces meeting at a slanted red cut line.
fn make_icon() -> IconData {
    const N: usize = 64;
    let mut rgba = vec![0u8; N * N * 4];
    let put = |buf: &mut [u8], x: usize, y: usize, c: Color32| {
        let i = (y * N + x) * 4;
        buf[i] = c.r();
        buf[i + 1] = c.g();
        buf[i + 2] = c.b();
        buf[i + 3] = 255;
    };
    for y in 0..N {
        for x in 0..N {
            // Outer 3 px ink border on tape-white square.
            if x < 3 || x >= N - 3 || y < 3 || y >= N - 3 {
                put(&mut rgba, x, y, INK);
                continue;
            }
            // Slanted cut line from (37, 7) to (27, 57): x_cut(y) = 32 + (32 - y) * 0.2
            let xf = x as f32 + 0.5;
            let yf = y as f32 + 0.5;
            let x_cut = 32.0 + (32.0 - yf) * 0.20;
            // Perpendicular distance to the line x - x_cut = 0 (normalized by sqrt(1 + 0.2^2)).
            let dist = (xf - x_cut).abs() / 1.0198;

            if y >= 7 && y < N - 7 && dist <= 2.2 {
                put(&mut rgba, x, y, RED);
                continue;
            }

            // Two grey film pieces inside [8..56] x [15..49].
            let in_film = x >= 8 && x < N - 8 && y >= 15 && y < N - 15;
            if in_film {
                let on_edge = x < 10 || x >= N - 10 || y < 17 || y >= N - 17;
                if on_edge {
                    put(&mut rgba, x, y, INK);
                } else if xf < x_cut {
                    put(&mut rgba, x, y, TABLE);
                } else {
                    put(&mut rgba, x, y, WELL);
                }
            } else {
                put(&mut rgba, x, y, TAPE);
            }
        }
    }
    IconData { rgba, width: N as u32, height: N as u32 }
}

fn setup_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut loaded = Vec::new();
    // Bahnschrift has a 20% hhea line gap and low ascent; shifting baseline down by 0.16 em
    // centres capitals optically in buttons and tape labels while keeping descenders inside row height.
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\bahnschrift.ttf") {
        let data = FontData::from_owned(bytes).tweak(FontTweak {
            baseline_offset_factor: 0.16,
            ..Default::default()
        });
        fonts.font_data.insert("bahnschrift".to_owned(), Arc::new(data));
        loaded.push("bahnschrift".to_owned());
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert("segoeui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        loaded.push("segoeui".to_owned());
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

fn parse_env_cut() -> Option<(f64, f64)> {
    let raw = std::env::var("TAPESPLICE_CUT").ok()?;
    let (a, b) = raw.trim().split_once('-')?;
    let cin = a.trim().parse::<f64>().ok()?;
    let cout = b.trim().parse::<f64>().ok()?;
    (cin.is_finite() && cout.is_finite()).then_some((cin, cout))
}

fn parse_env_shot() -> Option<ShotState> {
    let path = std::env::var("TAPESPLICE_SHOT").ok()?;
    if path.trim().is_empty() {
        return None;
    }
    let trigger = match std::env::var("TAPESPLICE_SHOT_AT").ok() {
        Some(v) => {
            let s = v.trim().to_ascii_lowercase();
            if s == "done" {
                ShotTrigger::Done
            } else if let Ok(f) = s.parse::<f64>() {
                ShotTrigger::Progress(f.clamp(0.0, 1.0))
            } else {
                ShotTrigger::Idle
            }
        }
        None => ShotTrigger::Idle,
    };
    Some(ShotState {
        path: PathBuf::from(path),
        trigger,
        timer_since: None,
        requested: false,
        captured: false,
        frames_after_ready: 0,
    })
}

fn parse_env_run() -> Option<AutoRun> {
    if let Ok(p) = std::env::var("TAPESPLICE_RUN_SHORT") {
        if !p.trim().is_empty() {
            return Some(AutoRun::Short(PathBuf::from(p)));
        }
    }
    if let Ok(p) = std::env::var("TAPESPLICE_RUN") {
        if !p.trim().is_empty() {
            return Some(AutoRun::Join(PathBuf::from(p)));
        }
    }
    None
}

fn save_settings_async(saved: SavedSettings) {
    std::thread::spawn(move || saved.save());
}

impl App {
    fn new(ctx: egui::Context, saved: SavedSettings, initial_files: Vec<PathBuf>) -> App {
        let lang = Lang::from_env().or(saved.lang).unwrap_or_else(Lang::detect);
        let (tx, rx) = mpsc::channel();

        let initial_view = std::env::var("TAPESPLICE_VIEW").ok().and_then(|v| {
            match v.trim().to_ascii_lowercase().as_str() {
                "settings" => Some(RightPanel::Settings),
                "short" => Some(RightPanel::Short),
                _ => None,
            }
        });
        let shot = parse_env_shot();
        let initial_cut = parse_env_cut();
        let auto_run = parse_env_run();

        // Locate FFmpeg on a background thread so startup never blocks the UI thread.
        let saved_ff = saved.ffmpeg_dir.clone();
        let tx_loc = tx.clone();
        let ctx_loc = ctx.clone();
        std::thread::spawn(move || {
            let found = Tools::locate(saved_ff.as_deref());
            let _ = tx_loc.send(UiMsg::ToolsLocated(found));
            ctx_loc.request_repaint();
        });

        App {
            lang,
            saved,
            persist_settings: true,
            tools: None,
            tools_locating: true,
            caps: None,
            caps_loading: false,
            frames: None,
            takes: Vec::new(),
            options: Options::default(),
            plan: None,
            free_bytes: None,
            free_dir: None,
            free_loading: false,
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
            initial_cut,
            auto_run,
            #[cfg(test)]
            rects: TestRects::default(),
        }
    }

    fn set_tools(&mut self, ctx: &egui::Context, tools: Tools) {
        self.tools = Some(tools.clone());
        self.tools_locating = false;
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
                    Ok(c) => {
                        let sort_time = if !c.created.is_empty() {
                            c.created.clone()
                        } else {
                            std::fs::metadata(&p)
                                .ok()
                                .and_then(|m| m.modified().ok())
                                .map(system_time_to_iso)
                                .unwrap_or_default()
                        };
                        clips.push((c, sort_time));
                    }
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

    fn request_free_space(&mut self, ctx: &egui::Context) {
        let dir = self.takes.first().and_then(|t| {
            let p = t.clip.path.parent().filter(|p| !p.as_os_str().is_empty());
            p.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok())
        });
        if dir == self.free_dir {
            return;
        }
        self.free_dir = dir.clone();
        self.free_bytes = None;
        let Some(dir) = dir else {
            self.free_loading = false;
            return;
        };
        self.free_loading = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let bytes = engine::free_space(&dir);
            let _ = tx.send(UiMsg::FreeSpace(dir, bytes));
            ctx.request_repaint();
        });
    }

    fn recompute_plan(&mut self, ctx: &egui::Context) {
        self.plan = plan(&self.takes, &self.options);
        if self.takes.is_empty() {
            self.selected = 0;
            self.playhead = 0.0;
            self.free_dir = None;
            self.free_bytes = None;
            self.free_loading = false;
            if self.right_panel == RightPanel::Short {
                self.right_panel = RightPanel::Sheet;
            }
        } else {
            self.selected = self.selected.min(self.takes.len() - 1);
            if let Some(t) = self.takes.get(self.selected) {
                self.playhead = self.playhead.clamp(0.0, t.clip.duration);
            }
            self.request_free_space(ctx);
        }
    }

    fn poll_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                UiMsg::ToolsLocated(found) => {
                    self.tools_locating = false;
                    if let Some(t) = found {
                        self.set_tools(ctx, t);
                    }
                }
                UiMsg::CapsReady(caps) => {
                    let placebo = caps.placebo;
                    self.caps = Some(caps);
                    self.caps_loading = false;
                    if let Some(fc) = &mut self.frames {
                        fc.set_placebo(placebo);
                    }
                }
                UiMsg::FreeSpace(dir, bytes) => {
                    if self.free_dir.as_ref() == Some(&dir) {
                        self.free_bytes = bytes;
                        self.free_loading = false;
                    }
                }
                UiMsg::ProbeDone { mut clips, failed } => {
                    self.probing = self.probing.saturating_sub(1);
                    let was_empty = self.takes.is_empty();
                    if was_empty {
                        sort_probed_clips(&mut clips);
                    }
                    for (c, _) in clips {
                        self.takes.push(Take::new(c));
                    }
                    self.unreadable = failed;
                    if was_empty && !self.takes.is_empty() {
                        self.selected = 0;
                        self.playhead = 0.0;
                        if let Some((a, b)) = self.initial_cut.take() {
                            if let Some(t0) = self.takes.first_mut() {
                                let dur = t0.clip.duration;
                                let min_len = min_cut_len(t0);
                                let cin = a.clamp(0.0, (dur - min_len).max(0.0));
                                let cout = b.clamp((cin + min_len).min(dur), dur);
                                t0.cut_in = cin;
                                t0.cut_out = cout;
                                self.playhead = cin;
                            }
                        }
                        if let Some(view) = self.initial_view.take() {
                            self.right_panel = view;
                        }
                    }
                    self.recompute_plan(ctx);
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
                        let (is_short, hevc_note) = self
                            .job
                            .as_ref()
                            .map_or((false, false), |j| (j.is_short, j.hevc_note));
                        self.finish_job();
                        self.finish = FinishState::Done { report, is_short, hevc_note };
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
                UiMsg::PickedFfmpegDir(dir, found) => {
                    self.dialog_open = false;
                    if let Some(t) = found {
                        self.saved.ffmpeg_dir = Some(dir);
                        save_settings_async(self.saved.clone());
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

    fn maybe_auto_run(&mut self, ctx: &egui::Context) {
        if self.auto_run.is_none()
            || self.job.is_some()
            || self.probing > 0
            || self.tools_locating
            || self.caps_loading
            || self.takes.is_empty()
            || self.plan.is_none()
        {
            return;
        }
        if let Some(run) = self.auto_run.take() {
            match run {
                AutoRun::Join(out) => self.start_join(ctx, out),
                AutoRun::Short(out) => {
                    self.selected = 0;
                    self.start_short(ctx, out);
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
                    let found = Tools::in_dir(&dir);
                    let _ = tx.send(UiMsg::PickedFfmpegDir(dir, found));
                }
                None => {
                    let _ = tx.send(UiMsg::DialogClosed);
                }
            }
            ctx.request_repaint();
        });
    }

    fn open_join_save_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_open || self.job.is_some() {
            return;
        }
        let Some(first) = self.takes.first() else {
            return;
        };
        self.dialog_open = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let first_path = first.clip.path.clone();
        let default_name = self.lang.t("birlesik.mp4", "joined.mp4").to_string();
        std::thread::spawn(move || {
            let dir = first_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .or_else(|| std::env::current_dir().ok());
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
        if self.dialog_open || self.job.is_some() {
            return;
        }
        let Some(take) = self.takes.get(self.selected) else {
            return;
        };
        self.dialog_open = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let clip_path = take.clip.path.clone();
        let stem = clip_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "video".into());
        let suffix = self.lang.t("dikey", "short");
        let default_name = format!("{stem}_{suffix}.mp4");
        std::thread::spawn(move || {
            let dir = clip_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .or_else(|| std::env::current_dir().ok());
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
        let all_untrimmed_copy = p.items.iter().zip(&takes).all(|(it, tk)| {
            it.copy
                && !tk.trimmed_start()
                && !tk.trimmed_end()
                && tk.clip.preroll == 0
                && !tk.clip.overhang()
        }) && takes.windows(2).all(|w| w[0].clip.extradata == w[1].clip.extradata);
        let hevc_note = p.target.codec == Codec::Hevc && !all_untrimmed_copy;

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
            // On Windows std::fs::rename does not overwrite an existing destination; remove it
            // beforehand unless it is one of the input clips.
            if out.exists() && !takes.iter().any(|k| is_same_file(&k.clip.path, &out)) {
                let _ = std::fs::remove_file(&out);
            }
            engine::join(&tools, &caps, &takes, &p, &out, &stop_bg, &send);
        });
        self.job = Some(RunningJob {
            is_short: false,
            hevc_note,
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
            if out.exists() && !is_same_file(&take.clip.path, &out) {
                let _ = std::fs::remove_file(&out);
            }
            shorts::export(&tools, &caps, &take, pos, &out, &stop_bg, &send);
        });
        self.job = Some(RunningJob {
            is_short: true,
            hevc_note: false,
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
        if self.takes.is_empty() || self.job.is_some() || ctx.wants_keyboard_input() {
            return;
        }
        let mut left = false;
        let mut right = false;
        let mut shift = false;
        let mut key_i = false;
        let mut key_o = false;
        let mut del = false;
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                    match key {
                        Key::ArrowLeft => {
                            left = true;
                            shift |= modifiers.shift || i.modifiers.shift;
                        }
                        Key::ArrowRight => {
                            right = true;
                            shift |= modifiers.shift || i.modifiers.shift;
                        }
                        Key::I => key_i = true,
                        Key::O => key_o = true,
                        Key::Delete => del = true,
                        _ => {}
                    }
                }
            }
        });

        let Some(take) = self.takes.get_mut(self.selected) else {
            return;
        };
        let dur = take.clip.duration;
        let step = if shift { 1.0 } else { take.clip.fps.step() };
        let min_len = min_cut_len(take);
        let mut dirty = false;

        if left {
            self.playhead = (self.playhead - step).clamp(0.0, dur);
        }
        if right {
            self.playhead = (self.playhead + step).clamp(0.0, dur);
        }
        if key_i {
            take.cut_in = self.playhead.clamp(0.0, (take.cut_out - min_len).max(0.0));
            dirty = true;
        }
        if key_o {
            take.cut_out = self.playhead.clamp((take.cut_in + min_len).min(dur), dur);
            dirty = true;
        }
        if del {
            remove_take(
                &mut self.takes,
                self.selected,
                &mut self.selected,
                &mut self.options.reference,
            );
            self.playhead = self.takes.get(self.selected).map_or(0.0, |t| t.cut_in);
            dirty = true;
        }
        if dirty {
            self.finish = FinishState::None;
            self.recompute_plan(ctx);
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
        if self.shot.is_none() {
            return;
        }
        // Check for screenshot result event.
        let shot_image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let (Some(img), Some(st)) = (shot_image, &mut self.shot) {
            if !st.captured {
                st.captured = true;
                write_ppm(&st.path, &img);
                if let Some(j) = &self.job {
                    j.stop.store(true, Relaxed);
                    self.closing_since = Some(Instant::now());
                    ctx.request_repaint_after(Duration::from_millis(50));
                } else {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            return;
        }

        let loading = self.tools_locating
            || self.probing > 0
            || self.caps_loading
            || self.free_loading
            || self.frames.as_ref().is_some_and(FrameCache::is_busy);
        let job_done = self.job.as_ref().map(|j| j.done);
        let finished = !matches!(self.finish, FinishState::None);
        let waiting_for_auto = self.auto_run.is_some();

        let Some(st) = &mut self.shot else { return };
        if st.captured {
            return;
        }
        if st.requested {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }

        match st.trigger {
            ShotTrigger::Idle => {
                if loading {
                    st.timer_since = None;
                    st.frames_after_ready = 0;
                    ctx.request_repaint_after(Duration::from_millis(100));
                } else {
                    st.frames_after_ready += 1;
                    if st.frames_after_ready >= 2 {
                        let since = *st.timer_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_millis(1500) {
                            st.requested = true;
                            ctx.send_viewport_cmd(ViewportCommand::Screenshot(
                                egui::UserData::default(),
                            ));
                        } else {
                            ctx.request_repaint_after(Duration::from_millis(100));
                        }
                    } else {
                        ctx.request_repaint();
                    }
                }
            }
            ShotTrigger::Progress(frac) => {
                if waiting_for_auto || loading {
                    return;
                }
                let reached = job_done.is_some_and(|d| d >= frac) || finished;
                if reached {
                    st.requested = true;
                    ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
                }
            }
            ShotTrigger::Done => {
                if !finished || waiting_for_auto {
                    st.timer_since = None;
                    return;
                }
                let since = *st.timer_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_secs(2) {
                    st.requested = true;
                    ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
                } else {
                    ctx.request_repaint_after(Duration::from_millis(100));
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
                    ui.label(RichText::new("tapesplice").size(15.0).strong().color(INK));

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let lang_label = match self.lang {
                            Lang::Tr => "TR / EN",
                            Lang::En => "EN / TR",
                        };
                        let lang_resp = plain_text_button(ui, lang_label, false);
                        #[cfg(test)]
                        {
                            self.rects.lang_btn = lang_resp.rect;
                        }
                        if lang_resp.clicked() {
                            self.lang = self.lang.toggle();
                            self.saved.lang = Some(self.lang);
                            if self.persist_settings {
                                save_settings_async(self.saved.clone());
                            }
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

                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if let Some(j) = &self.job {
                                let msg = if let Some(frac) = j.checking {
                                    checking_sentence(self.lang, frac)
                                } else {
                                    let total = if j.is_short { 1 } else { self.takes.len() };
                                    progress_sentence(self.lang, j.done, j.left, j.take, total)
                                };
                                ui.add(
                                    egui::Label::new(RichText::new(msg).size(13.0).color(INK))
                                        .wrap(),
                                );
                            } else {
                                let main_msg: Option<(String, Color32)> = match &self.finish {
                                    FinishState::Failed(err) => Some((err.clone(), RED)),
                                    FinishState::Done { report, is_short, hevc_note } => {
                                        let msg = done_sentence(
                                            self.lang,
                                            report,
                                            *is_short,
                                            *hevc_note,
                                        );
                                        let col =
                                            if *is_short || report.clean() { INK } else { RED };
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
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(text).size(13.0).color(col),
                                                )
                                                .wrap(),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(unread).size(11.0).color(RED),
                                                )
                                                .wrap(),
                                            );
                                        });
                                    } else {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(unread).size(13.0).color(RED),
                                            )
                                            .wrap(),
                                        );
                                    }
                                } else if let Some((text, col)) = main_msg {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(text).size(13.0).color(col),
                                        )
                                        .wrap(),
                                    );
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
                        let (swatch, _) =
                            ui.allocate_exact_size(Vec2::new(18.0, 8.0), Sense::hover());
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
                let running = self.job.is_some();

                let mut clicked_idx: Option<usize> = None;
                let mut drop_move: Option<(usize, usize)> = None;

                egui::ScrollArea::horizontal()
                    .id_salt("film_strip_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let (canvas, _) = ui.allocate_exact_size(
                            Vec2::new(total_w.max(avail_w), STRIP_H),
                            Sense::hover(),
                        );

                        let mut clip_rects = Vec::with_capacity(self.takes.len());
                        let mut x = canvas.left();
                        for &w in &widths {
                            clip_rects.push(Rect::from_min_size(
                                Pos2::new(x, canvas.top()),
                                Vec2::new(w, STRIP_H),
                            ));
                            x += w + STRIP_GAP;
                        }
                        #[cfg(test)]
                        {
                            self.rects.strip_clips = clip_rects.clone();
                        }

                        for (i, rect) in clip_rects.iter().copied().enumerate() {
                            let Some(take) = self.takes.get(i) else { continue };
                            let id = ui.id().with(("strip_clip", i));
                            let resp = ui.interact(rect, id, Sense::click_and_drag());
                            if resp.clicked() && !running {
                                clicked_idx = Some(i);
                            }
                            if resp.drag_started() && !running {
                                self.dragging_clip = Some(i);
                                if self.selected != i {
                                    self.selected = i;
                                    self.playhead = take.cut_in;
                                }
                            }

                            let is_copy = self
                                .plan
                                .as_ref()
                                .and_then(|p| p.items.get(i))
                                .is_none_or(|it| it.copy);
                            let is_selected = i == self.selected;

                            // Tape header (22 px)
                            let tape_h = 22.0;
                            let tape_rect =
                                Rect::from_min_size(rect.min, Vec2::new(rect.width(), tape_h));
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
                                Pos2::new(
                                    name_right.max(tape_rect.left() + 12.0),
                                    tape_rect.bottom(),
                                ),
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
                                        Pos2::new(
                                            film_rect.left() + k as f32 * tile_w,
                                            film_rect.top(),
                                        ),
                                        Vec2::new(tile_w, film_rect.height()),
                                    );
                                    if let Some((tid, size)) = fc.get_thumb(&take.clip, t, thumb_h)
                                    {
                                        draw_cover_image(ui.painter(), tid, size, tile);
                                    }
                                }
                            }

                            // 6 px diagonal ink hatch band along bottom edge for re-encoded clips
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
                                ui.painter().vline(gx, rect.y_range(), stroke(1.5, RED));
                            }
                        }

                        // Drag reorder insertion mark
                        if let Some(from) = self.dragging_clip {
                            if !clip_rects.is_empty() {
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
                        }

                        // Travelling red progress line while joining
                        if let Some(j) = &self.job {
                            if !j.is_short && !clip_rects.is_empty() {
                                let px = time_to_strip_x(&self.takes, &clip_rects, j.at);
                                ui.painter().vline(px, canvas.y_range(), stroke(2.0, RED));
                                let tc = fmt_hms(j.at);
                                let galley = ui.painter().layout_no_wrap(
                                    tc,
                                    FontId::proportional(11.0),
                                    TAPE,
                                );
                                let tag_w = galley.size().x + 8.0;
                                let tag_h = galley.size().y + 4.0;
                                let tag_x = (px - tag_w * 0.5).clamp(
                                    canvas.left(),
                                    (canvas.right() - tag_w).max(canvas.left()),
                                );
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
                        if let Some(t) = self.takes.get(idx) {
                            self.selected = idx;
                            self.playhead = t.cut_in;
                        }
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
                        self.recompute_plan(ctx);
                    }
                }
            });
    }

    fn ui_center(&mut self, ctx: &egui::Context, hovering_files: bool) {
        if self.tools_locating {
            let frame = egui::Frame::NONE.fill(WELL).inner_margin(Margin::ZERO);
            egui::CentralPanel::default().frame(frame).show(ctx, |_| {});
            return;
        }
        if self.tools.is_none() {
            self.ui_ffmpeg_missing(ctx);
            return;
        }
        if self.takes.is_empty() && self.right_panel != RightPanel::Settings {
            self.ui_empty_well(ctx, hovering_files);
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
                    self.draw_empty_well_content(ui, left_rect, hovering_files);
                } else {
                    self.ui_monitor(ui, ctx);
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
                                RightPanel::Sheet => self.ui_sheet(ui, ctx),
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
                    "Tapesplice videoları okumak ve birleştirmek için FFmpeg kullanır.",
                    "Tapesplice uses FFmpeg to read and join videos.",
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

    fn ui_empty_well(&mut self, ctx: &egui::Context, hovering_files: bool) {
        let frame = egui::Frame::NONE.fill(WELL).inner_margin(Margin::ZERO);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let rect = ui.max_rect();
            self.draw_empty_well_content(ui, rect, hovering_files);
        });
    }

    fn draw_empty_well_content(&mut self, ui: &mut egui::Ui, rect: Rect, hovering_files: bool) {
        let pad_x = 12.0;
        let bottom_pad = 12.0;
        let lane_rect = Rect::from_min_max(
            Pos2::new(rect.left() + pad_x, (rect.bottom() - bottom_pad - STRIP_H).max(rect.top() + 120.0)),
            Pos2::new(rect.right() - pad_x, rect.bottom() - bottom_pad),
        );

        // Prompt directly above the empty film lane, left aligned with the lane.
        let prompt_bottom = lane_rect.top() - 22.0;
        let prompt_h = 80.0;
        let prompt_rect = Rect::from_min_max(
            Pos2::new(lane_rect.left(), (prompt_bottom - prompt_h).max(rect.top() + 16.0)),
            Pos2::new(lane_rect.right(), prompt_bottom),
        );
        let ctx = ui.ctx().clone();
        ui.scope_builder(egui::UiBuilder::new().max_rect(prompt_rect), |ui| {
            ui.label(
                RichText::new(self.lang.t("Videoları buraya bırak", "Drop videos here"))
                    .size(28.0)
                    .color(INK),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let btn_h = 26.0;
                let or_text = self.lang.t("ya da", "or");
                let galley = ui.painter().layout_no_wrap(
                    or_text.to_string(),
                    FontId::proportional(13.0),
                    INK2,
                );
                let (or_rect, _) =
                    ui.allocate_exact_size(Vec2::new(galley.size().x, btn_h), Sense::hover());
                // Same font size & vertical centring as tape_button keeps both on the exact same baseline.
                ui.painter().text(
                    Pos2::new(or_rect.left(), or_rect.center().y),
                    Align2::LEFT_CENTER,
                    or_text,
                    FontId::proportional(13.0),
                    INK2,
                );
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

        // Empty film lane: five empty frames split by ink hairlines, sprocket-free.
        let p = ui.painter();
        let frame_w = lane_rect.width() / 5.0;
        for k in 1..5 {
            let x = (lane_rect.left() + k as f32 * frame_w).round();
            p.vline(x, lane_rect.y_range(), stroke(1.0, INK));
        }
        let outline = if hovering_files { stroke(2.0, RED) } else { stroke(1.0, INK) };
        p.rect_stroke(lane_rect, CornerRadius::ZERO, outline, StrokeKind::Inside);
    }

    fn ui_monitor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(take) = self.takes.get(self.selected).cloned() else {
            return;
        };
        let running = self.job.is_some();
        let avail = ui.available_rect_before_wrap();
        let scrub_h = 68.0;
        let pad = 12.0;

        let monitor_rect = Rect::from_min_max(
            Pos2::new(avail.left() + pad, avail.top() + pad),
            Pos2::new(
                avail.right() - pad,
                (avail.bottom() - scrub_h - pad).max(avail.top() + 80.0),
            ),
        );
        ui.painter().rect_filled(monitor_rect, CornerRadius::ZERO, INK);

        let (dw, dh) = take.clip.display();
        let img_rect = fit_rect(monitor_rect, dw, dh);
        #[cfg(test)]
        {
            self.rects.monitor_img_rect = img_rect;
        }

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
            #[cfg(test)]
            {
                self.rects.short_crop_rect = crop_rect;
            }

            let drag_resp = ui.interact(img_rect, ui.id().with("short_crop_drag"), Sense::drag());
            if drag_resp.dragged() && !running {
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
        let x_to_t =
            |x: f32| (((x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0) as f64) * dur;

        let x_in = t_to_x(take.cut_in);
        let x_out = t_to_x(take.cut_out);

        let resp = ui.interact(hit_rect, ui.id().with("monitor_scrub"), Sense::click_and_drag());
        let mut plan_dirty = false;
        if !running {
            if resp.drag_started() || resp.clicked() {
                let origin = ui
                    .ctx()
                    .input(|i| i.pointer.press_origin())
                    .or_else(|| resp.interact_pointer_pos());
                if let Some(pos) = origin {
                    let d_in = (pos.x - x_in).abs();
                    let d_out = (pos.x - x_out).abs();
                    if d_in <= 9.0 && d_in <= d_out {
                        self.scrub_drag = ScrubDrag::CutIn;
                    } else if d_out <= 9.0 {
                        self.scrub_drag = ScrubDrag::CutOut;
                    } else {
                        self.scrub_drag = ScrubDrag::Playhead;
                    }
                }
            }
            if (resp.dragged() || resp.clicked()) && self.scrub_drag != ScrubDrag::None {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let t = x_to_t(pos.x);
                    let min_len = min_cut_len(&take);
                    if let Some(cur) = self.takes.get_mut(self.selected) {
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
            }
        }
        if resp.drag_stopped() || running {
            self.scrub_drag = ScrubDrag::None;
        }
        if plan_dirty {
            self.finish = FinishState::None;
            self.recompute_plan(ctx);
        }

        let Some(cur) = self.takes.get(self.selected) else { return };
        let x_in = t_to_x(cur.cut_in);
        let x_out = t_to_x(cur.cut_out);
        let x_play = t_to_x(self.playhead);
        #[cfg(test)]
        {
            self.rects.scrub_track = track;
            self.rects.scrub_in_x = x_in;
            self.rects.scrub_out_x = x_out;
        }

        let p = ui.painter();
        p.rect_filled(track, CornerRadius::ZERO, WELL);
        let active_rect =
            Rect::from_min_max(Pos2::new(x_in, track.top()), Pos2::new(x_out, track.bottom()));
        p.rect_filled(active_rect, CornerRadius::ZERO, TAPE);
        if x_in > track.left() + 0.5 {
            draw_hatch(p, Rect::from_min_max(track.min, Pos2::new(x_in, track.bottom())), 5.0, INK);
        }
        if x_out < track.right() - 0.5 {
            draw_hatch(p, Rect::from_min_max(Pos2::new(x_out, track.top()), track.max), 5.0, INK);
        }
        p.rect_stroke(track, CornerRadius::ZERO, stroke(1.0, INK), StrokeKind::Inside);

        let cut_top = track.top() - 4.0;
        let cut_bot = track.bottom() + 4.0;
        p.vline(x_in, cut_top..=cut_bot, stroke(2.0, RED));
        p.hline(x_in..=(x_in + 5.0), cut_top, stroke(2.0, RED));
        p.hline(x_in..=(x_in + 5.0), cut_bot, stroke(2.0, RED));

        p.vline(x_out, cut_top..=cut_bot, stroke(2.0, RED));
        p.hline((x_out - 5.0)..=x_out, cut_top, stroke(2.0, RED));
        p.hline((x_out - 5.0)..=x_out, cut_bot, stroke(2.0, RED));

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

    fn ui_sheet(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
                ui.add(egui::Label::new(RichText::new(sentence).size(13.0).color(INK)).wrap());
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
        let min_len = min_cut_len(&take);
        let dur = clip.duration;
        let is_trimmed = take.trimmed_start() || take.trimmed_end();
        let is_ref = self.options.reference == Some(self.selected);
        let mut plan_dirty = false;

        ui.horizontal_wrapped(|ui| {
            if tape_button(ui, self.lang.t("Başı buradan", "Start here"), !running, false).clicked()
            {
                if let Some(cur) = self.takes.get_mut(self.selected) {
                    cur.cut_in = self.playhead.clamp(0.0, (cur.cut_out - min_len).max(0.0));
                    plan_dirty = true;
                }
            }
            if tape_button(ui, self.lang.t("Sonu burada", "End here"), !running, false).clicked() {
                if let Some(cur) = self.takes.get_mut(self.selected) {
                    cur.cut_out = self.playhead.clamp((cur.cut_in + min_len).min(dur), dur);
                    plan_dirty = true;
                }
            }
            let reset_resp = tape_button(
                ui,
                self.lang.t("Kesimi geri al", "Reset trim"),
                !running && is_trimmed,
                false,
            );
            #[cfg(test)]
            {
                self.rects.reset_trim_btn = reset_resp.rect;
            }
            if reset_resp.clicked() {
                if let Some(cur) = self.takes.get_mut(self.selected) {
                    cur.cut_in = 0.0;
                    cur.cut_out = dur;
                    plan_dirty = true;
                }
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let short_resp = tape_button(
                ui,
                self.lang.t("Dikey kısa video…", "Vertical short…"),
                !running,
                false,
            );
            #[cfg(test)]
            {
                self.rects.short_btn = short_resp.rect;
            }
            if short_resp.clicked() {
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
            self.recompute_plan(ctx);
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
        let lang = self.lang;
        sheet_row_ui(ui, lang.t("Biçim", "Mode"), |ui| {
            ui.add_enabled_ui(!running, |ui| {
                if ui
                    .radio_value(
                        &mut self.options.mode,
                        Mode::Keep,
                        lang.t("Kaliteyi koru", "Keep the quality"),
                    )
                    .changed()
                {
                    plan_dirty = true;
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(lang.t(
                            "Uyan klipler yeniden sıkıştırılmadan kopyalanır, yalnızca kalanlar çevrilir.",
                            "Matching clips are copied untouched, only the others are converted.",
                        ))
                        .size(11.0)
                        .color(INK2),
                    )
                    .wrap(),
                );

                ui.add_space(8.0);
                if ui
                    .radio_value(
                        &mut self.options.mode,
                        Mode::Everywhere,
                        lang.t("Her yerde açılsın", "Plays everywhere"),
                    )
                    .changed()
                {
                    plan_dirty = true;
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(lang.t(
                            "Hepsi H.264 SDR olarak çevrilir. iPhone ve televizyonda da açılır, daha uzun sürer.",
                            "Everything becomes H.264 SDR. Also plays on iPhones and TVs, takes longer.",
                        ))
                        .size(11.0)
                        .color(INK2),
                    )
                    .wrap(),
                );
            });
        });

        sheet_row_ui(ui, lang.t("Kare hızı", "Frame rate"), |ui| {
            ui.add_enabled_ui(!running, |ui| {
                if ui
                    .checkbox(
                        &mut self.options.force_steady,
                        lang.t(
                            "Kare aralığı düzensiz olanları da çevir",
                            "Also re-encode clips with uneven frame spacing",
                        ),
                    )
                    .changed()
                {
                    plan_dirty = true;
                }
            });
        });

        let ff_path = self
            .tools
            .as_ref()
            .and_then(|t| t.ffmpeg.parent())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| lang.t("Bulunamadı", "Not found").to_string());
        let mut pick_ffmpeg = false;
        sheet_row_ui(ui, "FFmpeg", |ui| {
            ui.add(egui::Label::new(RichText::new(ff_path).size(12.0).color(INK)).wrap());
            ui.add_space(4.0);
            if tape_button(
                ui,
                lang.t("Değiştir", "Change"),
                !running && !self.dialog_open,
                false,
            )
            .clicked()
            {
                pick_ffmpeg = true;
            }
        });
        if pick_ffmpeg {
            self.open_ffmpeg_dir_dialog(ctx);
        }

        let enc_val = match &self.caps {
            Some(caps) => encoder_label(lang, caps),
            None => lang.t("Denetleniyor…", "Checking…"),
        };
        sheet_row(ui, lang.t("Kodlayıcı", "Encoder"), enc_val);

        if plan_dirty {
            self.finish = FinishState::None;
            self.recompute_plan(ctx);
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
        ui.add_space(4.0);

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

        let lang = self.lang;
        sheet_row_ui(ui, lang.t("Konum", "Position"), |ui| {
            ui.horizontal(|ui| {
                let pct_text = fmt_percent(lang, (self.short_pos * 100.0).round() as u32);
                let slider_w = (ui.available_width() - 44.0).max(60.0);
                hairline_slider(ui, &mut self.short_pos, slider_w, !running);
                ui.label(RichText::new(pct_text).size(12.0).color(INK));
            });
        });

        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(lang.t(
                    "Monitördeki kırmızı çerçeveyi sürükleyerek kadrajı ayarlayın. Klibin kesim noktaları kullanılır.",
                    "Drag the red frame on the monitor to position the crop. Uses the clip's trim points.",
                ))
                .size(12.0)
                .color(INK2),
            )
            .wrap(),
        );

        ui.add_space(14.0);
        let can_export =
            !running && !self.dialog_open && self.tools.is_some() && self.caps.is_some();
        if red_button(
            ui,
            lang.t("Dikey videoyu kaydet…", "Save vertical video…"),
            can_export,
        )
        .clicked()
        {
            self.open_short_save_dialog(ctx);
        }
    }
}

impl App {
    fn ui(&mut self, ctx: &egui::Context) {
        self.poll_messages(ctx);
        if let Some(fc) = &mut self.frames {
            fc.poll(ctx);
        }
        self.maybe_auto_run(ctx);
        self.handle_close(ctx);
        self.handle_drops(ctx);
        self.handle_keys(ctx);

        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());

        self.ui_top(ctx);
        self.ui_bottom(ctx);
        self.ui_strip(ctx);
        self.ui_center(ctx, hovering_files);

        // When clips are already loaded, show a red drop outline on the window while dragging files.
        if hovering_files && !self.takes.is_empty() {
            let screen = ctx.screen_rect();
            ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop_outline"),
            ))
            .rect_stroke(
                screen.shrink(1.0),
                CornerRadius::ZERO,
                stroke(2.0, RED),
                StrokeKind::Inside,
            );
        }

        self.handle_shot(ctx);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui(ctx);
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
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), fg);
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

/// Minimum remaining length when trimming: always at least 2 frames.
fn min_cut_len(take: &Take) -> f64 {
    2.0 * take.clip.fps.step()
}

/// Square hairline slider with a 3 px red tick as handle (no circle).
fn hairline_slider(ui: &mut egui::Ui, value: &mut f64, width: f32, enabled: bool) -> Response {
    let sense = if enabled { Sense::click_and_drag() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width.max(24.0), 20.0), sense);
    if enabled && (resp.clicked() || resp.dragged()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            *value = (((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0)) as f64;
        }
    }
    let y = rect.center().y.round();
    let p = ui.painter();
    let track_col = if enabled { INK } else { INK2 };
    p.hline(rect.x_range(), y, stroke(1.0, track_col));
    p.vline(rect.left(), (y - 3.0)..=(y + 3.0), stroke(1.0, track_col));
    p.vline(rect.right(), (y - 3.0)..=(y + 3.0), stroke(1.0, track_col));

    let x = rect.left() + ((*value as f32).clamp(0.0, 1.0)) * rect.width();
    let handle = Rect::from_center_size(Pos2::new(x, y), Vec2::new(3.0, 14.0));
    p.rect_filled(handle, CornerRadius::ZERO, if enabled { RED } else { INK2 });
    resp
}

fn hairline(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, stroke(1.0, INK));
}

fn sheet_row(ui: &mut egui::Ui, label: &str, value: &str) {
    sheet_row_ui(ui, label, |ui| {
        ui.add(egui::Label::new(RichText::new(value).size(13.0).color(INK)).wrap());
    });
}

fn sheet_row_ui(ui: &mut egui::Ui, label: &str, add_value: impl FnOnce(&mut egui::Ui)) {
    let total_w = ui.available_width();
    let val_w = (total_w - LABEL_COL_W - 8.0).max(60.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(LABEL_COL_W, 18.0),
            Layout::left_to_right(Align::Min),
            |ui| {
                ui.set_min_width(LABEL_COL_W);
                ui.label(RichText::new(label).size(12.0).color(INK2));
            },
        );
        ui.allocate_ui_with_layout(
            Vec2::new(val_w, 18.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_max_width(val_w);
                add_value(ui);
            },
        );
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
        clipped.line_segment([Pos2::new(x, rect.bottom()), Pos2::new(x + h, rect.top())], s);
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

fn draw_cover_image(
    painter: &egui::Painter,
    tid: egui::TextureId,
    tex_size: [usize; 2],
    dst: Rect,
) {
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

fn sort_probed_clips(clips: &mut [(Clip, String)]) {
    clips.sort_by(|(ca, ta), (cb, tb)| {
        (ta.is_empty(), ta.as_str(), ca.name().to_lowercase()).cmp(&(
            tb.is_empty(),
            tb.as_str(),
            cb.name().to_lowercase(),
        ))
    });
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

fn is_same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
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

        assert!(!reorder_takes(&mut items, 0, 0, &mut sel, &mut r));
        assert!(!reorder_takes(&mut items, 0, 1, &mut sel, &mut r));

        assert!(reorder_takes(&mut items, 0, 3, &mut sel, &mut r));
        assert_eq!(items, vec!['B', 'C', 'A', 'D']);
        assert_eq!(sel, 0);
        assert_eq!(r, Some(2));

        assert!(reorder_takes(&mut items, 3, 1, &mut sel, &mut r));
        assert_eq!(items, vec!['B', 'D', 'C', 'A']);
        assert_eq!(sel, 0);
        assert_eq!(r, Some(3));
    }

    #[test]
    fn strip_widths_respect_min_and_fit() {
        let w = compute_strip_widths(&[1.0, 99.0], 1000.0, 70.0, 1.5);
        assert_eq!(w.len(), 2);
        assert!((w[0] - 70.0).abs() < 1e-3);
        assert!((w[0] + w[1] + 1.5 - 1000.0).abs() < 1e-2);

        let many = compute_strip_widths(&[10.0; 20], 800.0, 70.0, 1.5);
        assert!(many.iter().all(|x| (*x - 70.0).abs() < 1e-3));
    }

    #[test]
    fn icon_dimensions_and_border() {
        let icon = make_icon();
        assert_eq!((icon.width, icon.height), (64, 64));
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        assert_eq!(&icon.rgba[0..4], &[INK.r(), INK.g(), INK.b(), 255]);
    }

    fn fake_clip(name: &str, dur: f64, w: u32, h: u32, fps: u32, light: crate::probe::Light) -> Clip {
        use crate::probe::{Audio, Color, Rat};
        let fps = Rat::new(fps, 1);
        Clip {
            path: PathBuf::from(format!("fake_dir/{name}")),
            size: 500_000_000,
            duration: dur,
            start: 0.0,
            video_start: 0.0,
            codec_name: if light == crate::probe::Light::Sdr { "hevc".into() } else { "h264".into() },
            codec: Some(if light == crate::probe::Light::Sdr { Codec::Hevc } else { Codec::H264 }),
            w,
            h,
            rotation: 0,
            sar: 1.0,
            ten_bit: false,
            plain: true,
            interlaced: false,
            fps,
            frames: Some((dur * fps.f()).round() as u64),
            preroll: 0,
            color: Color { light, ..Color::sdr() },
            dolby_vision: false,
            bitrate: 40_000_000,
            extradata: String::new(),
            b_frames: false,
            audio: Some(Audio { codec: "aac".into(), aac_lc: true, rate: 48000, channels: 2 }),
            audio_index: 0,
            created: String::new(),
        }
    }

    struct Harness {
        ctx: egui::Context,
        app: App,
        time: f64,
    }

    impl Harness {
        fn new(lang: Lang) -> Harness {
            use crate::ff::Encoder;
            use crate::probe::Light;
            let ctx = egui::Context::default();
            setup_style(&ctx);
            let (tx, rx) = mpsc::channel();
            let takes = vec![
                Take::new(fake_clip("clip_1.mp4", 30.0, 3840, 2160, 30, Light::Sdr)),
                Take::new(fake_clip("clip_2.mp4", 45.0, 3840, 2160, 30, Light::Sdr)),
                Take::new(fake_clip("clip_3.mp4", 20.0, 1920, 1080, 60, Light::Hlg)),
            ];
            let options = Options::default();
            let p = plan(&takes, &options);
            let app = App {
                lang,
                saved: SavedSettings::default(),
                persist_settings: false,
                tools: Some(Tools {
                    ffmpeg: PathBuf::from("fake_dir/ffmpeg.exe"),
                    ffprobe: PathBuf::from("fake_dir/ffprobe.exe"),
                }),
                tools_locating: false,
                caps: Some(Caps {
                    h264: Encoder::Nvenc,
                    hevc: Encoder::Nvenc,
                    hevc10: Encoder::Nvenc,
                    placebo: true,
                }),
                caps_loading: false,
                frames: None,
                takes,
                options,
                plan: p,
                free_bytes: Some(200_000_000_000),
                free_dir: Some(PathBuf::from("fake_dir")),
                free_loading: false,
                selected: 0,
                playhead: 0.0,
                short_pos: 0.5,
                right_panel: RightPanel::Sheet,
                scrub_drag: ScrubDrag::None,
                dragging_clip: None,
                probing: 0,
                dialog_open: false,
                unreadable: Vec::new(),
                pending_initial: Vec::new(),
                job: None,
                finish: FinishState::None,
                closing_since: None,
                tx,
                rx,
                shot: None,
                initial_view: None,
                initial_cut: None,
                auto_run: None,
                rects: TestRects::default(),
            };
            let mut h = Harness { ctx, app, time: 0.0 };
            h.step(vec![]);
            h.step(vec![]);
            h
        }

        fn step(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1180.0, 760.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            self.ctx.run(input, |ctx| self.app.ui(ctx))
        }

        fn click(&mut self, pos: Pos2) {
            self.step(vec![egui::Event::PointerMoved(pos)]);
            self.step(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.step(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.step(vec![]);
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.step(vec![egui::Event::PointerMoved(from)]);
            self.step(vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            for k in 1..=5 {
                let t = k as f32 / 5.0;
                let p = Pos2::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
                self.step(vec![egui::Event::PointerMoved(p)]);
            }
            self.step(vec![egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.step(vec![]);
        }

        fn press_key(&mut self, key: Key, shift: bool) {
            let modifiers = egui::Modifiers { shift, ..Default::default() };
            self.step(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
            self.step(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            }]);
        }

        fn clip_names(&self) -> Vec<String> {
            self.app.takes.iter().map(|t| t.clip.name()).collect()
        }
    }

    fn collect_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => {
                    for s in v {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for cs in shapes {
            walk(&cs.shape, &mut out);
        }
        out
    }

    #[test]
    fn test_a_click_strip_selects_clip_2() {
        let mut h = Harness::new(Lang::Tr);
        assert_eq!(h.app.selected, 0);
        assert_eq!(h.app.rects.strip_clips.len(), 3);
        let clip2_pos = h.app.rects.strip_clips[1].center();
        h.click(clip2_pos);
        assert_eq!(h.app.selected, 1);
    }

    #[test]
    fn test_b_drag_clip_1_behind_clip_3_reorders_and_tracks_selection_and_ref() {
        let mut h = Harness::new(Lang::Tr);
        // Select clip 1 (index 0) and pin clip 2 (index 1) as reference.
        h.app.selected = 0;
        h.app.options.reference = Some(1);
        h.step(vec![]);
        let from = h.app.rects.strip_clips[0].center();
        let to = Pos2::new(h.app.rects.strip_clips[2].right() - 2.0, h.app.rects.strip_clips[2].center().y);
        h.drag(from, to);

        assert_eq!(h.clip_names(), vec!["clip_2.mp4", "clip_3.mp4", "clip_1.mp4"]);
        // Selection followed moved clip_1 to index 2.
        assert_eq!(h.app.selected, 2);
        assert_eq!(h.app.takes[h.app.selected].clip.name(), "clip_1.mp4");
        // Chosen reference clip_2 still points to clip_2 (now index 0).
        assert_eq!(h.app.options.reference, Some(0));
        assert_eq!(h.app.takes[0].clip.name(), "clip_2.mp4");
    }

    #[test]
    fn test_c_drag_scrub_in_and_out_marks_clamps_to_at_least_two_frames() {
        let mut h = Harness::new(Lang::Tr);
        let track = h.app.rects.scrub_track;
        let y = track.center().y;
        let two_frames = 2.0 * h.app.takes[0].clip.fps.step();

        // Drag in mark to ~25% of track.
        let in_start = Pos2::new(h.app.rects.scrub_in_x, y);
        let in_target = Pos2::new(track.left() + track.width() * 0.25, y);
        h.drag(in_start, in_target);
        assert!(h.app.takes[0].cut_in > 5.0 && h.app.takes[0].cut_in < 10.0);

        // Drag out mark to ~75% of track.
        let out_start = Pos2::new(h.app.rects.scrub_out_x, y);
        let out_target = Pos2::new(track.left() + track.width() * 0.75, y);
        h.drag(out_start, out_target);
        assert!(h.app.takes[0].cut_out > 20.0 && h.app.takes[0].cut_out < 25.0);

        // Try dragging in mark far past out mark: must never pass out, at least 2 frames remain.
        let cur_out = h.app.takes[0].cut_out;
        let in_now = Pos2::new(h.app.rects.scrub_in_x, y);
        h.drag(in_now, Pos2::new(track.right(), y));
        assert!(h.app.takes[0].cut_in < cur_out);
        assert!(h.app.takes[0].cut_out - h.app.takes[0].cut_in >= two_frames - 1e-6);

        // Try dragging out mark far past in mark: must never pass in, at least 2 frames remain.
        let cur_in = h.app.takes[0].cut_in;
        let out_now = Pos2::new(h.app.rects.scrub_out_x, y);
        h.drag(out_now, Pos2::new(track.left(), y));
        assert!(h.app.takes[0].cut_out > cur_in);
        assert!(h.app.takes[0].cut_out - h.app.takes[0].cut_in >= two_frames - 1e-6);
    }

    #[test]
    fn test_d_keys_i_o_arrows_and_delete_including_last_clip() {
        let mut h = Harness::new(Lang::Tr);
        let frame_step = h.app.takes[0].clip.fps.step();

        // Right = +1 frame, Shift+Right = +1 s, Left = -1 frame.
        h.press_key(Key::ArrowRight, false);
        assert!((h.app.playhead - frame_step).abs() < 1e-6);
        h.press_key(Key::ArrowRight, true);
        assert!((h.app.playhead - (1.0 + frame_step)).abs() < 1e-6);
        h.press_key(Key::ArrowLeft, false);
        assert!((h.app.playhead - 1.0).abs() < 1e-6);

        // I sets cut_in at playhead (1.0).
        h.press_key(Key::I, false);
        assert!((h.app.takes[0].cut_in - 1.0).abs() < 1e-6);

        // Move to 5.0 and press O to set cut_out.
        for _ in 0..4 {
            h.press_key(Key::ArrowRight, true);
        }
        h.press_key(Key::O, false);
        assert!((h.app.takes[0].cut_out - 5.0).abs() < 1e-6);

        // Pin clip 3 (index 2) as reference, delete clip 1 (index 0): reference shifts to 1, selection stays 0.
        h.app.options.reference = Some(2);
        h.press_key(Key::Delete, false);
        assert_eq!(h.clip_names(), vec!["clip_2.mp4", "clip_3.mp4"]);
        assert_eq!(h.app.selected, 0);
        assert_eq!(h.app.options.reference, Some(1));

        // Select last clip (index 1, which is the reference) and delete it: reference becomes None, selected clamps to 0.
        h.app.selected = 1;
        h.press_key(Key::Delete, false);
        assert_eq!(h.clip_names(), vec!["clip_2.mp4"]);
        assert_eq!(h.app.selected, 0);
        assert_eq!(h.app.options.reference, None);

        // Delete the final remaining clip: bench becomes empty cleanly without panicking.
        h.press_key(Key::Delete, false);
        assert!(h.app.takes.is_empty());
        assert_eq!(h.app.selected, 0);
        assert_eq!(h.app.options.reference, None);
        assert!(h.app.plan.is_none());
        h.step(vec![]);
    }

    #[test]
    fn test_e_reset_trim_button_resets_cut() {
        let mut h = Harness::new(Lang::Tr);
        h.app.takes[0].cut_in = 4.0;
        h.app.takes[0].cut_out = 20.0;
        h.step(vec![]);
        let btn = h.app.rects.reset_trim_btn.center();
        h.click(btn);
        assert_eq!(h.app.takes[0].cut_in, 0.0);
        assert_eq!(h.app.takes[0].cut_out, h.app.takes[0].clip.duration);
    }

    #[test]
    fn test_f_running_join_locks_all_editing_interactions() {
        let mut h = Harness::new(Lang::Tr);
        h.app.takes[0].cut_in = 3.0;
        h.app.takes[0].cut_out = 22.0;
        h.app.playhead = 10.0;
        h.app.options.reference = Some(1);
        h.app.job = Some(RunningJob {
            is_short: false,
            hevc_note: false,
            stop: Arc::new(AtomicBool::new(false)),
            handle: None,
            done: 0.4,
            at: 12.0,
            left: Some(20.0),
            take: 0,
            checking: None,
        });
        h.step(vec![]);

        // a) Click clip 2 in strip
        let clip2 = h.app.rects.strip_clips[1].center();
        h.click(clip2);
        assert_eq!(h.app.selected, 0);

        // b) Drag clip 1 behind clip 3
        let from = h.app.rects.strip_clips[0].center();
        let to = Pos2::new(h.app.rects.strip_clips[2].right() - 2.0, from.y);
        h.drag(from, to);
        assert_eq!(h.clip_names(), vec!["clip_1.mp4", "clip_2.mp4", "clip_3.mp4"]);

        // c) Drag in and out marks on scrub line
        let track = h.app.rects.scrub_track;
        let y = track.center().y;
        h.drag(Pos2::new(h.app.rects.scrub_in_x, y), Pos2::new(track.center().x, y));
        h.drag(Pos2::new(h.app.rects.scrub_out_x, y), Pos2::new(track.center().x, y));
        assert_eq!(h.app.takes[0].cut_in, 3.0);
        assert_eq!(h.app.takes[0].cut_out, 22.0);
        assert_eq!(h.app.playhead, 10.0);

        // d) Keys I, O, Left, Right, Shift+Right, Delete
        for (k, sh) in [
            (Key::ArrowRight, false),
            (Key::ArrowRight, true),
            (Key::ArrowLeft, false),
            (Key::I, false),
            (Key::O, false),
            (Key::Delete, false),
        ] {
            h.press_key(k, sh);
        }
        assert_eq!(h.app.takes.len(), 3);
        assert_eq!(h.app.playhead, 10.0);
        assert_eq!(h.app.takes[0].cut_in, 3.0);
        assert_eq!(h.app.takes[0].cut_out, 22.0);

        // e) 'Kesimi geri al' button
        let reset_btn = h.app.rects.reset_trim_btn.center();
        h.click(reset_btn);
        assert_eq!(h.app.takes[0].cut_in, 3.0);
        assert_eq!(h.app.takes[0].cut_out, 22.0);
    }

    #[test]
    fn test_g_drag_short_red_frame_moves_and_clamps_0_to_1() {
        let mut h = Harness::new(Lang::Tr);
        let short_btn = h.app.rects.short_btn.center();
        h.click(short_btn);
        assert_eq!(h.app.right_panel, RightPanel::Short);
        assert!((h.app.short_pos - 0.5).abs() < 1e-6);

        // Drag red 9:16 frame rightwards -> short_pos increases.
        let c = h.app.rects.short_crop_rect.center();
        h.drag(c, Pos2::new(c.x + 80.0, c.y));
        assert!(h.app.short_pos > 0.55 && h.app.short_pos < 1.0);

        // Drag far right -> clamps to 1.0.
        let c = h.app.rects.short_crop_rect.center();
        h.drag(c, Pos2::new(h.app.rects.monitor_img_rect.right() + 300.0, c.y));
        assert!((h.app.short_pos - 1.0).abs() < 1e-6);

        // Drag far left -> clamps to 0.0.
        let c = h.app.rects.short_crop_rect.center();
        h.drag(c, Pos2::new(h.app.rects.monitor_img_rect.left() - 300.0, c.y));
        assert!((h.app.short_pos - 0.0).abs() < 1e-6);
    }

    #[test]
    fn test_h_language_button_switches_all_labels_no_turkish_in_english() {
        let mut h = Harness::new(Lang::Tr);
        assert_eq!(h.app.lang, Lang::Tr);
        let out_tr = h.step(vec![]);
        let tr_texts = collect_texts(&out_tr.shapes).join(" | ");
        assert!(tr_texts.contains("Birleştir…"));
        assert!(tr_texts.contains("Dosya ekle"));

        // Click top-bar language button to switch to English.
        let lang_pos = h.app.rects.lang_btn.center();
        h.click(lang_pos);
        assert_eq!(h.app.lang, Lang::En);

        let turkish_only = ['ğ', 'Ğ', 'ş', 'Ş', 'ı', 'İ'];
        let check_no_turkish = |panel_name: &str, out: &egui::FullOutput| {
            for t in collect_texts(&out.shapes) {
                assert!(
                    !t.chars().any(|c| turkish_only.contains(&c)),
                    "Turkish letter found in English {panel_name} text: {t:?}"
                );
            }
        };

        // Check Sheet view (on both a copied clip and a re-encoded clip).
        h.app.selected = 0;
        let out_sheet0 = h.step(vec![]);
        let joined0 = collect_texts(&out_sheet0.shapes).join(" | ");
        assert!(joined0.contains("Join…"));
        assert!(joined0.contains("Add files"));
        check_no_turkish("Sheet (copied)", &out_sheet0);

        h.app.selected = 2;
        let out_sheet2 = h.step(vec![]);
        check_no_turkish("Sheet (re-encoded)", &out_sheet2);

        // Check Settings view.
        h.app.right_panel = RightPanel::Settings;
        let out_settings = h.step(vec![]);
        let settings_text = collect_texts(&out_settings.shapes).join(" | ");
        assert!(settings_text.contains("Keep the quality"));
        assert!(settings_text.contains("Plays everywhere"));
        check_no_turkish("Settings", &out_settings);

        // Check Short view.
        h.app.right_panel = RightPanel::Short;
        let out_short = h.step(vec![]);
        let short_text = collect_texts(&out_short.shapes).join(" | ");
        assert!(short_text.contains("Vertical short"));
        assert!(short_text.contains("50%"));
        check_no_turkish("Short", &out_short);

        // Check Empty state.
        h.app.takes.clear();
        h.app.plan = None;
        h.app.right_panel = RightPanel::Sheet;
        let out_empty = h.step(vec![]);
        check_no_turkish("Empty", &out_empty);

        // Check FFmpeg-missing state.
        h.app.tools = None;
        let out_missing = h.step(vec![]);
        check_no_turkish("FFmpeg missing", &out_missing);
    }

    #[test]
    fn test_i_idle_repaint_delay_is_max() {
        let mut h = Harness::new(Lang::Tr);
        // Advance time past any initial egui layout/animation settling.
        for _ in 0..5 {
            h.time += 1.0;
            h.step(vec![]);
        }
        h.time += 1.0;
        let out = h.step(vec![]);
        let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert_eq!(delay, Duration::MAX, "Expected no scheduled repaint when idle, got {delay:?}");
    }
}
