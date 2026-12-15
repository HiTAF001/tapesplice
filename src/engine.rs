//! Running the plan. Pieces are produced one after another as MPEG-TS and piped into a single
//! muxer, so nothing large is written to disk except the result.

use crate::ff::{command, Caps, Codec, Tools};
use crate::plan::{fitted, Plan, Take, Target};
use crate::probe::{clean_keys, packets, probe, Clip, Light};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub enum Event {
    /// Fraction of the work, position in the joined video (seconds), remaining time when known.
    Progress { done: f64, at: f64, left: Option<f64>, take: usize },
    Checking(f64),
    Done(Report),
    Cancelled,
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub path: PathBuf,
    pub bytes: u64,
    pub seconds: f64,
    pub frames: u64,
    pub expected_frames: u64,
    /// Joins whose surroundings did not decode cleanly, in seconds.
    pub bad_joins: Vec<f64>,
    pub joins: usize,
    pub took: f64,
    /// Seconds of video that were copied untouched.
    pub copied: f64,
}

impl Report {
    pub fn clean(&self) -> bool { self.bad_joins.is_empty() && self.frames == self.expected_frames }
}

#[derive(Clone, Debug)]
pub struct Piece {
    pub take: usize,
    pub copy: bool,
    /// Input seek position.
    pub seek: f64,
    /// Time of the first wanted frame after seeking.
    pub first: f64,
    pub len: f64,
    pub frames: u64,
    /// Decode delay of copied B-frame streams, in seconds.
    pub delay: f64,
    /// Video has to be cut off at `len`.
    pub stop: bool,
}

/// Split trimmed copies: whole groups of pictures are copied, only the odd ends are re-encoded.
pub fn pieces(t: &Tools, takes: &[Take], plan: &Plan) -> Vec<Piece> {
    let fps = plan.target.fps;
    let fd = fps.step();
    let count = |len: f64| (len * fps.f()).round().max(0.0) as u64;
    let mut out = vec![];
    for (i, (take, item)) in takes.iter().zip(&plan.items).enumerate() {
        let c = &take.clip;
        let encode = |from: f64, to: f64| {
            let frames = count(to - from).max(1);
            Piece { take: i, copy: false, seek: from, first: 0.0, len: frames as f64 * fd, frames, delay: 0.0, stop: false }
        };
        let (a, b) = (take.cut_in, take.cut_out);
        if !item.copy { out.push(encode(a, b)); continue }
        let head = packets(t, c, 0.0, 1.0);
        let delay = head.first().map_or(0.0, |p| (p.pts - p.dts).max(0.0));
        let (cut_head, cut_tail) = (take.trimmed_start() || c.preroll > 0, take.trimmed_end() || c.overhang());
        if !cut_head && !cut_tail {
            let frames = c.frames.unwrap_or_else(|| count(c.duration));
            let len = if c.steady() { frames as f64 * fd } else { c.duration };
            out.push(Piece { take: i, copy: true, seek: 0.0, first: c.video_start, len, frames, delay, stop: false });
            continue;
        }
        let reorders = c.b_frames || delay > 0.25 * fd || head.windows(2).any(|w| w[1].pts < w[0].pts);
        let from = if cut_head {
            clean_keys(&packets(t, c, (a - 5.0).max(0.0), 35.0)).into_iter().find(|k| *k >= a - 0.5 * fd)
        } else {
            Some(c.video_start)
        };
        let to = match from {
            Some(_) if !cut_tail => Some(c.video_start + c.frames.filter(|_| c.steady()).map_or(c.duration, |n| n as f64 * fd)),
            Some(k) if !reorders => Some(k + count(b - k) as f64 * fd),
            Some(_) => clean_keys(&packets(t, c, (b - 20.0).max(0.0), b.min(20.0) + 2.0)).into_iter().filter(|k| *k <= b + 0.5 * fd).next_back(),
            None => None,
        };
        match (from, to) {
            (Some(k1), Some(k2)) if k2 - k1 >= 1.0 => {
                if cut_head && count(k1 - a) > 0 { out.push(encode(a, k1)) }
                // seek half a frame late so rounding can never land on the keyframe before
                let (seek, first) = if cut_head { (k1 + 0.5 * fd, -0.5 * fd) } else { (0.0, c.video_start) };
                out.push(Piece { take: i, copy: true, seek, first, len: k2 - k1, frames: count(k2 - k1), delay, stop: cut_tail });
                if cut_tail && count(b - k2) > 0 { out.push(encode(k2, b)) }
            }
            _ => out.push(encode(a, b)),
        }
    }
    out
}

