#!/bin/bash
# End-to-end check: joins awkward clips and measures frame count, spacing and sound sync.
# usage: tools/selftest.sh path/to/tapesplice work_dir   (needs ffmpeg and python on PATH)
set -u
E=$1; W=$2; HERE=$(cd "$(dirname "$0")" && (pwd -W 2>/dev/null || pwd)); mkdir -p "$W"; cd "$W" || exit 1
FF="ffmpeg -nostdin -hide_banner -v error -y"
SDR="-color_range tv -color_primaries bt709 -color_trc bt709 -colorspace bt709"
make() { # name size rate seconds encoder-args: white flash and a beep every second
  local n=$1 size=$2 rate=$3 len=$4; shift 4; [ -f "$n" ] && return
  $FF -f lavfi -i "color=0x303030:s=$size:r=$rate,drawbox=c=white:t=fill:enable='lt(mod(t+0.0005\,1)\,0.1)'" \
      -f lavfi -i "aevalsrc='if(lt(mod(t\,1)\,0.1)\,0.6*sin(2*PI*1000*t)\,0)|if(lt(mod(t\,1)\,0.1)\,0.6*sin(2*PI*1000*t)\,0)':s=48000" -t "$len" "$@" "$n"; }
make bframes.mp4 1920x1080 30000/1001 12 -pix_fmt yuv420p -c:v libx264 -bf 3 -g 60 -x264-params open-gop=1 $SDR -c:a aac
make bframes2.mp4 1920x1080 30000/1001 9 -pix_fmt yuv420p -c:v libx264 -bf 2 -g 45 $SDR -c:a aac
make upright.mp4 720x1280 30 5 -pix_fmt yuv420p10le -c:v libx265 -x265-params log-level=error:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc -tag:v hvc1 -c:a aac
[ -f turned.mov ] || $FF -display_rotation 90 -i upright.mp4 -c copy turned.mov
make chat.mp4 480x848 30 7 -pix_fmt yuv420p -c:v libx264 -bf 0 -ar 44100 -ac 1 -c:a aac
make web.webm 1280x720 25 4 -pix_fmt yuv420p -c:v libvpx-vp9 -b:v 1M -c:a libopus
make camera.mp4 1920x1080 60 10 -pix_fmt yuv420p -c:v libx265 -x265-params log-level=error:bframes=0:keyint=60 $SDR -tag:v hvc1 -c:a aac
[ -f hidden.mp4 ] || $FF -ss 2.5 -i bframes.mp4 -c copy hidden.mp4
[ -f hidden2.mp4 ] || $FF -ss 2.4 -i camera.mp4 -c copy -tag:v hvc1 hidden2.mp4
[ -f mute.mp4 ] || $FF -i camera.mp4 -t 3 -an -c:v copy -tag:v hvc1 mute.mp4
bad=0
run() { local n=$1; shift; "$E" join --overwrite -o "out_$n.mp4" "$@" > "$n.log" 2>&1; local a=$?
  python -I "$HERE/sync.py" "out_$n.mp4" > "$n.sync"; local b=$?
  [ $a = 0 ] && [ $b = 0 ] && r=pass || { r=FAIL; bad=1; }
  printf '%-10s %s | %s | %s\n' "$n" "$r" "$(grep -E '^(OK|CHECK|failed)' "$n.log")" "$(cat "$n.sync")"; }
run mixed bframes.mp4 turned.mov chat.mp4 web.webm bframes2.mp4
run trim_b bframes.mp4@2.3-9.7 bframes2.mp4@0-6.4 bframes.mp4@5.3-12
run trim_nob camera.mp4@1.25-7.4 camera.mp4@0-3.35 camera.mp4
run hidden bframes2.mp4 hidden.mp4 bframes2.mp4
run hidden2 camera.mp4 hidden2.mp4 camera.mp4 hidden2.mp4@1.2-5
run mute mute.mp4 camera.mp4 mute.mp4
run to_hdr --match 2 camera.mp4 turned.mov
run turned turned.mov turned.mov@0.7-4.4
run anywhere --everywhere bframes.mp4 turned.mov chat.mp4
exit $bad
