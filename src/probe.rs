//! Reading what ffprobe knows about a clip.

use crate::ff::{command, Codec, Tools};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rat { pub num: u32, pub den: u32 }

impl Rat {
    pub const fn new(num: u32, den: u32) -> Rat { Rat { num, den } }
    pub fn f(self) -> f64 { self.num as f64 / self.den as f64 }
    /// Duration of one frame in seconds.
    pub fn step(self) -> f64 { self.den as f64 / self.num as f64 }
}

const STANDARD: [Rat; 15] = [
    Rat::new(15, 1), Rat::new(24000, 1001), Rat::new(24, 1), Rat::new(25, 1), Rat::new(30000, 1001), Rat::new(30, 1), Rat::new(48, 1),
    Rat::new(50, 1), Rat::new(60000, 1001), Rat::new(60, 1), Rat::new(100, 1), Rat::new(120000, 1001), Rat::new(120, 1),
    Rat::new(240000, 1001), Rat::new(240, 1),
];

/// The rate the camera meant. Phones report averages like 59.97 for "60".
pub fn nominal_rate(r: f64, avg: f64) -> Rat {
    let close = |v: f64, tol: f64| STANDARD.iter().copied().filter(|s| (s.f() - v).abs() / s.f() < tol)
        .min_by(|a, b| (a.f() - v).abs().total_cmp(&(b.f() - v).abs()));
    let avg = if avg > 0.0 { avg } else { r };
    if let Some(s) = close(r, 0.0005) {
        if (s.f() - avg).abs() / s.f() < 0.05 { return s }
    }
    close(avg, 0.05).unwrap_or_else(|| STANDARD.iter().copied().find(|s| s.den == 1 && s.f() >= avg).unwrap_or(Rat::new(60, 1)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Light { Sdr, Hlg, Pq }

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Color { pub light: Light, pub full_range: bool, pub primaries: String, pub matrix: String }

impl Color {
    pub fn sdr() -> Color { Color { light: Light::Sdr, full_range: false, primaries: "bt709".into(), matrix: "bt709".into() } }
    pub fn transfer(&self) -> &'static str {
        match self.light { Light::Sdr => "bt709", Light::Hlg => "arib-std-b67", Light::Pq => "smpte2084" }
    }
    pub fn range(&self) -> &'static str { if self.full_range { "pc" } else { "tv" } }
}

#[derive(Clone, Debug)]
pub struct Audio { pub codec: String, pub aac_lc: bool, pub rate: u32, pub channels: u32 }

#[derive(Clone, Debug)]
pub struct Clip {
    pub path: PathBuf,
    pub size: u64,
    /// Video duration in seconds.
    pub duration: f64,
    /// Container start time; seeking is relative to it.
    pub start: f64,
    /// First video frame, relative to `start`.
    pub video_start: f64,
    pub codec_name: String,
    pub codec: Option<Codec>,
    /// Coded size, before rotation.
    pub w: u32,
    pub h: u32,
    /// Counter-clockwise rotation players apply: 0, 90, 180 or 270.
    pub rotation: u32,
    pub sar: f64,
    pub ten_bit: bool,
    /// 4:2:0, progressive: something the joiner can copy.
    pub plain: bool,
    pub interlaced: bool,
    pub fps: Rat,
    /// Frames that are shown; hidden ones in front are already taken off.
    pub frames: Option<u64>,
    /// Phones and lossless cutters keep hidden frames before the first visible one.
    pub preroll: u64,
    pub color: Color,
    pub dolby_vision: bool,
    pub bitrate: u64,
    pub extradata: String,
    pub b_frames: bool,
    pub audio: Option<Audio>,
    pub audio_index: usize,
    pub created: String,
}

impl Clip {
    pub fn name(&self) -> String { self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }
    /// Size as seen on screen, square pixels.
    pub fn display(&self) -> (u32, u32) {
        let w = (self.w as f64 * self.sar).round() as u32;
        if self.rotation % 180 == 90 { (self.h, w) } else { (w, self.h) }
    }
    /// True when frames really are evenly spaced (to within a frame over the whole clip).
    pub fn steady(&self) -> bool {
        self.frames.is_some_and(|n| (n as f64 - self.duration * self.fps.f()).abs() <= 1.5)
    }
    /// Hidden frames after the last visible one.
    pub fn overhang(&self) -> bool { self.frames.is_some_and(|n| n as f64 > self.duration * self.fps.f() + 1.5) }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn num(v: &Value, k: &str) -> Option<f64> { v[k].as_f64().or_else(|| v[k].as_str()?.parse().ok()) }
fn ratio(t: &str) -> f64 {
    let (a, b) = t.split_once(['/', ':']).unwrap_or((t, "1"));
    match (a.parse::<f64>(), b.parse::<f64>()) { (Ok(a), Ok(b)) if b > 0.0 => a / b, _ => 0.0 }
}

pub fn probe(t: &Tools, path: &Path) -> Result<Clip, String> {
    let out = command(&t.ffprobe).args(["-v", "error", "-of", "json", "-show_format", "-show_streams", "-show_data"]).arg(path)
        .output().map_err(|e| e.to_string())?;
    let j: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut c = parse(&j, path, size).ok_or_else(|| {
        let e = String::from_utf8_lossy(&out.stderr);
        e.lines().last().unwrap_or("no video stream").to_string()
    })?;
    if c.codec.is_some() {
        let hidden = -0.5 * c.fps.step();
        let mut head = packets(t, &c, 0.0, 2.0);
        if head.last().is_some_and(|p| p.pts < 1.0) { head = packets(t, &c, 0.0, 20.0) }
        c.preroll = head.iter().filter(|p| p.pts < hidden).count() as u64;
        c.frames = c.frames.map(|n| n.saturating_sub(c.preroll));
    }
    Ok(c)
}

pub fn parse(j: &Value, path: &Path, size: u64) -> Option<Clip> {
    let streams = j["streams"].as_array()?;
    let v = streams.iter().find(|x| s(x, "codec_type") == "video" && x["disposition"]["attached_pic"].as_i64() != Some(1))?;
    let f = &j["format"];
    let (w, h) = (v["width"].as_u64()? as u32, v["height"].as_u64()? as u32);
    if w == 0 || h == 0 { return None }
    let duration = num(v, "duration").or_else(|| num(f, "duration")).filter(|d| *d > 0.0)?;
    let start = num(f, "start_time").unwrap_or(0.0);
    let side = v["side_data_list"].as_array().cloned().unwrap_or_default();
    let rot = side.iter().find_map(|d| num(d, "rotation")).unwrap_or(0.0);
    let rotation = (((rot / 90.0).round() as i64 * 90).rem_euclid(360)) as u32;
    let pix = s(v, "pix_fmt");
    let ten_bit = pix.contains("10") || pix.contains("12");
    let field = s(v, "field_order");
    let interlaced = !matches!(field, "" | "progressive" | "unknown");
    let sar = match ratio(s(v, "sample_aspect_ratio")) { x if x > 0.0 => x, _ => 1.0 };
    let codec_name = s(v, "codec_name").to_string();
    let codec = match codec_name.as_str() { "h264" => Some(Codec::H264), "hevc" => Some(Codec::Hevc), _ => None };
    let light = match s(v, "color_transfer") { "arib-std-b67" => Light::Hlg, "smpte2084" => Light::Pq, _ => Light::Sdr };
    let small = w.min(h) < 720;
    let known = |x: &str, hd: &str, sd: &str| match x { "" | "unknown" | "reserved" => if small { sd } else { hd }.to_string(), o => o.to_string() };
    let color = Color {
        light,
        full_range: s(v, "color_range") == "pc" || pix.starts_with("yuvj"),
        primaries: known(s(v, "color_primaries"), "bt709", "smpte170m"),
        matrix: known(s(v, "color_space"), "bt709", "smpte170m"),
    };
    let plain = matches!(pix, "yuv420p" | "yuvj420p" | "yuv420p10le") && !interlaced && (sar - 1.0).abs() < 0.001
        && w % 2 == 0 && h % 2 == 0 && !(codec == Some(Codec::H264) && ten_bit);
    let extradata: String = s(v, "extradata").lines().filter_map(|l| l.split_once(": ")).map(|(_, r)| r.split("  ").next().unwrap_or("").replace(' ', "")).collect();
    let audio_streams: Vec<&Value> = streams.iter().filter(|x| s(x, "codec_type") == "audio").collect();
    // iPhones add a spatial track ffmpeg may not decode; take the first usable one
    let audio_index = audio_streams.iter().position(|a| !matches!(s(a, "codec_name"), "" | "unknown" | "apple_apac")
        && a["channels"].as_u64().unwrap_or(0) > 0);
    let audio = audio_index.map(|i| {
        let a = audio_streams[i];
        // AudioSpecificConfig: the first five bits are the object type, 2 = LC
        let first = s(a, "extradata").split_once(": ").and_then(|(_, r)| u8::from_str_radix(r.get(0..2)?, 16).ok());
        let aac = s(a, "codec_name") == "aac";
        Audio {
            codec: s(a, "codec_name").into(),
            aac_lc: aac && first.map_or(s(a, "profile") == "LC", |b| b >> 3 == 2),
            rate: num(a, "sample_rate").unwrap_or(48000.0) as u32,
            channels: a["channels"].as_u64().unwrap_or(2) as u32,
        }
    });
    let frames = num(v, "nb_frames").map(|n| n as u64).filter(|n| *n > 0);
    Some(Clip {
        path: path.to_path_buf(), size, duration, start,
        video_start: (num(v, "start_time").unwrap_or(start) - start).max(0.0),
        codec_name, codec, w, h, rotation, sar, ten_bit, plain, interlaced,
        fps: nominal_rate(ratio(s(v, "r_frame_rate")), ratio(s(v, "avg_frame_rate"))),
        frames, preroll: 0, color,
        dolby_vision: side.iter().any(|d| s(d, "side_data_type").contains("DOVI")),
        bitrate: num(v, "bit_rate").or_else(|| num(f, "bit_rate")).unwrap_or(0.0) as u64,
        extradata, b_frames: v["has_b_frames"].as_i64().unwrap_or(0) > 0,
        audio, audio_index: audio_index.unwrap_or(0),
        created: s(&f["tags"], "creation_time").to_string(),
    })
}

/// One video packet in decode order. Times are relative to the container start.
#[derive(Clone, Copy, Debug)]
pub struct Packet { pub pts: f64, pub dts: f64, pub key: bool }

/// Packets of `len` seconds starting near `from`; from 0 it includes hidden ones in front.
pub fn packets(t: &Tools, clip: &Clip, from: f64, len: f64) -> Vec<Packet> {
    let interval = if from <= 0.0 { format!("%+{len:.6}") } else { format!("{:.6}%+{len:.6}", from + clip.start) };
    let Ok(out) = command(&t.ffprobe).args(["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time,dts_time,flags",
        "-of", "csv=p=0", "-read_intervals", &interval]).arg(&clip.path).output() else { return vec![] };
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| {
        let mut p = l.trim().split(',');
        let pts: f64 = p.next()?.parse().ok()?;
        let dts = p.next()?.parse().unwrap_or(pts);
        Some(Packet { pts: pts - clip.start, dts: dts - clip.start, key: p.next()?.contains('K') })
    }).collect()
}

/// Keyframes a copy can start or stop at: nothing decoded later is shown before them.
pub fn clean_keys(p: &[Packet]) -> Vec<f64> {
    let eps = 1e-4;
    p.iter().enumerate().filter(|(i, k)| k.key && p[i + 1..].iter().take(64).all(|x| x.pts > k.pts - eps)
        && p[..*i].iter().rev().take(64).all(|x| x.pts < k.pts + eps)).map(|(_, k)| k.pts).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(nominal_rate(60000.0 / 1001.0, 60000.0 / 1001.0), Rat::new(60000, 1001));
        assert_eq!(nominal_rate(60.0, 59.97), Rat::new(60, 1));
        assert_eq!(nominal_rate(120.0, 119.95), Rat::new(120, 1));
        // WhatsApp style: meaningless base rate, uneven average
        assert_eq!(nominal_rate(90000.0, 27.3), Rat::new(30, 1));
    }

    #[test]
    fn open_gop_keys_are_not_clean() {
        let pk = |pts: f64, key| Packet { pts, dts: pts, key };
        let open = [pk(0.0, true), pk(2.0, false), pk(1.0, false), pk(5.0, true), pk(3.0, false), pk(4.0, false), pk(6.0, false)];
        assert_eq!(clean_keys(&open), vec![0.0]);
        let closed = [pk(0.0, true), pk(2.0, false), pk(1.0, false), pk(3.0, true), pk(5.0, false), pk(4.0, false)];
        assert_eq!(clean_keys(&closed), vec![0.0, 3.0]);
    }
}
