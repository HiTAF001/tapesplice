# Task: write the egui window for Tapesplice

Rust 2021, eframe/egui **0.31.1** (glow), no new crates (rfd 0.15 and serde_json are available).
The engine is finished and tested. Do NOT change engine.rs, plan.rs, probe.rs, ff.rs, shorts.rs, cli.rs.
Create `src/gui.rs`, `src/i18n.rs`, `src/frames.rs`, and edit `src/main.rs` so that
`cli::VERBS.contains(first argument)` runs the CLI and anything else opens the window
(other arguments are video files to load at start). Read the existing sources first: plan.rs (Take, Options,
Plan, Item, Why, Mode), engine.rs (join, Event, Report, free_space), shorts.rs (export, window), probe.rs (Clip, probe), ff.rs (Tools, Caps).

## Who uses it
Anyone who filmed an event with a phone and an action camera and wants one file. First screen must be obvious without reading.

## Look: an editing bench, not an "AI app"
Forbidden: dark navy/purple theme, gradients, glow, drop shadows, rounded cards, pill buttons, emoji, icon grids, "hero" headings, exclamation marks.
- Light neutral grey table `#BDBFBA`; slightly darker well for the strip area `#A6A9A3`; ink `#191A18`; secondary ink `#50534D`;
  white tape `#F1F1EC`. One accent only: red grease pencil `#C4301C` (cut marks, playhead, main button). No other hue anywhere, also not green for success.
- All corner radii 0, 1 px ink hairlines, no window shadows. Buttons: flat tape-white with 1 px ink border, ink text; hover = ink background with white text.
- Font: load `C:\Windows\Fonts\bahnschrift.ttf` at run time as first proportional font (fallback: egui default; also append segoeui.ttf for glyphs). Sizes 13 body, 11 small, 20 for timecode. Numbers as timecode `m:ss.cc` / `h:mm:ss`.
- Text is left aligned, sentence case. Turkish must render correctly (ı ş ğ ç ö ü İ).

## Layout (default 1180x760, minimum 900x600)
1. Top line, 34 px: `tapesplice` in ink at the left; at the right plain text buttons: "Dosya ekle", "Ayarlar", language "TR / EN".
2. Monitor (rest of the height): left about 65 %: the frame at the playhead of the selected clip on ink background, letterboxed.
   Under it a scrub line across the clip's whole duration with two red cut marks (in/out) that can be dragged and a thin playhead; outside the cut the line is hatched.
   Keys: Left/Right one frame, Shift+Left/Right one second, I = cut-in here, O = cut-out here, Delete = take clip off the bench.
   Right about 35 %: the clip's sheet, written as plain label/value rows separated by hairlines: file, length, picture (3840 x 2160, 59.94), light (SDR / HDR), sound, size;
   then one sentence on what happens: "Olduğu gibi kopyalanır." or "Çevrilir: HDR → SDR, 120 → 59,94 fps." built from Item.why.
   Below: buttons "Başı buradan", "Sonu burada", "Kesimi geri al", "Dikey kısa video…", "Diğerleri buna uysun" (sets Options.reference; toggles).
3. The strip (height ~150): all clips as film lying in a row, width proportional to trimmed length (min 70 px, all must fit the width, else horizontal scroll),
   1.5 px gap with a red tick at every join. Each strip shows real frames side by side (src/frames.rs) and, above it, a white tape label with number, file name, length.
   Clips that are re-encoded carry a 5 px diagonal ink hatch band along the bottom edge; copied ones are plain. Small legend at the far right explains the hatch.
   Click selects (2 px ink frame), drag reorders with a red insertion mark. While joining, a vertical red line with the timecode travels over the strip at Event::Progress.at.
4. Bottom line, 56 px: one sentence, e.g. "8 video, 1:06:05 tek dosyada. 6'sı olduğu gibi kopyalanır, 2'si çevrilir. Yaklaşık 59,4 GB, diskte 112 GB boş."
   If space is short the sentence says so in red and the main button is disabled. At the right the red main button "Birleştir…" (asks for the output file with rfd, default name = first clip's folder + "birlesik.mp4").
   While running: "%37, 4 dk kaldı" and a "Durdur" button. Done: "Bitti, 1:06:05. Kare sayısı ve 7 geçiş kontrol edildi." with "Klasörde göster". If Report.clean() is false say which timecodes to look at. Failed: the message in red.
Empty state: only the sentence "Videoları buraya bırak" at 28 px left aligned in the well, under it "ya da" + button "Dosya seç". Dropping files or folders anywhere adds them; new clips are sorted by `clip.created` then file name only when the bench was empty, else appended. Unreadable files are listed in the bottom line.
Settings is an inline panel replacing the clip sheet (no modal): mode Keep / Everywhere (radio, one explaining line each), "Kare aralığı düzensiz olanları da çevir" (force_steady), FFmpeg folder with "Değiştir".
Vertical short: replaces the sheet too: the 9:16 window (shorts::window) is drawn over the monitor as a red frame, drag left/right to move it, uses the clip's cut marks; button "Dikey videoyu kaydet…" runs shorts::export.
FFmpeg missing: the well says so and offers "FFmpeg klasörünü göster" (rfd folder) and the copyable line `winget install Gyan.FFmpeg`.

## Threads
UI thread never blocks: probing, Caps::detect, plan's slow parts, frame grabbing, join and export run in std threads, results over mpsc, `ctx.request_repaint()` after each. Stop uses the AtomicBool. Closing the window while joining sets stop and waits at most 3 s.
`plan::plan` itself is fast; recompute it when takes or options change.
src/frames.rs: `ffmpeg -nostdin -v error -ss T -i FILE -frames:v 1 -vf scale=W:H:force_original_aspect_ratio=decrease:force_divisible_by=2,format=rgba -f rawvideo -` through ff::command. Put `-noaccurate_seek` before `-i` for strip thumbnails only. Display size is known from clip.display(), so compute exact W,H first and scale to exactly that.
HDR clips (clip.color.light != Sdr): when caps.placebo insert the conversion from engine::picture_filter with a Target{color: Color::sdr(), ten_bit:false,..} instead of the scale filter.
Two workers for thumbnails; one separate worker for the monitor that always takes only the newest request. Cache textures by (path, time in ms, height), drop the oldest beyond 400. Thumbnails: one per ~110 px of strip.

## Words
src/i18n.rs: `pub enum Lang {Tr, En}`, detection through GetUserDefaultUILanguage (primary id 0x1f = Turkish, else English), a function or macro giving both texts side by side so none can be forgotten. Decimal comma in Turkish. Choose plain words; no "muhteşem", no marketing. Settings (lang, ffmpeg folder) are saved as key=value in %APPDATA%\tapesplice\ayarlar.txt.

## Debug hooks (needed for automated screenshots)
Env `TAPESPLICE_LANG=tr|en`; env `TAPESPLICE_SHOT=path.png-less raw path`: after everything is loaded and 1.5 s idle, request ViewportCommand::Screenshot, write it as binary PPM (P6) to that path and exit. Env `TAPESPLICE_VIEW=settings|short` opens that panel with clip 1 selected.

## Accept
`source tools/env_windows_gnu.sh && cargo build` has no errors and no warnings; `cargo test` passes; add unit tests for timecode formatting, the summary sentence in both languages and reorder logic.
