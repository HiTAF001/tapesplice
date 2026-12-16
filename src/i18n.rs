//! Language selection, Turkish/English copy, formatting, and settings persistence.

use crate::engine::Report;
use crate::ff::{Caps, Codec, Encoder};
use crate::plan::{Item, Plan, Target, Why};
use crate::probe::{Clip, Light};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Tr,
    En,
}

impl Lang {
    /// Detect UI language from OS (primary language ID 0x1f = Turkish, else English).
    pub fn detect() -> Lang {
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            extern "system" {
                fn GetUserDefaultUILanguage() -> u16;
            }
            let id = unsafe { GetUserDefaultUILanguage() };
            if (id & 0x03ff) == 0x001f {
                Lang::Tr
            } else {
                Lang::En
            }
        }
        #[cfg(not(windows))]
        {
            let env = std::env::var("LC_ALL")
                .or_else(|_| std::env::var("LANG"))
                .unwrap_or_default();
            if env.to_ascii_lowercase().starts_with("tr") {
                Lang::Tr
            } else {
                Lang::En
            }
        }
    }

    pub fn from_env() -> Option<Lang> {
        let v = std::env::var("TAPESPLICE_LANG").ok()?;
        match v.trim().to_ascii_lowercase().as_str() {
            "tr" => Some(Lang::Tr),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Tr => "tr",
            Lang::En => "en",
        }
    }

    pub fn toggle(self) -> Lang {
        match self {
            Lang::Tr => Lang::En,
            Lang::En => Lang::Tr,
        }
    }

    /// Pick between Turkish and English text side by side so neither is forgotten.
    pub fn t<'a>(self, tr: &'a str, en: &'a str) -> &'a str {
        match self {
            Lang::Tr => tr,
            Lang::En => en,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SavedSettings {
    pub lang: Option<Lang>,
    pub ffmpeg_dir: Option<PathBuf>,
}

impl SavedSettings {
    pub fn path() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("tapesplice").join("ayarlar.txt"))
        }
        #[cfg(not(windows))]
        {
            std::env::var_os("HOME")
                .map(|p| PathBuf::from(p).join(".config").join("tapesplice").join("ayarlar.txt"))
        }
    }

    pub fn load() -> SavedSettings {
        let mut out = SavedSettings::default();
        let Some(p) = Self::path() else { return out };
        let Ok(text) = std::fs::read_to_string(p) else { return out };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "lang" => {
                    out.lang = match v.to_ascii_lowercase().as_str() {
                        "tr" => Some(Lang::Tr),
                        "en" => Some(Lang::En),
                        _ => None,
                    };
                }
                "ffmpeg" if !v.is_empty() => {
                    out.ffmpeg_dir = Some(PathBuf::from(v));
                }
                _ => {}
            }
        }
        out
    }

    pub fn save(&self) {
        let Some(p) = Self::path() else { return };
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut lines = Vec::new();
        if let Some(l) = self.lang {
            lines.push(format!("lang={}", l.code()));
        }
        if let Some(dir) = &self.ffmpeg_dir {
            lines.push(format!("ffmpeg={}", dir.display()));
        }
        let _ = std::fs::write(p, lines.join("\n"));
    }
}

/// Precise timecode: `m:ss.cc` under one hour, `h:mm:ss.cc` at or above one hour.
pub fn fmt_timecode(secs: f64) -> String {
    if !secs.is_finite() {
        return "0:00.00".into();
    }
    let cs_total = (secs.max(0.0) * 100.0).round() as u64;
    let cs = cs_total % 100;
    let total_s = cs_total / 100;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{cs:02}")
    } else {
        format!("{m}:{s:02}.{cs:02}")
    }
}

