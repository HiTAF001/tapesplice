//! Finding FFmpeg, starting it without console windows and learning what it can do here.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// A command that never flashes a console window and yields to foreground work.
pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        c.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    c
}

impl Tools {
    pub fn in_dir(dir: &Path) -> Option<Tools> {
        let t = Tools { ffmpeg: dir.join(exe("ffmpeg")), ffprobe: dir.join(exe("ffprobe")) };
        (t.ffmpeg.is_file() && t.ffprobe.is_file()).then_some(t)
    }

    /// Saved folder, folder of this program, PATH, then the places package managers use.
    pub fn locate(saved: Option<&Path>) -> Option<Tools> {
        if let Some(t) = saved.and_then(Tools::in_dir) { return Some(t) }
        if let Some(t) = std::env::current_exe().ok().and_then(|p| Tools::in_dir(p.parent()?)) { return Some(t) }
        if let Some(path) = std::env::var_os("PATH") {
            if let Some(t) = std::env::split_paths(&path).find_map(|d| Tools::in_dir(&d)) { return Some(t) }
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            dirs.push(local.join(r"Microsoft\WinGet\Links"));
            for pkg in read_dirs(&local.join(r"Microsoft\WinGet\Packages")) {
                if pkg.file_name().is_some_and(|n| n.to_string_lossy().contains("FFmpeg")) {
                    dirs.extend(read_dirs(&pkg).into_iter().map(|d| d.join("bin")));
                }
            }
        }
        if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) { dirs.push(home.join(r"scoop\shims")) }
        dirs.extend([r"C:\ffmpeg\bin", r"C:\ProgramData\chocolatey\bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
        dirs.iter().find_map(|d| Tools::in_dir(d))
    }
}

fn read_dirs(p: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(p).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Codec { H264, Hevc }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder { Nvenc, Qsv, Amf, Software }

impl Encoder {
    pub fn name(self, codec: Codec) -> &'static str {
        match (self, codec) {
            (Encoder::Nvenc, Codec::H264) => "h264_nvenc",
            (Encoder::Nvenc, Codec::Hevc) => "hevc_nvenc",
            (Encoder::Qsv, Codec::H264) => "h264_qsv",
            (Encoder::Qsv, Codec::Hevc) => "hevc_qsv",
            (Encoder::Amf, Codec::H264) => "h264_amf",
            (Encoder::Amf, Codec::Hevc) => "hevc_amf",
            (Encoder::Software, Codec::H264) => "libx264",
            (Encoder::Software, Codec::Hevc) => "libx265",
        }
    }

    /// Pixel layout the encoder wants for 4:2:0 video.
    pub fn pix_fmt(self, ten_bit: bool) -> &'static str {
        match (self, ten_bit) {
            (Encoder::Software, true) => "yuv420p10le",
            (Encoder::Software, false) => "yuv420p",
            (_, true) => "p010le",
            (_, false) => "nv12",
        }
    }

    /// Visually transparent settings. No B-frames: every joined piece then has the same frame
    /// delay, and any frame can be the last one when the piece is cut again.
    pub fn args(self, codec: Codec, ten_bit: bool, gop: u32) -> Vec<String> {
        let mut a: Vec<String> = vec!["-c:v".into(), self.name(codec).into()];
        let mut add = |s: &str| a.extend(s.split(' ').map(String::from));
        if codec == Codec::Hevc { add(if ten_bit { "-profile:v main10" } else { "-profile:v main" }) } else { add("-profile:v high") }
        match self {
            Encoder::Nvenc => add("-preset p7 -tune hq -rc vbr -cq 17 -b:v 0 -spatial-aq 1 -bf 0"),
            Encoder::Qsv => add("-preset slower -global_quality 17 -bf 0"),
            Encoder::Amf => add("-quality quality -rc cqp -qp_i 17 -qp_p 18 -header_insertion_mode idr"),
            Encoder::Software if codec == Codec::H264 => add("-preset medium -crf 16 -bf 0"),
            Encoder::Software => add("-preset medium -crf 17 -x265-params bframes=0:open-gop=0:log-level=error"),
        }
        add(&format!("-g {gop}"));
        a
    }
}

/// What this computer can do, found by trying it.
#[derive(Clone, Debug)]
pub struct Caps {
    pub h264: Encoder,
    pub hevc: Encoder,
    pub hevc10: Encoder,
    /// libplacebo with a working Vulkan device
    pub placebo: bool,
}

impl Caps {
    pub fn encoder(&self, codec: Codec, ten_bit: bool) -> Encoder {
        match (codec, ten_bit) {
            (Codec::H264, _) => self.h264,
            (Codec::Hevc, false) => self.hevc,
            (Codec::Hevc, true) => self.hevc10,
        }
    }

    pub fn detect(t: &Tools) -> Caps {
        let try_args = |args: &[String]| -> bool {
            command(&t.ffmpeg).args(["-nostdin", "-v", "error"]).args(args).args(["-f", "null", "-"])
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
        };
        let pick = |codec: Codec, ten: bool| -> Encoder {
            [Encoder::Nvenc, Encoder::Qsv, Encoder::Amf].into_iter().find(|e| {
                let mut a: Vec<String> = ["-f", "lavfi", "-i", "color=gray:s=640x360:r=30"].map(String::from).to_vec();
                a.extend(["-frames:v".into(), "3".into(), "-pix_fmt".into(), e.pix_fmt(ten).into()]);
                a.extend(e.args(codec, ten, 30));
                try_args(&a)
            }).unwrap_or(Encoder::Software)
        };
        let placebo_args: Vec<String> = ["-init_hw_device", "vulkan", "-f", "lavfi", "-i", "color=gray:s=640x360:r=30", "-frames:v", "1",
            "-vf", "libplacebo=colorspace=bt709:format=yuv420p"].map(String::from).to_vec();
        std::thread::scope(|s| {
            let a = s.spawn(|| pick(Codec::H264, false));
            let b = s.spawn(|| pick(Codec::Hevc, false));
            let c = s.spawn(|| pick(Codec::Hevc, true));
            let p = s.spawn(|| try_args(&placebo_args));
            Caps { h264: a.join().unwrap(), hevc: b.join().unwrap(), hevc10: c.join().unwrap(), placebo: p.join().unwrap() }
        })
    }
}
