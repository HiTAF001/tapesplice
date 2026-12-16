# Tapesplice

[Türkçe](README.tr.md)

## What it does

Tapesplice joins videos from different cameras into one MP4. Clips that already match are copied without re-encoding; only the others are converted. The format that covers the most footage becomes the target. You can choose another clip as the reference.

## What happens to your clips

| Clip property | What Tapesplice does |
|---------------|------------------|
| Different resolution | Scales to target resolution |
| Portrait and landscape | Adds black bars to match target orientation |
| Rotation flags | Applies rotation during conversion |
| Frame rate 30, 60, 120, 59.94 | Converts to target frame rate |
| HDR HLG, PQ | Converts to SDR or keeps HDR depending on target |
| H.264, HEVC, VP9, ProRes input | Decodes and re-encodes if needed |
| Missing or different sound | Adds silence, or converts the sound to the target format |

## Install

Download `Tapesplice.exe` from [Releases](https://github.com/HiTAF001/tapesplice/releases/latest) and start it; there is no installer. The file is not signed, so Windows may warn about an unknown publisher.

Install FFmpeg as a separate program. Tapesplice does not bundle FFmpeg.

```
winget install Gyan.FFmpeg
```

Encoders are tried in order: NVENC, Quick Sync, AMF, then x264 or x265. Only NVENC has been tested on real hardware. HDR conversion uses libplacebo when Vulkan works, otherwise zscale.

## Command line

```
tapesplice plan CLIP...
tapesplice join -o OUT.mp4 CLIP...
tapesplice short -o OUT.mp4 --pos 0.5 CLIP
```

In PowerShell add `| Out-Host` at the end so the prompt waits for the result.

Trim a clip with `video.mp4@12.5-40`.

Options:
- `--everywhere` re-encodes everything to H.264 SDR at most 60 fps
- `--steady` also re-encodes clips with uneven frame spacing
- `--match N` chooses reference clip by index
- `--overwrite` replaces existing output file

## Limits and details

When pieces were converted, an HEVC result carries the hev1 tag. VLC, mpv and FFmpeg based players play it. Apple devices and QuickTime may refuse it. Use "Plays everywhere" for those.

Dolby Vision metadata is not kept. The HDR picture itself (HLG or PQ) is kept.

Cutting a part out of the middle is not possible yet.

Originals are never changed.

No large temporary files are created. Pieces are piped into one muxer. The result is written as .part and renamed when finished. Afterwards frame count and the surroundings of every join are checked.

Constant frame spacing is kept when all copied clips are steady. Clips with uneven spacing keep their own timing unless "steady" is switched on.

Trim start and end. Whole groups of pictures are copied, only the odd ends are re-encoded.

Vertical 9:16 export (1080x1920 H.264) of one clip is supported.

## Build and test

Build release binary:

```
cargo build --release
```

Run unit tests:

```
cargo test
```

Run integration self-test:

```
tools/selftest.sh TAPESPLICE_EXE WORK_DIR
```

The self-test needs bash, Python and FFmpeg. It makes awkward clips and measures frame count and sound sync.

## Code signing policy

Releases are not signed yet. The project is preparing an application to the SignPath Foundation. Once it is accepted: free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- Committers, reviewers and approvers: [HiTAF001](https://github.com/HiTAF001)
- Releases are built by GitHub Actions from the source code in this repository. Each signature is approved by hand.
- Changes from other people are reviewed before they are merged.

Privacy: this program will not transfer any information to other networked systems. Videos are processed on your own computer by FFmpeg. The only thing it stores is a small settings file (language and FFmpeg folder) in `%APPDATA%\tapesplice`.

To remove the program, delete `Tapesplice.exe` and that folder.

## Licence

MIT. FFmpeg has its own licence and is not part of this program.