/// Whole-second duration: `m:ss` under one hour, `h:mm:ss` at or above one hour.
pub fn fmt_hms(secs: f64) -> String {
    if !secs.is_finite() {
        return "0:00".into();
    }
    let total_s = secs.max(0.0).round() as u64;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Percent formatting: Turkish `%50`, English `50%`.
pub fn fmt_percent(lang: Lang, pct: u32) -> String {
    match lang {
        Lang::Tr => format!("%{pct}"),
        Lang::En => format!("{pct}%"),
    }
}

/// Format a `SystemTime` as UTC ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`) so it sorts alongside `clip.created`.
pub fn system_time_to_iso(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    // Howard Hinnant civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Decimal number with comma in Turkish and dot in English.
pub fn fmt_decimal(lang: Lang, value: f64, places: usize) -> String {
    let s = format!("{value:.places$}");
    match lang {
        Lang::Tr => s.replace('.', ","),
        Lang::En => s,
    }
}

pub fn fmt_fps(lang: Lang, fps: f64) -> String {
    if (fps - fps.round()).abs() < 0.01 {
        format!("{}", fps.round() as u64)
    } else {
        fmt_decimal(lang, fps, 2)
    }
}

pub fn fmt_bytes(lang: Lang, bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    let (val, unit) = if b >= TB {
        (b / TB, "TB")
    } else if b >= GB {
        (b / GB, "GB")
    } else if b >= MB {
        (b / MB, "MB")
    } else if b >= KB {
        (b / KB, "KB")
    } else {
        return format!("{bytes} B");
    };
    if val >= 100.0 {
        format!("{} {unit}", val.round() as u64)
    } else {
        format!("{} {unit}", fmt_decimal(lang, val, 1))
    }
}

pub fn fmt_eta(lang: Lang, secs: f64) -> String {
    let s = if secs.is_finite() { secs.max(0.0).round() as u64 } else { 0 };
    if s < 60 {
        let s = s.max(1);
        match lang {
            Lang::Tr => format!("{s} sn kaldı"),
            Lang::En => format!("{s} s left"),
        }
    } else if s < 3600 {
        let m = (s + 30) / 60;
        match lang {
            Lang::Tr => format!("{m} dk kaldı"),
            Lang::En => format!("{m} min left"),
        }
    } else {
        let h = s / 3600;
        let m = ((s % 3600) + 30) / 60;
        match lang {
            Lang::Tr => format!("{h} sa {m} dk kaldı"),
            Lang::En => format!("{h} h {m} min left"),
        }
    }
}

fn tr_possessive(n: usize) -> &'static str {
    match n % 10 {
        1 | 5 | 8 => "'i",
        2 | 7 => "'si",
        3 | 4 => "'ü",
        6 => "'sı",
        9 => "'u",
        _ => match n % 100 {
            10 | 30 => "'u",
            20 | 50 => "'si",
            40 | 60 | 90 => "'ı",
            70 | 80 => "'i",
            _ => {
                if n > 0 && n % 1000 == 0 {
                    "'i"
                } else {
                    "'ü"
                }
            }
        },
    }
}

pub fn encoder_label(lang: Lang, caps: &Caps) -> &'static str {
    let enc = if caps.h264 != Encoder::Software {
        caps.h264
    } else if caps.hevc != Encoder::Software {
        caps.hevc
    } else {
        Encoder::Software
    };
    match enc {
        Encoder::Nvenc => lang.t("NVENC (ekran kartı)", "NVENC (graphics card)"),
        Encoder::Qsv => lang.t("QSV (ekran kartı)", "QSV (graphics card)"),
        Encoder::Amf => lang.t("AMF (ekran kartı)", "AMF (graphics card)"),
        Encoder::Software => lang.t("x264/x265 (işlemci, yavaş)", "x264/x265 (processor, slow)"),
    }
}

pub fn codec_label(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "H.264",
        Codec::Hevc => "HEVC",
    }
}

pub fn picture_label(lang: Lang, clip: &Clip) -> String {
    let (w, h) = clip.display();
    let fps = fmt_fps(lang, clip.fps.f());
    let codec = match clip.codec {
        Some(Codec::H264) => "H.264",
        Some(Codec::Hevc) => "HEVC",
        None if !clip.codec_name.is_empty() => clip.codec_name.as_str(),
        None => "?",
    };
    let mut parts = vec![format!("{w} x {h}"), format!("{fps} fps"), codec.to_string()];
    if clip.ten_bit {
        parts.push("10-bit".into());
    }
    if clip.bitrate > 0 {
        let mbps = clip.bitrate as f64 / 1_000_000.0;
        parts.push(format!("{} Mb/s", fmt_decimal(lang, mbps, 1)));
    }
    parts.join(", ")
}

pub fn light_label(lang: Lang, clip: &Clip) -> String {
    let base = match clip.color.light {
        Light::Sdr => "SDR",
        Light::Hlg => "HDR (HLG)",
        Light::Pq => "HDR (PQ)",
    };
    if clip.dolby_vision {
        format!("{base}, Dolby Vision")
    } else if clip.color.full_range {
        match lang {
            Lang::Tr => format!("{base}, tam aralık"),
            Lang::En => format!("{base}, full range"),
        }
    } else {
        base.to_string()
    }
}

