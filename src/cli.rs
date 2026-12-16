//! The same engine from a terminal.

use crate::engine::{self, Event};
use crate::ff::{Caps, Tools};
use crate::plan::{plan, Mode, Options, Take};
use crate::probe::probe;
use crate::shorts;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const HELP: &str = "tapesplice - join videos from different cameras, re-encoding only what has to be

  tapesplice plan  CLIP...                       show what would happen
  tapesplice join  -o OUT.mp4 CLIP...            join the clips in this order
  tapesplice short -o OUT.mp4 [--pos 0..1] CLIP  cut a vertical 9:16 video

CLIP is a file name, optionally with trim points in seconds: video.mp4@12.5-40
Options: --everywhere     re-encode everything to H.264 SDR
         --steady         also re-encode clips with uneven frame spacing
         --match N        make everything match clip number N
         --overwrite      replace OUT if it exists";

/// Commands handled here; anything else opens the window.
pub const VERBS: [&str; 5] = ["plan", "join", "short", "help", "--help"];

fn parse_take(t: &Tools, arg: &str) -> Result<Take, String> {
    let (file, range) = match arg.rsplit_once('@') {
        Some((f, r)) if !Path::new(arg).exists() => (f, Some(r)),
        _ => (arg, None),
    };
    let mut take = Take::new(probe(t, Path::new(file)).map_err(|e| format!("{file}: {e}"))?);
    if let Some((a, b)) = range.and_then(|r| r.split_once('-')) {
        if let Ok(a) = a.parse::<f64>() { take.cut_in = a.clamp(0.0, take.clip.duration) }
        if let Ok(b) = b.parse::<f64>() { take.cut_out = b.clamp(take.cut_in, take.clip.duration) }
    }
    if take.len() < 0.1 { return Err(format!("{file}: nothing left after trimming")) }
    Ok(take)
}

pub fn run(args: &[String]) -> i32 {
    match go(args) {
        Ok(code) => code,
        Err(e) => { eprintln!("tapesplice: {e}"); 1 }
    }
}

fn go(args: &[String]) -> Result<i32, String> {
    let Some(verb) = args.first().map(String::as_str).filter(|v| ["plan", "join", "short"].contains(v)) else {
        println!("{HELP}");
        return Ok(0);
    };
    let (mut out, mut pos, mut o, mut files, mut overwrite) = (None, 0.5, Options::default(), vec![], false);
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" => out = it.next().map(PathBuf::from),
            "--pos" => pos = it.next().and_then(|x| x.parse().ok()).ok_or("--pos needs a number")?,
            "--match" => {
                let n = it.next().and_then(|x| x.parse::<usize>().ok()).and_then(|n| n.checked_sub(1));
                o.reference = Some(n.ok_or("--match needs a clip number")?);
            }
            "--everywhere" => o.mode = Mode::Everywhere,
            "--steady" => o.force_steady = true,
            "--overwrite" => overwrite = true,
            x if x.starts_with("--") => return Err(format!("unknown option {x}")),
            x => files.push(x),
        }
    }
    let t = Tools::locate(None).ok_or("FFmpeg not found")?;
    let takes = files.iter().map(|f| parse_take(&t, f)).collect::<Result<Vec<_>, _>>()?;
    let p = plan(&takes, &o).ok_or("no clips given")?;
    if verb != "short" {
        let (w, h) = p.target.display();
        println!("target: {w}x{h} {:?}{} {:.2} fps {:?}{} audio {:?}", p.target.codec, if p.target.ten_bit { " 10-bit" } else { "" }, p.target.fps.f(),
            p.target.color.light, if p.target.steady { " steady" } else { "" }, p.target.audio);
        for (i, (k, item)) in takes.iter().zip(&p.items).enumerate() {
            println!("{:>2}. {:<28} {:>9.3} s  {}{}", i + 1, k.clip.name(), k.len(), if item.copy { "copy".into() } else { format!("re-encode {:?}", item.why) },
                if item.copy_audio { "" } else { "  (sound re-encoded)" });
        }
    }
    if verb == "plan" {
        for x in engine::pieces(&t, &takes, &p) { println!("    {x:?}") }
        return Ok(0);
    }
    let out = out.ok_or("missing -o OUT.mp4")?;
    if out.exists() && !overwrite { return Err(format!("{} exists (use --overwrite)", out.display())) }
    let caps = Caps::detect(&t);
    println!("{caps:?}");
    let code = Cell::new(1);
    let shown = Cell::new(-1i64);
    let send = |e: Event| match e {
        Event::Progress { done, at, left, .. } => {
            let pc = (done * 100.0) as i64;
            if pc / 10 != shown.get() / 10 || shown.get() < 0 {
                shown.set(pc);
                println!("{pc:>3}%  {at:>8.1} s  left {}", left.map_or("?".into(), |l| format!("{l:.0} s")));
            }
        }
        Event::Checking(_) => {}
        Event::Done(r) => {
            println!("{} {:.3} s, {} of {} frames, {} joins, bad {:?}, copied {:.1} s, {:.1} MB, took {:.1} s", if r.clean() { "OK" } else { "CHECK" },
                r.seconds, r.frames, r.expected_frames, r.joins, r.bad_joins, r.copied, r.bytes as f64 / 1e6, r.took);
            code.set(if r.clean() { 0 } else { 3 });
        }
        Event::Cancelled => println!("cancelled"),
        Event::Failed(e) => eprintln!("failed: {e}"),
    };
    let stop = AtomicBool::new(false);
    if verb == "short" {
        shorts::export(&t, &caps, &takes[0], pos, &out, &stop, &send)
    } else {
        engine::join(&t, &caps, &takes, &p, &out, &stop, &send)
    }
    Ok(code.get())
}