fn f6(x: f64) -> String { format!("{x:.6}") }

/// Tone and colour conversion plus scaling to `w`×`h`.
pub fn picture_filter(c: &Clip, t: &Target, w: u32, h: u32, placebo: bool) -> String {
    let pix = if t.ten_bit { "yuv420p10le" } else { "yuv420p" };
    let (from, to) = (&c.color, &t.color);
    if from.light != to.light {
        if placebo {
            return format!("libplacebo=w={w}:h={h}:colorspace={}:color_primaries={}:color_trc={}:range={}:format={pix}:\
                tonemapping=bt.2446a:gamut_mode=perceptual:peak_detect=false:apply_dolbyvision=false",
                to.matrix, to.primaries, to.transfer(), to.range());
        }
        let r = if to.full_range { "full" } else { "limited" };
        if to.light == Light::Sdr {
            return format!("zscale=w={w}:h={h}:f=lanczos:t=linear:npl=250,format=gbrpf32le,zscale=p=bt709,tonemap=mobius:desat=0:peak=4,\
                zscale=t=bt709:m=bt709:r={r},format={pix}");
        }
        return format!("zscale=w={w}:h={h}:f=lanczos:t=linear:npl=203,format=gbrpf32le,zscale=p=bt2020:t={}:m=bt2020nc:r={r}:npl=203,format={pix}",
            to.transfer());
    }
    let m = |x: &str| if x.starts_with("bt2020") { "bt2020" } else if x == "smpte170m" || x == "bt470bg" { "bt601" } else { "bt709" };
    format!("scale={w}:{h}:flags=lanczos+accurate_rnd+full_chroma_int:in_range={}:out_range={}:in_color_matrix={}:out_color_matrix={},format={pix}",
        from.range(), to.range(), m(&from.matrix), m(&to.matrix))
}

fn video_filter(c: &Clip, t: &Target, placebo: bool, pix: &str) -> String {
    let (w, h) = fitted(c, t);
    let (tw, th) = t.display();
    let mut f = vec![];
    if c.interlaced { f.push("bwdif".into()) }
    f.push(format!("fps={}/{}:start_time=0", t.fps.num, t.fps.den));
    f.push(picture_filter(c, t, w, h, placebo));
    f.push("setsar=1".into());
    if (w, h) != (tw, th) { f.push(format!("pad={tw}:{th}:(ow-iw)/2:(oh-ih)/2:black")) }
    // the player will turn the picture, so store it turned the other way
    match t.rotation {
        90 => f.push("transpose=clock".into()),
        180 => f.push("hflip,vflip".into()),
        270 => f.push("transpose=cclock".into()),
        _ => {}
    }
    f.push("tpad=stop_mode=clone:stop=-1".into());
    f.push(format!("format={pix}"));
    f.join(",")
}

pub fn color_args(t: &Target) -> Vec<String> {
    ["-color_primaries", &t.color.primaries, "-color_trc", t.color.transfer(), "-colorspace", &t.color.matrix, "-color_range", t.color.range()]
        .map(String::from).to_vec()
}