pub fn sound_label(lang: Lang, clip: &Clip) -> String {
    let Some(a) = &clip.audio else {
        return lang.t("Yok", "None").to_string();
    };
    let khz = if a.rate % 1000 == 0 {
        format!("{} kHz", a.rate / 1000)
    } else {
        format!("{} kHz", fmt_decimal(lang, a.rate as f64 / 1000.0, 1))
    };
    let ch = match a.channels {
        1 => lang.t("mono", "mono").to_string(),
        2 => lang.t("stereo", "stereo").to_string(),
        n => match lang {
            Lang::Tr => format!("{n} kanal"),
            Lang::En => format!("{n} ch"),
        },
    };
    let codec = if a.codec.is_empty() { lang.t("ses", "audio") } else { a.codec.as_str() };
    format!("{codec}, {khz}, {ch}")
}

/// One sentence describing what happens to a single clip in the current plan.
pub fn why_sentence(lang: Lang, clip: &Clip, target: &Target, item: &Item) -> String {
    if item.copy {
        if target.audio.is_some() && !item.copy_audio {
            return lang
                .t(
                    "Görüntü olduğu gibi kopyalanır, ses çevrilir.",
                    "Video copied as-is, sound re-encoded.",
                )
                .to_string();
        }
        return lang.t("Olduğu gibi kopyalanır.", "Copied as-is.").to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    for why in &item.why {
        match why {
            Why::Everywhere => {
                return lang
                    .t(
                        "Çevrilir: her yerde açılsın (H.264 SDR).",
                        "Re-encoded: plays everywhere (H.264 SDR).",
                    )
                    .to_string();
            }
            Why::HdrToSdr => parts.push("HDR → SDR".into()),
            Why::SdrToHdr => parts.push("SDR → HDR".into()),
            Why::Color => parts.push(lang.t("renk alanı", "color space").into()),
            Why::Rate => {
                let from = fmt_fps(lang, clip.fps.f());
                let to = fmt_fps(lang, target.fps.f());
                parts.push(format!("{from} → {to} fps"));
            }
            Why::Size => {
                let (cw, ch) = clip.display();
                let (tw, th) = target.display();
                parts.push(format!("{cw}x{ch} → {tw}x{th}"));
            }
            Why::Rotation => parts.push(lang.t("yön", "orientation").into()),
            Why::Codec => {
                let from = match clip.codec {
                    Some(c) => codec_label(c),
                    None if !clip.codec_name.is_empty() => clip.codec_name.as_str(),
                    None => lang.t("kodek", "codec"),
                };
                let to = codec_label(target.codec);
                if from != to {
                    parts.push(format!("{from} → {to}"));
                } else if clip.ten_bit != target.ten_bit {
                    let fb = if clip.ten_bit { "10-bit" } else { "8-bit" };
                    let tb = if target.ten_bit { "10-bit" } else { "8-bit" };
                    parts.push(format!("{fb} → {tb}"));
                } else {
                    parts.push(lang.t("piksel biçimi", "pixel format").into());
                }
            }
            Why::Uneven => parts.push(lang.t("düzensiz kare aralığı", "uneven frame spacing").into()),
        }
    }
    let joined = parts.join(", ");
    match lang {
        Lang::Tr => format!("Çevrilir: {joined}."),
        Lang::En => format!("Re-encoded: {joined}."),
    }
}

/// Bottom-bar summary sentence and whether free disk space is insufficient.
pub fn summary_sentence(lang: Lang, plan: &Plan, free: Option<u64>) -> (String, bool) {
    let total = plan.items.len();
    let copied = plan.items.iter().filter(|i| i.copy).count();
    let encoded = total.saturating_sub(copied);
    let dur = fmt_hms(plan.seconds);
    let est = fmt_bytes(lang, plan.bytes);
    let short = free.is_some_and(|f| plan.bytes > f);

    let head = match lang {
        Lang::Tr => format!("{total} video, {dur} tek dosyada."),
        Lang::En => {
            if total == 1 {
                format!("1 clip, {dur} in one file.")
            } else {
                format!("{total} clips, {dur} in one file.")
            }
        }
    };

    let middle = match (lang, copied, encoded) {
        (Lang::Tr, c, 0) if c == 1 => "Olduğu gibi kopyalanır.".to_string(),
        (Lang::Tr, _, 0) => "Hepsi olduğu gibi kopyalanır.".to_string(),
        (Lang::Tr, 0, e) if e == 1 => "Çevrilir.".to_string(),
        (Lang::Tr, 0, _) => "Hepsi çevrilir.".to_string(),
        (Lang::Tr, c, e) => format!(
            "{c}{} olduğu gibi kopyalanır, {e}{} çevrilir.",
            tr_possessive(c),
            tr_possessive(e)
        ),
        (Lang::En, c, 0) if c == 1 => "Copied as-is.".to_string(),
        (Lang::En, _, 0) => "All copied as-is.".to_string(),
        (Lang::En, 0, e) if e == 1 => "Re-encoded.".to_string(),
        (Lang::En, 0, _) => "All re-encoded.".to_string(),
        (Lang::En, c, e) => format!("{c} copied as-is, {e} re-encoded."),
    };

    let tail = match (lang, free, short) {
        (Lang::Tr, Some(f), true) => {
            format!("Yaklaşık {est} gerekiyor, diskte {} boş. Yer yetersiz.", fmt_bytes(lang, f))
        }
        (Lang::Tr, Some(f), false) => {
            format!("Yaklaşık {est}, diskte {} boş.", fmt_bytes(lang, f))
        }
        (Lang::Tr, None, _) => format!("Yaklaşık {est}."),
        (Lang::En, Some(f), true) => {
            format!("Needs about {est}, only {} free on disk. Not enough space.", fmt_bytes(lang, f))
        }
        (Lang::En, Some(f), false) => {
            format!("About {est}, {} free on disk.", fmt_bytes(lang, f))
        }
        (Lang::En, None, _) => format!("About {est}."),
    };

    (format!("{head} {middle} {tail}"), short)
}

pub fn progress_sentence(lang: Lang, done: f64, left: Option<f64>, take: usize, total: usize) -> String {
    let pc = (done.clamp(0.0, 1.0) * 100.0).round() as u32;
    let pct = fmt_percent(lang, pc);
    let base = match left {
        Some(l) => format!("{pct}, {}", fmt_eta(lang, l)),
        None => pct,
    };
    if total > 1 {
        let idx = (take + 1).min(total);
        format!("{base} ({idx}/{total})")
    } else {
        base
    }
}

pub fn checking_sentence(lang: Lang, frac: f64) -> String {
    let pc = (frac.clamp(0.0, 1.0) * 100.0).round() as u32;
    let pct = fmt_percent(lang, pc);
    match lang {
        Lang::Tr => format!("Geçişler kontrol ediliyor, {pct}."),
        Lang::En => format!("Checking joins, {pct}."),
    }
}

pub fn done_sentence(lang: Lang, report: &Report, is_short: bool, hevc_note: bool) -> String {
    let dur = fmt_hms(report.seconds);
    if is_short {
        return match lang {
            Lang::Tr => format!("Bitti, {dur}. Dikey video kaydedildi."),
            Lang::En => format!("Done, {dur}. Vertical video saved."),
        };
    }
    let mut text = if report.clean() {
        match (lang, report.joins) {
            (Lang::Tr, 0) => format!("Bitti, {dur}. Kare sayısı kontrol edildi."),
            (Lang::Tr, j) => format!("Bitti, {dur}. Kare sayısı ve {j} geçiş kontrol edildi."),
            (Lang::En, 0) => format!("Done, {dur}. Frame count checked."),
            (Lang::En, 1) => format!("Done, {dur}. Frame count and 1 join checked."),
            (Lang::En, j) => format!("Done, {dur}. Frame count and {j} joins checked."),
        }
    } else {
        let mut notes = Vec::new();
        if !report.bad_joins.is_empty() {
            let tcs: Vec<String> = report.bad_joins.iter().map(|t| fmt_hms(*t)).collect();
            match lang {
                Lang::Tr => notes.push(format!("şu noktalara bak: {}", tcs.join(", "))),
                Lang::En => notes.push(format!("check at {}", tcs.join(", "))),
            }
        }
        if report.frames != report.expected_frames {
            match lang {
                Lang::Tr => notes.push(format!(
                    "beklenen {} yerine {} kare",
                    report.expected_frames, report.frames
                )),
                Lang::En => notes.push(format!(
                    "{} of {} expected frames",
                    report.frames, report.expected_frames
                )),
            }
        }
        match lang {
            Lang::Tr => format!("Bitti, {dur}. Kontrol gerek: {}.", notes.join("; ")),
            Lang::En => format!("Done, {dur}. Review needed: {}.", notes.join("; ")),
        }
    };
    if hevc_note {
        text.push_str(lang.t(
            " iPhone'da açılmayabilir; gerekirse Ayarlar'da \"Her yerde açılsın\" seç.",
            " It may not open on iPhones; if needed choose \"Plays everywhere\" in Settings.",
        ));
    }
    text
}

pub fn unreadable_sentence(lang: Lang, files: &[String]) -> String {
    let shown: Vec<&str> = files.iter().take(4).map(String::as_str).collect();
    let more = files.len().saturating_sub(shown.len());
    let list = if more > 0 {
        match lang {
            Lang::Tr => format!("{} (+{more})", shown.join(", ")),
            Lang::En => format!("{} (+{more})", shown.join(", ")),
        }
    } else {
        shown.join(", ")
    };
    match lang {
        Lang::Tr => format!("Okunamayan dosya: {list}."),
        Lang::En => format!("Could not read: {list}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{plan, Options, Take};
    use crate::probe::{Audio, Color, Rat};

    fn sample_clip(name: &str, secs: f64, size: u64, fps: Rat, light: Light) -> Clip {
        Clip {
            path: PathBuf::from(name),
            size,
            duration: secs,
            start: 0.0,
            video_start: 0.0,
            codec_name: "hevc".into(),
            codec: Some(Codec::Hevc),
            w: 3840,
            h: 2160,
            rotation: 0,
            sar: 1.0,
            ten_bit: false,
            plain: true,
            interlaced: false,
            fps,
            frames: Some((secs * fps.f()).round() as u64),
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

    #[test]
    fn timecode_formatting() {
        assert_eq!(fmt_timecode(0.0), "0:00.00");
        assert_eq!(fmt_timecode(-3.2), "0:00.00");
        assert_eq!(fmt_timecode(5.24), "0:05.24");
        assert_eq!(fmt_timecode(59.999), "1:00.00");
        assert_eq!(fmt_timecode(3661.5), "1:01:01.50");
        assert_eq!(fmt_hms(0.0), "0:00");
        assert_eq!(fmt_hms(65.4), "1:05");
        assert_eq!(fmt_hms(3965.0), "1:06:05");
        assert_eq!(fmt_percent(Lang::Tr, 50), "%50");
        assert_eq!(fmt_percent(Lang::En, 50), "50%");
    }

    #[test]
    fn iso_time_and_hevc_done_note() {
        assert_eq!(system_time_to_iso(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        let t = UNIX_EPOCH + std::time::Duration::from_secs(1_765_853_254);
        assert_eq!(system_time_to_iso(t), "2025-12-16T02:47:34Z");

        let r = Report { seconds: 65.0, frames: 3900, expected_frames: 3900, joins: 2, ..Default::default() };
        let tr = done_sentence(Lang::Tr, &r, false, true);
        assert!(tr.contains("iPhone'da açılmayabilir; gerekirse Ayarlar'da \"Her yerde açılsın\" seç."));
        let en = done_sentence(Lang::En, &r, false, true);
        assert!(en.contains("It may not open on iPhones; if needed choose \"Plays everywhere\" in Settings."));
        assert!(!done_sentence(Lang::Tr, &r, false, false).contains("iPhone"));
    }

    #[test]
    fn summary_sentence_tr_and_en() {
        let f60 = Rat::new(60000, 1001);
        let f120 = Rat::new(120, 1);
        let gb = 1024u64 * 1024 * 1024;
        let mut takes = Vec::new();
        for i in 0..6 {
            takes.push(Take::new(sample_clip(&format!("c{i}.mp4"), 600.0, 9 * gb, f60, Light::Sdr)));
        }
        for i in 0..2 {
            takes.push(Take::new(sample_clip(&format!("h{i}.mp4"), 182.5, 2 * gb, f120, Light::Hlg)));
        }
        let p = plan(&takes, &Options::default()).unwrap();

        let (tr_ok, tr_short) = summary_sentence(Lang::Tr, &p, Some(112 * gb));
        assert!(!tr_short);
        assert!(tr_ok.starts_with("8 video, 1:06:05 tek dosyada."));
        assert!(tr_ok.contains("6'sı olduğu gibi kopyalanır, 2'si çevrilir."));
        assert!(tr_ok.contains("112 GB boş."));
        assert!(tr_ok.contains(','));

        let (en_ok, en_short) = summary_sentence(Lang::En, &p, Some(112 * gb));
        assert!(!en_short);
        assert!(en_ok.starts_with("8 clips, 1:06:05 in one file."));
        assert!(en_ok.contains("6 copied as-is, 2 re-encoded."));
        assert!(en_ok.contains("112 GB free on disk."));

        let (tr_low, tr_is_short) = summary_sentence(Lang::Tr, &p, Some(2 * gb));
        assert!(tr_is_short);
        assert!(tr_low.contains("Yer yetersiz."));

        let (en_low, en_is_short) = summary_sentence(Lang::En, &p, Some(2 * gb));
        assert!(en_is_short);
        assert!(en_low.contains("Not enough space."));
    }
}
