//! Deciding what the joined file looks like and which clips can be copied as they are.

use crate::ff::Codec;
use crate::probe::{Clip, Color, Light, Rat};

/// A clip on the bench with its trim points, in seconds.
#[derive(Clone, Debug)]
pub struct Take { pub clip: Clip, pub cut_in: f64, pub cut_out: f64 }

impl Take {
    pub fn new(clip: Clip) -> Take { let d = clip.duration; Take { clip, cut_in: 0.0, cut_out: d } }
    pub fn len(&self) -> f64 { (self.cut_out - self.cut_in).max(0.0) }
    pub fn trimmed_start(&self) -> bool { self.cut_in > 0.5 * self.clip.fps.step() }
    pub fn trimmed_end(&self) -> bool { self.cut_out < self.clip.duration - 0.5 * self.clip.fps.step() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Copy everything that fits, re-encode the rest.
    Keep,
    /// Re-encode everything to H.264 SDR so that any device plays it.
    Everywhere,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub mode: Mode,
    /// Re-encode clips whose own frame spacing is uneven.
    pub force_steady: bool,
    /// Index of the take all others have to match; chosen automatically when None.
    pub reference: Option<usize>,
}

impl Default for Options {
    fn default() -> Self { Options { mode: Mode::Keep, force_steady: false, reference: None } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub codec: Codec,
    pub ten_bit: bool,
    /// Coded size; the player rotates it by `rotation` counter-clockwise.
    pub w: u32,
    pub h: u32,
    pub rotation: u32,
    pub fps: Rat,
    pub color: Color,
    /// Put every frame on an exact grid.
    pub steady: bool,
    /// Sample rate and channels; None when no clip has sound.
    pub audio: Option<(u32, u32)>,
}

impl Target {
    pub fn display(&self) -> (u32, u32) { if self.rotation % 180 == 90 { (self.h, self.w) } else { (self.w, self.h) } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why { Codec, Size, Rotation, Rate, HdrToSdr, SdrToHdr, Color, Uneven, Everywhere }

#[derive(Clone, Debug)]
pub struct Item { pub copy: bool, pub copy_audio: bool, pub why: Vec<Why> }

#[derive(Clone, Debug)]
pub struct Plan { pub target: Target, pub items: Vec<Item>, pub reference: usize, pub seconds: f64, pub bytes: u64 }

#[derive(PartialEq)]
struct Key<'a>(Option<Codec>, u32, u32, u32, bool, Rat, &'a Color);
fn key(c: &Clip) -> Key<'_> { Key(c.codec, c.w, c.h, c.rotation, c.ten_bit, c.fps, &c.color) }

fn copyable(c: &Clip, o: &Options) -> bool { c.codec.is_some() && c.plain && !(o.force_steady && !c.steady()) }

pub fn plan(takes: &[Take], o: &Options) -> Option<Plan> {
    if takes.is_empty() { return None }
    let reference = o.reference.filter(|r| *r < takes.len()).unwrap_or_else(|| pick_reference(takes, o));
    let r = &takes[reference].clip;
    let mut target = if o.mode == Mode::Keep && copyable(r, o) {
        Target { codec: r.codec.unwrap(), ten_bit: r.ten_bit, w: r.w, h: r.h, rotation: r.rotation, fps: r.fps, color: r.color.clone(), steady: true, audio: None }
    } else {
        normalised(r, o)
    };
    target.audio = pick_audio(takes);
    let items: Vec<Item> = takes.iter().map(|t| {
        let why = reasons(&t.clip, &target, o);
        let copy_audio = match (&t.clip.audio, target.audio) {
            (Some(a), Some((rate, ch))) => a.aac_lc && a.rate == rate && a.channels == ch,
            _ => false,
        };
        Item { copy: why.is_empty(), copy_audio, why }
    }).collect();
    target.steady = takes.iter().zip(&items).all(|(t, i)| !i.copy || t.clip.steady());
    let seconds = takes.iter().map(Take::len).sum();
    let bytes = takes.iter().zip(&items).map(|(t, i)| estimate(t, i, &target)).sum();
    Some(Plan { target, items, reference, seconds, bytes })
}

/// The format that covers the most footage wins, so the least is re-encoded.
fn pick_reference(takes: &[Take], o: &Options) -> usize {
    let ok = |t: &Take| copyable(&t.clip, o);
    let any = takes.iter().any(ok);
    let weight = |i: usize| -> f64 {
        if any {
            if !ok(&takes[i]) { return 0.0 }
            takes.iter().filter(|t| ok(t) && key(&t.clip) == key(&takes[i].clip)).map(Take::len).sum()
        } else {
            takes.iter().filter(|t| t.clip.display() == takes[i].clip.display()).map(Take::len).sum()
        }
    };
    let mut best = 0;
    for i in 1..takes.len() { if weight(i) > weight(best) + 1e-9 { best = i } }
    best
}

/// Phones and action cameras shoot up to 240 fps; delivery formats stop at 60.
pub fn at_most_60(mut fps: Rat) -> Rat {
    while fps.f() > 61.0 { fps = if fps.num % 2 == 0 { Rat::new(fps.num / 2, fps.den) } else { Rat::new(60, 1) } }
    fps
}

/// A clean target for footage that cannot be copied (VP9, ProRes, interlaced…) or in Everywhere mode.
fn normalised(c: &Clip, o: &Options) -> Target {
    let everywhere = o.mode == Mode::Everywhere;
    let (mut w, mut h) = c.display();
    if everywhere && w.max(h) > 4096 {
        let k = 3840.0 / w.max(h) as f64;
        (w, h) = ((w as f64 * k) as u32, (h as f64 * k) as u32);
    }
    let big = w.max(h) > 1920;
    Target {
        codec: if everywhere || (!big && !c.ten_bit) { Codec::H264 } else { Codec::Hevc },
        ten_bit: c.ten_bit && !everywhere,
        w: w & !1, h: h & !1, rotation: 0,
        fps: if everywhere { at_most_60(c.fps) } else { c.fps },
        color: if everywhere || c.color.light == Light::Sdr { Color::sdr() } else {
            Color { light: c.color.light, full_range: false, primaries: "bt2020".into(), matrix: "bt2020nc".into() }
        },
        steady: true, audio: None,
    }
}

fn pick_audio(takes: &[Take]) -> Option<(u32, u32)> {
    let total = |f: (u32, u32)| -> f64 {
        takes.iter().filter(|t| t.clip.audio.as_ref().is_some_and(|a| a.aac_lc && (a.rate, a.channels) == f)).map(Take::len).sum()
    };
    let formats: Vec<(u32, u32)> = takes.iter().filter_map(|t| t.clip.audio.as_ref()).filter(|a| a.aac_lc).map(|a| (a.rate, a.channels)).collect();
    let best = formats.into_iter().max_by(|a, b| total(*a).total_cmp(&total(*b)));
    best.or_else(|| takes.iter().any(|t| t.clip.audio.is_some()).then_some((48000, 2)))
}

fn reasons(c: &Clip, t: &Target, o: &Options) -> Vec<Why> {
    if o.mode == Mode::Everywhere { return vec![Why::Everywhere] }
    let mut w = vec![];
    if c.codec != Some(t.codec) || c.ten_bit != t.ten_bit || !c.plain { w.push(Why::Codec) }
    if c.display() != t.display() { w.push(Why::Size) } else if c.rotation != t.rotation { w.push(Why::Rotation) }
    if c.fps != t.fps { w.push(Why::Rate) } else if o.force_steady && !c.steady() { w.push(Why::Uneven) }
    if c.color != t.color {
        w.push(match (c.color.light, t.color.light) {
            (Light::Hlg | Light::Pq, Light::Sdr) => Why::HdrToSdr,
            (Light::Sdr, Light::Hlg | Light::Pq) => Why::SdrToHdr,
            _ => Why::Color,
        });
    }
    w
}

/// Size of the picture inside the target frame, black bars excluded.
pub fn fitted(c: &Clip, t: &Target) -> (u32, u32) {
    let ((w, h), (tw, th)) = (c.display(), t.display());
    let k = (tw as f64 / w as f64).min(th as f64 / h as f64);
    let even = |x: f64, max: u32| (((x / 2.0).round() as u32) * 2).clamp(2, max);
    (even(w as f64 * k, tw), even(h as f64 * k, th))
}

fn estimate(t: &Take, i: &Item, target: &Target) -> u64 {
    if i.copy { return (t.clip.size as f64 * t.len() / t.clip.duration) as u64 }
    let (w, h) = fitted(&t.clip, target);
    let per_pixel = if target.codec == Codec::H264 { 0.11 } else { 0.08 };
    (w as f64 * h as f64 * target.fps.f() * per_pixel / 8.0 * t.len() + 32_000.0 * t.len()) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::Audio;
    use std::path::PathBuf;

    fn clip(w: u32, h: u32, rotation: u32, fps: Rat, light: Light, secs: f64) -> Clip {
        Clip {
            path: PathBuf::from("a.mp4"), size: 1000, duration: secs, start: 0.0, video_start: 0.0, codec_name: "hevc".into(), codec: Some(Codec::Hevc),
            w, h, rotation, sar: 1.0, ten_bit: true, plain: true, interlaced: false, fps, frames: Some((secs * fps.f()).round() as u64), preroll: 0,
            color: Color { light, ..Color::sdr() }, dolby_vision: false, bitrate: 1, extradata: String::new(), b_frames: false,
            audio: Some(Audio { codec: "aac".into(), aac_lc: true, rate: 48000, channels: 2 }), audio_index: 0, created: String::new(),
        }
    }
    const F60: Rat = Rat::new(60000, 1001);

    #[test]
    fn longest_format_is_kept_and_odd_ones_are_converted() {
        let t = vec![
            Take::new(clip(3840, 2160, 180, Rat::new(120, 1), Light::Hlg, 88.0)),
            Take::new(clip(3840, 2160, 0, F60, Light::Sdr, 15.0)),
            Take::new(clip(3840, 2160, 0, F60, Light::Sdr, 700.0)),
        ];
        let p = plan(&t, &Options::default()).unwrap();
        assert_eq!(p.items.iter().map(|i| i.copy).collect::<Vec<_>>(), [false, true, true]);
        assert_eq!(p.items[0].why, [Why::Rotation, Why::Rate, Why::HdrToSdr]);
        assert!(p.target.steady);
    }

    #[test]
    fn two_portrait_phone_clips_stay_untouched() {
        let t = vec![Take::new(clip(1920, 1080, 270, Rat::new(30, 1), Light::Hlg, 10.0)); 2];
        let p = plan(&t, &Options::default()).unwrap();
        assert!(p.items.iter().all(|i| i.copy));
        assert_eq!(p.target.display(), (1080, 1920));
    }

    #[test]
    fn uneven_clips_are_copied_unless_steady_is_forced() {
        let mut c = clip(1920, 1080, 0, Rat::new(60, 1), Light::Sdr, 100.0);
        c.frames = Some(5950);
        let t = vec![Take::new(c), Take::new(clip(1920, 1080, 0, Rat::new(60, 1), Light::Sdr, 20.0))];
        let p = plan(&t, &Options::default()).unwrap();
        assert!(p.items[0].copy && !p.target.steady);
        let p = plan(&t, &Options { force_steady: true, ..Options::default() }).unwrap();
        assert_eq!(p.items[0].why, [Why::Uneven]);
        assert!(p.items[1].copy && p.target.steady);
    }

    #[test]
    fn portrait_fits_between_bars() {
        let land = clip(3840, 2160, 0, F60, Light::Sdr, 100.0);
        let p = plan(&[Take::new(land)], &Options::default()).unwrap();
        assert_eq!(fitted(&clip(1920, 1080, 270, F60, Light::Sdr, 1.0), &p.target), (1216, 2160));
    }

    #[test]
    fn everywhere_is_h264_sdr_at_most_60() {
        let t = vec![Take::new(clip(5312, 2988, 0, Rat::new(120000, 1001), Light::Hlg, 10.0))];
        let p = plan(&t, &Options { mode: Mode::Everywhere, ..Options::default() }).unwrap();
        assert_eq!((p.target.codec, p.target.w, p.target.fps, p.target.color.light), (Codec::H264, 3840, F60, Light::Sdr));
    }
}