fn producer_args(take: &Take, p: &Piece, copy_audio: bool, t: &Target, caps: &Caps, offset: f64, max_delay: f64) -> Vec<String> {
    let c = &take.clip;
    let fd = t.fps.step();
    let mut a: Vec<String> = vec![];
    macro_rules! add { ($($x:expr),+) => { $( a.push($x.to_string()); )+ } }
    add!("-nostdin", "-hide_banner", "-v", "error", "-nostats", "-progress", "pipe:2", "-stats_period", "0.25");
    if !p.copy && caps.placebo && c.color.light != t.color.light { add!("-init_hw_device", "vulkan"); }
    if p.seek > 0.0 { add!("-ss", f6(p.seek)); }
    if p.stop || !p.copy { add!("-t", f6(p.len + 1.0)); }
    add!("-i", c.path.display());
    let silent = t.audio.is_some() && c.audio.is_none();
    if let (true, Some((rate, ch))) = (silent, t.audio) {
        add!("-f", "lavfi", "-t", f6(p.len + 0.1), "-i", format!("anullsrc=r={rate}:cl={}", if ch == 1 { "mono" } else { "stereo" }));
    }
    add!("-map", "0:v:0");
    if t.audio.is_some() { add!("-map", if silent { "1:a:0".into() } else { format!("0:a:{}", c.audio_index) }); }
    add!("-map_metadata", "-1", "-map_chapters", "-1");

    let mut bsf = vec![];
    if p.copy {
        add!("-c:v", "copy");
        if p.stop { bsf.push(format!("noise=drop='gte(pts*tb,{})'", f6(p.first + p.len - 0.5 * fd))) }
    } else {
        let e = caps.encoder(t.codec, t.ten_bit);
        add!("-vf", video_filter(c, t, caps.placebo, e.pix_fmt(t.ten_bit)), "-frames:v", p.frames);
        a.extend(e.args(t.codec, t.ten_bit, t.fps.f().round() as u32));
        a.extend(color_args(t));
    }
    // all pieces share the longest decode delay, otherwise decode times would overlap at a join
    let shift = max_delay - p.delay;
    if shift > 1e-6 { bsf.push(format!("setts=dts=DTS-round({}/TB)", f6(shift))) }
    if !bsf.is_empty() { a.extend(["-bsf:v".into(), bsf.join(",")]) }

    if let Some((rate, ch)) = t.audio {
        if copy_audio {
            a.extend(["-c:a".into(), "copy".into()]);
        } else {
            if !silent { a.extend(["-af".into(), format!("aresample={rate}:async=1:first_pts=0,apad,atrim=duration={}", f6(p.len + 0.1))]) }
            a.extend(["-c:a", "aac", "-b:a", if ch == 1 { "128k" } else { "256k" }].map(String::from));
            a.extend(["-ar".into(), rate.to_string(), "-ac".into(), ch.to_string()]);
        }
        // a sound packet belongs to the piece that holds its middle
        let mid = format!("(pts+duration/2)*tb-({})", f6(p.first));
        a.extend(["-bsf:a".into(), format!("noise=drop='lt({mid},0)+gte({mid},{})'", f6(p.len))]);
    }
    a.extend(["-muxdelay", "0", "-muxpreload", "0", "-output_ts_offset"].map(String::from));
    a.push(f6(offset - p.first));
    a.extend(["-mpegts_flags", "+initial_discontinuity", "-f", "mpegts", "pipe:1"].map(String::from));
    a
}

fn muxer_args(takes: &[Take], plan: &Plan, ps: &[Piece], out: &Path) -> Vec<String> {
    let t = &plan.target;
    let mut a: Vec<String> = vec![];
    macro_rules! add { ($($x:expr),+) => { $( a.push($x.to_string()); )+ } }
    add!("-hide_banner", "-v", "error", "-nostats", "-y", "-probesize", "100M", "-analyzeduration", "10M");
    if t.rotation != 0 { add!("-display_rotation:v:0", if t.rotation == 270 { -90 } else { t.rotation as i32 }); }
    add!("-f", "mpegts", "-i", "pipe:0", "-map", "0:v:0");
    if t.audio.is_some() { add!("-map", "0:a:0"); }
    add!("-c", "copy");
    if t.steady {
        let d = 90000.0 * t.fps.step();
        let grid = |v: &str| format!("STARTPTS+round(({v}-STARTPTS)/{d})*{d}");
        add!("-bsf:v", format!("setts=pts={}:dts={}:duration={d}", grid("PTS"), grid("DTS")), "-video_track_timescale", t.fps.num);
    }
    // hvc1 promises one set of headers for the whole track; mixed pieces carry their own
    let same = ps.iter().all(|p| p.copy) && takes.windows(2).all(|w| w[0].clip.extradata == w[1].clip.extradata);
    add!("-tag:v", match t.codec { Codec::H264 => "avc1", Codec::Hevc if same => "hvc1", Codec::Hevc => "hev1" });
    if let Some(c) = takes.iter().map(|t| t.clip.created.as_str()).filter(|c| !c.is_empty()).min() { add!("-metadata", format!("creation_time={c}")); }
    add!("-f", "mp4", out.display());
    a
}

/// ffmpeg's `-progress` lines look like `key=value`; everything else is a message.
pub fn is_progress(line: &str) -> bool {
    line.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
}

