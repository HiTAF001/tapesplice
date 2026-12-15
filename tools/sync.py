"""Distance between every white flash and the nearest beep, and the spacing of frames."""
import array, subprocess, sys

f = sys.argv[1]
def out(*a): return subprocess.run(a, capture_output=True).stdout
pts = [float(x) for x in out('ffprobe', '-v', 'error', '-select_streams', 'v', '-show_entries', 'frame=best_effort_timestamp_time', '-of', 'csv=p=0', f).decode().replace(',', '').split()]
raw = out('ffmpeg', '-nostdin', '-v', 'error', '-i', f, '-map', '0:v', '-vf', 'crop=iw/8:ih/8,scale=1:1,format=gray', '-fps_mode', 'passthrough', '-f', 'rawvideo', '-')
flash = [pts[i] for i in range(1, min(len(raw), len(pts))) if raw[i] > 150 and raw[i - 1] <= 150]
pcm = array.array('h', out('ffmpeg', '-nostdin', '-v', 'error', '-i', f, '-map', '0:a', '-ac', '1', '-ar', '48000', '-af', 'aresample=async=1:first_pts=0', '-f', 's16le', '-'))
beep, quiet = [], 48000
for i, x in enumerate(pcm):
    if abs(x) > 3000:
        if quiet > 4800: beep.append(i / 48000)
        quiet = 0
    else: quiet += 1
d = [min((abs(b - t) for b in beep), default=9) for t in flash]
gaps = sorted({round((b - a) * 1e6) for a, b in zip(pts, pts[1:])})
far = [x for x in d if x > 0.06]
# clips without sound leave a few flashes unanswered
print(f'{len(pts)} frames, {len(flash)} flashes, worst {max(d, default=9) * 1000:.0f} ms, {len(far)} off, spacing {gaps[:3]} us')
sys.exit(0 if len(far) <= 5 and len(d) > 3 and gaps[-1] - gaps[0] <= 2 and len(pts) == len(raw) else 1)
