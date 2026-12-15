//! A vertical 9:16 cut-out of one clip, ready for Shorts, Reels or TikTok.

use crate::engine::{color_args, is_progress, part_path, picture_filter, Event, Report};
use crate::ff::{command, Caps, Codec, Tools};
use crate::plan::{at_most_60, Take, Target};
use crate::probe::{probe, Color};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

pub const W: u32 = 1080;
pub const H: u32 = 1920;

/// The 9:16 window inside a `w`×`h` picture: x, y, width, height. `pos` runs from 0 to 1.
pub fn window(w: u32, h: u32, pos: f64) -> (u32, u32, u32, u32) {
    let even = |x: f64| (x / 2.0).round() as u32 * 2;
    let pos = pos.clamp(0.0, 1.0);
    let cw = even(h as f64 * 9.0 / 16.0);
    if cw <= w {
        (even((w - cw) as f64 * pos).min(w - cw), 0, cw, h & !1)
    } else {
        let ch = even(w as f64 * 16.0 / 9.0).min(h & !1);
        (0, even((h - ch) as f64 * pos).min(h - ch), w & !1, ch)
    }
}

pub fn export(t: &Tools, caps: &Caps, take: &Take, pos: f64, out: &Path, stop: &AtomicBool, send: &dyn Fn(Event)) {
    let part = part_path(out);
    let r = run(t, caps, take, pos, &part, stop, send).and_then(|mut r| {
        std::fs::rename(&part, out).map_err(|e| e.to_string())?;
        r.path = out.to_path_buf();
        Ok(r)
    });
    match r {
        Ok(r) => send(Event::Done(r)),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            send(if stop.load(Relaxed) { Event::Cancelled } else { Event::Failed(e) })
        }
    }
}

fn run(t: &Tools, caps: &Caps, take: &Take, pos: f64, part: &Path, stop: &AtomicBool, send: &dyn Fn(Event)) -> Result<Report, String> {
    let started = Instant::now();
    let c = &take.clip;
    let fps = at_most_60(c.fps);
    let target = Target { codec: Codec::H264, ten_bit: false, w: W, h: H, rotation: 0, fps, color: Color::sdr(), steady: true, audio: Some((48000, 2)) };
    let frames = (take.len() * fps.f()).round().max(1.0) as u64;
    let (dw, dh) = c.display();
    let (x, y, w, h) = window(dw, dh, pos);
    let enc = caps.encoder(Codec::H264, false);
    let square = if (c.sar - 1.0).abs() > 0.001 { format!("scale={dw}:{dh},") } else { String::new() };
    let vf = format!("{}fps={}/{}:start_time=0,{square}crop={w}:{h}:{x}:{y},{},setsar=1,format={}", if c.interlaced { "bwdif," } else { "" },
        fps.num, fps.den, picture_filter(c, &target, W, H, caps.placebo), enc.pix_fmt(false));
    let mut cmd = command(&t.ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-v", "error", "-nostats", "-progress", "pipe:2", "-stats_period", "0.25", "-y"]);
    if caps.placebo && c.color.light != target.color.light { cmd.args(["-init_hw_device", "vulkan"]); }
    cmd.args(["-ss", &format!("{:.6}", take.cut_in), "-i"]).arg(&c.path).args(["-map", "0:v:0"]);
    if c.audio.is_some() { cmd.args(["-map", &format!("0:a:{}", c.audio_index), "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-ac", "2"]); }
    cmd.args(["-t", &format!("{:.6}", frames as f64 * fps.step()), "-vf", &vf]).args(enc.args(Codec::H264, false, fps.f().round() as u32))
        .args(color_args(&target)).args(["-map_metadata", "-1", "-movflags", "+faststart", "-f", "mp4"]).arg(part);
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let mut last = String::new();
    for line in BufReader::new(child.stderr.take().unwrap()).split(b'\n').map_while(Result::ok) {
        if stop.load(Relaxed) { let _ = child.kill(); break }
        let line = String::from_utf8_lossy(&line).trim().to_string();
        if let Some(v) = line.strip_prefix("frame=") {
            let done = (v.trim().parse::<f64>().unwrap_or(0.0) / frames as f64).min(0.995);
            let spent = started.elapsed().as_secs_f64();
            send(Event::Progress { done, at: done * take.len(), left: (done > 0.03).then(|| spent / done - spent), take: 0 });
        } else if !line.is_empty() && !is_progress(&line) {
            last = line;
        }
    }
    let ok = child.wait().map_err(|e| e.to_string())?.success();
    if stop.load(Relaxed) { return Err("stopped".into()) }
    if !ok { return Err(if last.is_empty() { "ffmpeg stopped".into() } else { last }) }
    let r = probe(t, part)?;
    Ok(Report { path: part.to_path_buf(), bytes: r.size, seconds: r.duration, frames: r.frames.unwrap_or(0), expected_frames: frames,
        bad_joins: vec![], joins: 0, took: started.elapsed().as_secs_f64(), copied: 0.0 })
}

#[cfg(test)]
mod tests {
    use super::window;

    #[test]
    fn windows_stay_inside() {
        assert_eq!(window(3840, 2160, 0.5), (1312, 0, 1216, 2160));
        assert_eq!(window(3840, 2160, 1.0), (2624, 0, 1216, 2160));
        assert_eq!(window(1080, 1920, 0.3), (0, 0, 1080, 1920));
        let (x, y, w, h) = window(480, 1000, 1.0);
        assert!(x + w <= 480 && y + h <= 1000);
    }
}