fn watch(child: &mut Child, frame: Arc<AtomicU64>, errors: Arc<Mutex<Vec<String>>>) -> std::thread::JoinHandle<()> {
    let err = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(err).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line).trim().to_string();
            if let Some(v) = line.strip_prefix("frame=") {
                if let Ok(n) = v.trim().parse() { frame.store(n, Relaxed) }
            } else if !line.is_empty() && !is_progress(&line) {
                let mut e = errors.lock().unwrap();
                if e.len() < 200 { e.push(line) }
            }
        }
    })
}

/// Remaining time from measured speeds, with rough guesses until something has been measured.
struct Clock { copy: f64, encode: f64, started: Instant, best: f64 }

impl Clock {
    fn new(t: &Target) -> Clock {
        Clock { copy: 3000.0, encode: 50.0 * 8.3e6 / (t.w as f64 * t.h as f64), started: Instant::now(), best: 0.0 }
    }
    fn learn(&mut self, copy: bool, frames: u64, secs: f64) {
        if frames < 30 || secs < 1.5 { return }
        let v = frames as f64 / secs;
        if copy { self.copy = v } else { self.encode = v }
    }
    fn read(&mut self, copy_left: f64, encode_left: f64) -> (f64, f64) {
        let left = copy_left / self.copy + encode_left / self.encode;
        let spent = self.started.elapsed().as_secs_f64();
        self.best = self.best.max(spent / (spent + left).max(0.001));
        (self.best, left)
    }
}

pub fn part_path(out: &Path) -> PathBuf {
    let mut n = out.file_name().unwrap_or_default().to_os_string();
    n.push(".part");
    out.with_file_name(n)
}

#[allow(clippy::too_many_arguments)]
pub fn join(t: &Tools, caps: &Caps, takes: &[Take], plan: &Plan, out: &Path, stop: &AtomicBool, send: &dyn Fn(Event)) {
    if takes.iter().any(|k| same_file(&k.clip.path, out)) { return send(Event::Failed("the output would replace one of the clips".into())) }
    let part = part_path(out);
    match run(t, caps, takes, plan, &part, stop, send) {
        Ok(mut r) => match std::fs::rename(&part, out) {
            Ok(()) => { r.path = out.to_path_buf(); send(Event::Done(r)) }
            Err(e) => send(Event::Failed(e.to_string())),
        },
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            send(if stop.load(Relaxed) { Event::Cancelled } else { Event::Failed(e) });
        }
    }
}

