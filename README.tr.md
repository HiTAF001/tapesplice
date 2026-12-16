# Tapesplice

[English](README.md)

## Ne yapar

Tapesplice, farklı kameralardan gelen videoları tek bir MP4 dosyasında birleştirir. Zaten uyumlu olan klipler yeniden kodlanmadan kopyalanır; yalnızca uyumsuz olanlar dönüştürülür. Toplam süresi en uzun olan biçim hedef seçilir. Dilerseniz başka bir klibi referans olarak seçebilirsiniz.

## Kliplerinize ne olur

| Klip özelliği | Tapesplice'ın yaptığı |
|---------------|---------------------|
| Farklı çözünürlük | Hedef çözünürlüğe ölçekler |
| Dikey ve yatay | Hedef yönle eşleşmesi için siyah bantlar ekler |
| Döndürme işaretleri | Dönüştürme sırasında döndürmeyi uygular |
| Kare hızı 30, 60, 120, 59.94 | Hedef kare hızına dönüştürür |
| HDR HLG, PQ | Hedefe bağlı olarak SDR'ye dönüştürür ya da HDR'yi korur |
| H.264, HEVC, VP9, ProRes girdi | Gerekirse kodunu çözüp yeniden kodlar |
| Ses yok veya farklı | Sessizlik ekler ya da sesi hedef biçime dönüştürür |

## Kurulum

`Tapesplice.exe` dosyasını [Sürümler](https://github.com/HiTAF001/tapesplice/releases/latest) sayfasından indirip açın; kurulum programı yoktur. Dosya imzalı olmadığı için Windows bilinmeyen yayımcı uyarısı verebilir.

FFmpeg'i ayrı bir program olarak kurun. Tapesplice, FFmpeg'i pakete dahil etmez.

```
winget install Gyan.FFmpeg
```

Kodlayıcılar şu sırayla denenir: NVENC, Quick Sync, AMF, sonra x264 veya x265. Yalnızca NVENC gerçek donanımda test edilmiştir. HDR dönüşümü Vulkan çalıştığında libplacebo, çalışmadığında zscale kullanır.

## Komut satırı

```
tapesplice plan CLIP...
tapesplice join -o OUT.mp4 CLIP...
tapesplice short -o OUT.mp4 --pos 0.5 CLIP
```

PowerShell'de komutun sonuna `| Out-Host` ekleyin; böylece terminal işin bitmesini bekler.

`video.mp4@12.5-40` biçimiyle bir klibi kırpabilirsiniz.

Seçenekler:
- `--everywhere` her şeyi H.264 SDR olarak, en fazla 60 fps olacak şekilde yeniden kodlar
- `--steady` kare aralığı düzensiz klipleri de yeniden kodlar
- `--match N` referans klibi indekse göre seçer
- `--overwrite` var olan çıktı dosyasının üzerine yazar

## Sınırlar ve ayrıntılar

Parçalar dönüştürüldüyse, HEVC çıktı hev1 etiketini taşır. VLC, mpv ve FFmpeg tabanlı oynatıcılar bunu çalıştırır. Apple cihazları ve QuickTime bunu reddedebilir. Onun için "Her yerde açılsın" seçeneğini kullanın.

Dolby Vision üst verisi korunmaz. HDR görüntünün kendisi (HLG veya PQ) korunur.

Videonun ortasından bir bölüm kesmek henüz mümkün değil.

Özgün dosyalar hiçbir zaman değiştirilmez.

Büyük geçici dosyalar oluşturulmaz. Parçalar tek bir muxer'a aktarılır (pipe). Sonuç .part olarak yazılır ve işlem bitince yeniden adlandırılır. Sonrasında kare sayısı ve her birleştirme noktasının çevresi denetlenir.

Kopyalanan tüm klipler sabit aralıklıysa sabit kare aralığı korunur. Düzensiz aralıklı klipler, "steady" açılmadıkça kendi zamanlamalarını korur.

Baştan ve sondan kırpma yapılır. Tam kare grupları (GOP) kopyalanır, yalnızca bozuk uçlar yeniden kodlanır.

Tek bir klibin dikey 9:16 dışa aktarımı (1080x1920 H.264) desteklenir.

## Derleme ve test

Release ikilisini derleyin:

```
cargo build --release
```

Birim testlerini çalıştırın:

```
cargo test
```

Bütünleşik öztesti çalıştırın:

```
tools/selftest.sh TAPESPLICE_EXE WORK_DIR
```

Öztest, sorunlu klipler oluşturur ve kare sayısını ve ses eşzamanlılığını ölçer.

## Kod imzalama politikası (Code signing policy)

Sürümler henüz imzalı değil. SignPath Foundation başvurusu hazırlanıyor. Kabul edilirse ücretsiz kod imzalama hizmetini [SignPath.io](https://about.signpath.io/), sertifikayı [SignPath Foundation](https://signpath.org/) sağlayacak.

- Geliştiren, inceleyen ve onaylayan: [HiTAF001](https://github.com/HiTAF001)
- Sürümler, bu depodaki kaynak koddan GitHub Actions ile derlenir. Her imza elle onaylanır.
- Başkalarından gelen değişiklikler birleştirilmeden önce incelenir.

Gizlilik: Bu program başka hiçbir sisteme bilgi göndermez. Videolar FFmpeg ile kendi bilgisayarınızda işlenir. Sakladığı tek şey, `%APPDATA%\tapesplice` klasöründeki küçük ayar dosyasıdır (dil ve FFmpeg klasörü).

Programı kaldırmak için `Tapesplice.exe` dosyasını ve bu klasörü silin.

## Lisans

MIT. FFmpeg kendi lisansına sahiptir ve bu programın parçası değildir.