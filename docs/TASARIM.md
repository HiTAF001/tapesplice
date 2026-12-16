# Tapesplice (geçici ad) – tasarım notları

Farklı kameralardan gelen videoları, mümkün olanı yeniden sıkıştırmadan tek dosyada birleştiren masaüstü uygulaması.
Rust + egui (eframe 0.31), MIT. FFmpeg ayrı program olarak çalışır, pakete gömülmez.

## Motor kararları (2026-12-16'da gerçek dosyalarda denendi)

- Hedef format: toplam süresi en uzun olan format grubu. Kullanıcı başka bir klibi "ölçü" seçebilir.
- Hedefe uyan klip kopyalanır, uymayan yeniden kodlanır. Emin olunamayan klip kopyalanmaz.
- Parçalar sırayla MPEG-TS olarak borudan tek bir ffmpeg'e akar, geçici dosya yazılmaz
  (`-output_ts_offset`, `-mpegts_flags +initial_discontinuity`, `-muxdelay 0 -muxpreload 0`).
- Parametre setleri farklıysa etiket `hev1`/`avc3` olmalı; `hvc1` akış içi setleri siler ve görüntü bozulur.
  Hepsi aynıysa `hvc1`/`avc1` (daha uyumlu).
- Sabit kare hızı: `setts` ile zaman damgaları kare ızgarasına oturtulur, `-video_track_timescale` = fps payı.
  Kare sayısı süre × fps ile tutmayan (VFR) klipte kopyalama zamanlaması korunur.
- HDR→SDR: libplacebo `bt.2446a`, `apply_dolbyvision=false`, `peak_detect=false`, `gamut_mode=perceptual`.
- Ses: AAC-LC ve aynı örnekleme/kanal ise kopya, değilse AAC'ye kodlama; sesi olmayan klibe sessizlik.
  Sınır dışına taşan ses paketleri `-bsf:a "noise=drop='...'"` ile atılır (denendi, çalışıyor).
- `pad=...:black` tam aralıklı (pc) videoda da doğru siyahı (0) veriyor.
- B-kareli kliplerde (x264/x265) kesim yalnız temiz anahtar karede kopyalanabilir; baş/son parçaları kodlanır.
- Yazma `.part` dosyasına yapılır, başarılı olunca adı değişir. Sonunda kare sayısı ve geçişler doğrulanır.

## Arayüz

"Kurgu masası": süreyle orantılı film şeritleri ve içlerinde gerçek kareler, nötr gri zemin, düz köşeler,
Bahnschrift (DIN) yazı tipi, tek vurgu rengi kırmızı yağlı kalem. İlerleme, şerit üzerinde yürüyen kırmızı çizgi.
Kart ızgarası, koyu/mor geçiş, yuvarlak köşe ve emoji yok.

İlk sürüm: sürükle bırak, sıralama, baş/son kırpma, dikey (9:16) Shorts çıktısı, Türkçe + İngilizce, Windows.