fn run(t: &Tools, caps: &Caps, takes: &[Take], plan: &Plan, part: &Path, stop: &AtomicBool, send: &dyn Fn(Event)) -> Result<Report, String> {
    let started = Instant::now();
    let target = &plan.target;
    send(Event::Progress { done: 0.0, at: 0.0, left: None, take: 0 });
    let ps = pieces(t, takes, plan);
    let max_delay = ps.iter().map(|p| p.delay).fold(0.0, f64::max);

    let mut mux = command(&t.ffmpeg).args(muxer_args(takes, plan, &ps, part))
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let mux_errors = Arc::new(Mutex::new(vec![]));
    let mux_watch = watch(&mut mux, Arc::new(AtomicU64::new(0)), mux_errors.clone());
    let mut sink = mux.stdin.take().unwrap();

    let total = |copy: bool| ps.iter().filter(|p| p.copy == copy).map(|p| p.frames as f64).sum::<f64>();
    let (mut copy_left, mut encode_left) = (total(true), total(false));
    let mut clock = Clock::new(target);
    let mut at = 0.0;
    let mut joins = vec![];
    let mut failure: Option<String> = None;
    let mut buf = vec![0u8; 1 << 20];

    for p in &ps {
        if at > 0.0 { joins.push(at) }
        let args = producer_args(&takes[p.take], p, plan.items[p.take].copy_audio, target, caps, 10.0 + at, max_delay);
        let mut child = match command(&t.ffmpeg).args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
            Ok(c) => c,
            Err(e) => { failure = Some(e.to_string()); break }
        };
        let frame = Arc::new(AtomicU64::new(0));
        let errors = Arc::new(Mutex::new(vec![]));
        let watcher = watch(&mut child, frame.clone(), errors.clone());
        let mut src = child.stdout.take().unwrap();
        let begun = Instant::now();
        let mut shown: Option<Instant> = None;
        loop {
            if stop.load(Relaxed) { failure = Some("stopped".into()); break }
            let n = match src.read(&mut buf) { Ok(0) => break, Ok(n) => n, Err(e) => { failure = Some(e.to_string()); break } };
            if sink.write_all(&buf[..n]).is_err() { failure = Some("writing the output failed".into()); break }
            if shown.is_none_or(|s| s.elapsed() > Duration::from_millis(150)) {
                shown = Some(Instant::now());
                let f = frame.load(Relaxed).min(p.frames);
                clock.learn(p.copy, f, begun.elapsed().as_secs_f64());
                let (c, e) = if p.copy { (copy_left - f as f64, encode_left) } else { (copy_left, encode_left - f as f64) };
                let (done, left) = clock.read(c, e);
                send(Event::Progress { done: done.min(0.995), at: at + f as f64 * target.fps.step(), left: Some(left), take: p.take });
            }
        }
        if failure.is_some() { let _ = child.kill(); }
        drop(src);
        let status = child.wait();
        let _ = watcher.join();
        if failure.is_some() { break }
        if !status.is_ok_and(|s| s.success()) {
            let e = errors.lock().unwrap();
            failure = Some(format!("{}: {}", takes[p.take].clip.name(), e.last().cloned().unwrap_or_else(|| "ffmpeg stopped".into())));
            break;
        }
        if p.copy { copy_left -= p.frames as f64 } else { encode_left -= p.frames as f64 }
        at += p.len;
    }
    drop(sink);
    if failure.is_some() { let _ = mux.kill(); }
    let status = mux.wait().map_err(|e| e.to_string())?;
    let _ = mux_watch.join();
    let mux_error = mux_errors.lock().unwrap().last().cloned();
    if let Some(e) = failure { return Err(mux_error.filter(|_| e.starts_with("writing")).unwrap_or(e)) }
    if !status.success() { return Err(mux_error.unwrap_or_else(|| "muxing failed".into())) }

    // look at the result before calling it finished
    let c = probe(t, part)?;
    let mut bad = vec![];
    for (i, j) in joins.iter().enumerate() {
        if stop.load(Relaxed) { return Err("stopped".into()) }
        send(Event::Checking(i as f64 / joins.len() as f64));
        let mut found = complaints(t, part, j - 1.0, 2.0);
        // some cameras' files already complain when a player jumps into them; that is not our doing
        if !found.is_empty() && ps[i].copy {
            let p = &ps[i];
            let known = complaints(t, &takes[p.take].clip.path, p.seek + p.first + p.len - 1.0, 1.0);
            found.retain(|m| !known.contains(m));
        }
        if !found.is_empty() { bad.push(*j) }
    }
    Ok(Report {
        path: part.to_path_buf(), bytes: c.size, seconds: c.duration, frames: c.frames.unwrap_or(0),
        expected_frames: ps.iter().map(|p| p.frames).sum(), bad_joins: bad, joins: joins.len(), took: started.elapsed().as_secs_f64(),
        copied: ps.iter().filter(|p| p.copy).map(|p| p.len).fold(0.0, |a, b| a + b),
    })
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Everything the decoder complains about in this stretch, without addresses. Empty = clean.
pub fn complaints(t: &Tools, f: &Path, from: f64, len: f64) -> Vec<String> {
    let Ok(o) = command(&t.ffmpeg).args(["-nostdin", "-hide_banner", "-v", "error", "-ss", &f6(from.max(0.0)), "-i"]).arg(f)
        .args(["-t", &f6(len), "-f", "null", "-"]).output() else { return vec!["ffmpeg did not start".into()] };
    let mut v: Vec<String> = String::from_utf8_lossy(&o.stderr).lines().map(|l| l.rsplit("] ").next().unwrap_or(l).trim().to_string()).filter(|l| !l.is_empty()).collect();
    if !o.status.success() && v.is_empty() { v.push("decoding failed".into()) }
    v.sort();
    v.dedup();
    v
}

/// Free bytes on the drive that holds the folder `p`.
pub fn free_space(p: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" { fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32; }
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        let mut avail = 0u64;
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(avail)
    }
    #[cfg(not(windows))]
    {
        let out = std::process::Command::new("df").arg("-Pk").arg(p).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok().map(|k| k * 1024)
    }
}
