# PRD & Dokumen Desain — Macstats

**Tanggal:** 2027-01-01  
**Status:** Siap ditinjau & disetujui user (Builder Check selesai)  
**Target:** macOS Apple Silicon (utama: **Apple M3**, `arm64`)  
**Bahasa Implementasi:** 100% Pure Rust + Native macOS AppKit / CoreGraphics  
**Skala Proyek:** Proyek penuh (aplikasi desktop menu bar macOS dari nol)

> **Catatan Konvensi:** Keputusan yang eksplisit diminta/dipilih user ditandai sebagai keputusan produk atau **`[Dipilih user]`**. Default dan asumsi teknis yang kami isi agar dokumen siap direncanakan ditandai dengan **`[Keputusan kami]`** agar dapat ditinjau atau dikoreksi user.

---

## 1. Ringkasan Produk & Tujuan (Intent & Why)

**Macstats** adalah aplikasi monitor hardware native macOS yang berjalan di menu bar, terinspirasi dari **Stats** (`https://mac-stats.com/`).

### Mengapa Dibangun
User menginginkan alat pemantau hardware MacBook yang:
1. **Sangat ringan** — ditulis **100% dalam Rust** dengan jejak memori dan CPU seminimal mungkin untuk berjalan terus-menerus di background.
2. **Fokus pada kebutuhan inti** — hanya memantau **5 modul hardware** yang benar-benar dipakai (**CPU, GPU, RAM, Disk, dan Baterai**), tanpa modul tambahan yang membebani aplikasi.
3. **Dapat dikustomisasi** — tata letak menu bar, gaya tampilan, threshold peringatan, serta interval pembaruan dapat diatur sesuai keinginan user, baik lewat GUI maupun file konfigurasi teks.

### Target Perangkat & Pengguna
- **Perangkat utama:** MacBook **Apple M3** (`arm64`), diuji pada **macOS 27.3.1** (baseline kompatibilitas `[Keputusan kami]`: **`macOS 14.0+` Sonoma**).
- **Hak akses:** Berjalan penuh di *user-space* **tanpa `sudo`/root**.
- **Pengguna utama:** Pemilik MacBook Apple Silicon yang ingin memantau kesehatan dan beban hardware secara instan dari menu bar tanpa membuka Activity Monitor atau menginstal aplikasi monitor yang berat.

---

## 2. Goals, Non-Goals, & Anti-Goals

### Goals
- Memantau **5 modul hardware secara real-time**: **CPU, GPU, RAM, Disk, dan Baterai**.
- Konsumsi sumber daya sangat rendah:
  - Target **RAM idle ≤ 20–25 MB** (idealnya 10–20 MB dalam 1 proses tunggal tanpa helper process).
  - Target **CPU idle < 1.5%** saat popover tertutup (5 modul aktif, interval refresh 2 detik).
- Menyediakan **widget ringkas di menu bar + panel popover bergrafik real-time** saat diklik.
- Menyediakan **panel Settings native di dalam aplikasi** yang tersinkronisasi dua arah dengan **`~/.config/macstats/config.toml`** (mendukung edit manual & auto-reload).
- **`[Dipilih user]`** Tampilan UI **sangat modern, minimalis, dan simpel** (gaya macOS Control Center / utilitas native modern: *vibrancy* bersih, hierarki tipografi tajam, *whitespace* lega, tanpa elemen visual ramai).
- Seluruh metrik diambil dari API *user-space* macOS **tanpa `sudo`**.

### Non-Goals (di luar cakupan v1)
- Modul tambahan di luar 5 modul inti: Network, Bluetooth (baterai AirPods/aksesori), Clock/zona waktu, kontrol kecepatan kipas / *SMC write*, maupun S.M.A.R.T. drive eksternal.
- Prioritas dukungan **Intel Mac (`x86_64`)** dan platform lintas OS (Windows/Linux).
- Distribusi melalui **Mac App Store** atau mode **App Sandbox**. Versi v1 berbentuk bundel lokal `.app` non-sandboxed agar akses `IOReport`, `IOKit`, dan `IOHID` tidak diblokir kebijakan sandbox.

### Anti-Goals (kondisi yang dianggap gagal meski secara teknis berjalan)
- Konsumsi RAM tinggi (> 50 MB saat idle) atau terjadi lonjakan CPU / *wake-up* berlebih saat popover sedang tertutup.
- Membutuhkan `sudo`, password admin, atau *privileged helper daemon* agar metrik inti berfungsi.
- Tampilan terasa asing di macOS (tidak mengikuti Dark/Light mode, teks/grafik pecah di layar Retina, atau terasa lag saat diklik).
- UI terlihat kaku/jadul seperti form AppKit klasik yang padat kotak/border, terlalu banyak label berulang, atau penuh garis tabel yang berantakan.
- Pengaturan hilang saat aplikasi di-restart, atau aplikasi *crash/panic* ketika `config.toml` tidak valid maupun saat sensor opsional tidak tersedia.

---

## 3. Batasan Teknis (Constraints)

- **100% Pure Rust** dengan binding native macOS (`objc2`, `objc2-app-kit`, `objc2-foundation`, `objc2-core-graphics`).
- **`[Keputusan kami]`** `MACOSX_DEPLOYMENT_TARGET = 14.0` menggunakan API AppKit standar (`NSStatusItem`, `NSPopover`, `NSVisualEffectView`), diverifikasi langsung pada mesin target **Apple M3 / macOS 27.3.1**.
- Harus dapat dikompilasi menggunakan **`cargo` + Apple Command Line Tools** (`/Library/Developer/CommandLineTools`) tanpa memerlukan Xcode IDE penuh.
- Sensor yang menggunakan private/semi-public Apple API (`IOReport`, `IOHID`) wajib menerapkan ***graceful fallback***: jika gagal dibaca atau format berubah pada versi macOS tertentu, tampilkan `N/A` dan log peringatan tanpa pernah *panic/crash*.
- **`[Keputusan kami]`** Packaging lokal berupa bundel `Macstats.app` dengan `LSUIElement = true` di `Info.plist`, sehingga berjalan murni sebagai *menu bar agent* tanpa ikon di Dock maupun App Switcher.
- Tidak bergantung pada runtime web/JavaScript (`WKWebView`, Electron) atau server HTTP lokal.

---

## 4. Pendekatan Arsitektur yang Dipertimbangkan (Approaches)

### Pendekatan A — 100% Pure Rust + Native macOS AppKit (`objc2-app-kit` & CoreGraphics) — `[Dipilih user]`
- **Cara kerja:** Satu proses tunggal Rust yang langsung mengelola `NSStatusItem`, `NSPopover`, dan `NSWindow` Settings menggunakan widget native AppKit, serta menggambar grafik mini/sparkline dan grafik popover langsung dengan CoreGraphics.
- **Kelebihan:** Paling ringan (~10–20 MB RAM idle, single process), start instan, tampilan 100% native macOS (Dark/Light mode, vibrancy, Retina scaling).
- **Trade-off:** Kode antarmuka AppKit di Rust lebih *verbose* dibanding framework deklaratif, namun tetap sangat terkendali untuk skala 5 modul + 1 panel Settings terstruktur.
- **Alasan dipilih:** Paling selaras dengan tujuan utama user (*"dibuat dengan Rust agar sangat ringan"*).

### Pendekatan B — Pure Rust + Menu Bar Native (`objc2`) + Popover Rust GUI (`egui` / `GPUI`) — `[Tidak dipilih]`
- **Cara kerja:** Menu bar tetap menggunakan `NSStatusItem` agar hemat saat idle, sementara popover grafik dan Settings digambar oleh framework GUI Rust.
- **Trade-off:** Ergonomi penulisan UI/grafik lebih nyaman di Rust, tetapi jejak RAM lebih besar (~25–60 MB saat konteks rendering aktif), tampilan bukan kontrol native macOS, ukuran binary lebih besar, dan waktu kompilasi lebih lama.

### Pendekatan C — Hybrid: Rust Core Engine + Shell UI SwiftUI — `[Tidak dipilih]`
- **Cara kerja:** Seluruh pengumpul metrik Apple M3, ring buffer, dan konfigurasi ditulis di Rust; lapisan menu bar, popover, dan Settings ditulis dengan SwiftUI tipis melalui FFI.
- **Trade-off:** Pemolesan UI native paling cepat, tetapi tidak 100% Rust (harus memelihara dua bahasa, batas FFI, dan pipeline build Rust + Swift).

### Tauri / WebView — `[Dieliminasi]`
- Di macOS, `WKWebView` menjalankan beberapa helper process sekaligus (app, content, GPU, networking) dengan konsumsi RAM idle ~80–150+ MB. Langsung bertentangan dengan target *"sangat ringan"* dan anti-goal proyek.

---

## 5. Spesifikasi Produk & UX

### 5.0 Prinsip Visual & Estetika UI — `[Dipilih user]`
- **Gaya:** Sangat modern, bersih, dan simpel (terinspirasi macOS Control Center & utilitas native modern).
- **Surface & Kartu:** Popover memakai *vibrancy* (`NSVisualEffectView`), sudut membulat (`cornerRadius` 12–14 pt), dan pengelompokan metrik di dalam *subtle translucent rounded cards* (`cornerRadius` 8–10 pt) dengan *hairline border* tipis — tanpa kotak solid yang berat.
- **Tipografi & Hierarki:** `SF Pro` untuk label + angka hero besar tegas dengan *tabular digits* (`monospacedDigit`); label sekunder memakai warna teks sekunder/tersier macOS agar mata langsung menangkap angka inti.
- **Grafik Minimalis:** Grafik garis halus anti-aliased dengan *soft vertical gradient fill* di bawah kurva, maksimal 1–2 garis grid ultra-halus, tanpa sumbu/frame tebal yang ramai.
- **Kontrol Modern:** Tab switcher bergaya *pill/segmented* ringkas; panel Settings bergaya System Settings macOS modern (*inset rounded groups*, `NSSwitch` modern — bukan checkbox klasik, spasi lega).
- **Menu Bar Bersih:** Tanpa kotak/border mengelilingi segmen, *mini bar* berujung membulat (*rounded cap*), spasi antar segmen seimbang, dan nol *jitter* lebar.

### 5.1 Menu Bar (Always-On Surface)
- **`[Dipilih user]`** **Satu container `NSStatusItem` terpadu** yang merender segmen-segmen modul aktif dari kiri ke kanan (100% mengikuti urutan di Settings/`config.toml`, mencegah ikon aplikasi lain menyelip di tengah, lebih hemat lebar di layar MacBook M3 ber-notch, dengan *hit-testing* per segmen agar klik kiri pada segmen langsung membuka tab modul tersebut di popover; tidak mendukung Cmd+drag per modul secara terpisah).
- Sketsa tampilan menu bar:
  ```text
  [CPU 24% ▂▄▃] [GPU 12%] [RAM 68%] [SSD 42%] [⚡87%]
  ```
- **Gaya widget per modul (`widget_style`):**
  - `Label` — angka/teks ringkas saja (mis. `CPU 24%` atau `24%`).
  - `MiniBar` — indikator bar vertikal/horizontal mini + opsi angka.
  - `Sparkline` — grafik garis/batang mini riwayat terbaru.
  - `Combined` — kombinasi angka dan bar/sparkline mini.
- **`[Keputusan kami]` Jika seluruh 5 modul dimatikan (0 aktif):** aplikasi menampilkan **ikon fallback kecil Macstats** di menu bar agar user tidak terkunci tanpa akses ke Settings dan Quit (`LSUIElement = true` menyembunyikan ikon Dock).
- **Pewarnaan:** Default **monokrom adaptif macOS** (mengikuti tema Light/Dark menu bar otomatis). Tersedia opsi pewarnaan otomatis berdasarkan threshold **Warning** (kuning/oranye) dan **Critical** (merah).
- **`[Keputusan kami]` Aturan & polaritas threshold per modul:**
  - **CPU & GPU:** semakin tinggi semakin buruk (`Warning ≤ Critical`, default `70%` / `90%`).
  - **RAM:** default mengevaluasi `used %` (`Warning ≤ Critical`, default `75%` / `90%`), dengan opsi mengikuti status `Memory Pressure` macOS (`Warning` / `Critical`).
  - **Disk:** selalu mengevaluasi **persentase kapasitas volume terpakai** (`Warning ≤ Critical`, default `80%` / `90%`), terlepas dari format tampilan menu bar (`%`, `Free GB`, atau `R/W`).
  - **Baterai:** polaritas terbalik (`Warning ≥ Critical`, default `20%` / `10%`), dan pewarnaan peringatan otomatis **dinonaktifkan saat `Charging` / `AC Power`**.
- **`[Keputusan kami]` Cakupan toggle info opsional (suhu / Watt):** mengatur visibilitas baris tersebut di dalam **popover** (default aktif), serta opsi menambahkan sufiks ringkas suhu/Watt di **menu bar** untuk CPU/GPU/Baterai (default nonaktif agar menu bar tetap ringkas).
- **Kualitas rendering & efisiensi:**
  - Rendering Retina (`2x` backing scale) melalui CoreGraphics; menggunakan font angka monospace/tabular agar lebar item tidak *jitter* saat nilai berubah.
  - *Dirty checking*: status item hanya di-redraw ketika string/nilai yang tampil atau warna threshold benar-benar berubah.
- **Interaksi klik:**
  - Klik kiri pada item modul membuka popover detail langsung pada tab modul tersebut.
  - **`[Keputusan kami]`** Klik kanan membuka `NSMenu` ringkas berisi pintasan `Settings...`, `Buka config.toml`, `Muat Ulang Config`, dan `Quit Macstats`.

### 5.2 Popover Detail Real-Time
- Menggunakan `NSPopover` native macOS dengan latar `NSVisualEffectView` (*vibrancy*) dan perilaku *transient* (otomatis tertutup saat user mengklik di luar popover).
- **`[Keputusan kami]`** Menggunakan **satu instance popover terpadu** dengan *tab switcher* untuk seluruh modul yang sedang aktif. Mengklik item `CPU` langsung membuka tab `CPU`, dan user bisa berpindah ke tab `GPU`, `RAM`, `Disk`, atau `Baterai` tanpa menutup popover.
- Sketsa tampilan popover (contoh tab `CPU`):
  ```text
  ┌─────────────────────────────────────────┐
  │ [CPU]  GPU   RAM   Disk   Baterai  ⚙ ⏻ │
  ├─────────────────────────────────────────┤
  │ CPU Usage                    24.3%      │
  │ ▁▁▂▃▂▄▆▅▃▂▁▂▃▃▄▃▂▁▁▂▃▂   (60 sampel)   │
  │                                         │
  │ User: 16.1%   Sys: 8.2%   Idle: 75.7%   │
  │ P-Cores: 31%              E-Cores: 14%  │
  │ Temp: 52°C                Power: 4.8 W  │
  │                                         │
  │ Top Processes (user-owned)              │
  │ 1. rustc                     12.4%      │
  │ 2. Safari                     6.1%      │
  │ 3. Code                       3.2%      │
  │ 4. Terminal                   1.8%      │
  │ 5. Finder                     1.1%      │
  └─────────────────────────────────────────┘
  ```
- **Lazy polling:** Data berat khusus tampilan detail (seperti **Top 5 Processes** via `libproc`) **hanya di-poll ketika popover sedang terbuka** dan langsung dihentikan saat popover ditutup.

### 5.3 Spesifikasi 5 Modul Hardware (Apple M3, Tanpa `sudo`)

| Modul | Tampilan Menu Bar | Detail Popover | Sumber Data User-Space (macOS) |
| :--- | :--- | :--- | :--- |
| **CPU** | Total `%` | Total `%`, rincian User / System / Idle, pemisahan **P-Cores vs E-Cores** (& frekuensi bila tersedia), grafik riwayat 60 sampel, suhu rata-rata CPU (`N/A` jika gagal), daya CPU dalam Watt (`N/A` jika gagal), **`[Dipilih user]` Top 5 Processes milik user sendiri** berdasarkan CPU `%` via `libproc` murni (tanpa spawn `/bin/ps`; proses sistem/root seperti `WindowServer`/`kernel_task` tidak disertakan karena batas izin macOS tanpa `sudo`) | Mach `host_processor_info`, `sysctl`, `IOReport`, `IOHIDEventSystem`, `libproc` |
| **GPU** | GPU `%` | GPU `%`, frekuensi (`MHz`), daya GPU (Watt), suhu GPU (`N/A` jika gagal), grafik riwayat 60 sampel | `IOKit` (`IOAccelerator` / `AGXAccelerator` → `PerformanceStatistics`) + `IOReport` (dan `IOHIDEventSystem` bila tersedia) |
| **RAM** | `%` atau `GB terpakai/total` *(configurable)* | Terpakai / total, **Memory Pressure** (`Normal` / `Warning` / `Critical`), rincian `App` / `Wired` / `Compressed` / `Cached`, `Swap used`, grafik riwayat 60 sampel, **`[Dipilih user]` Top 5 Processes milik user sendiri** berdasarkan memori via `libproc` murni (tanpa spawn `/bin/ps`; proses sistem/root tidak disertakan) | Mach `host_statistics64`, `sysctl`, `libproc` |
| **Disk** | `% terpakai`, `Free GB`, atau kecepatan `R/W` *(configurable)* | Volume utama (`/` APFS): terpakai / tersedia / total + progress bar (memperhitungkan *available capacity* ala macOS), kecepatan **Read & Write** real-time (`MB/s`), grafik riwayat *dual-line* 60 sampel | `statvfs` / `NSURLVolumeAvailableCapacityForImportantUsageKey` + `IOKit` (`IOBlockStorageDriver` → `Statistics`) |
| **Baterai** | `%` + indikator charging (`⚡`/ikon) | `%`, status (`Charging` / `Discharging` / `AC Power`), estimasi waktu tersisa, daya real-time (Watt, Voltage, mA), **Battery Health (`%`)**, **Cycle Count**, suhu baterai (`°C`), grafik riwayat 60 sampel | `IOKit` (`AppleSmartBattery` + `IOPowerSources`) |

### 5.4 Kustomisasi & Panel Settings (GUI + `config.toml`)
- **Lokasi file konfigurasi:** `~/.config/macstats/config.toml`.
  - Otomatis dibuat dengan nilai default yang terdokumentasi saat aplikasi dijalankan pertama kali.
  - Penulisan dari UI menggunakan ***atomic write*** (tulis ke file sementara lalu `rename`) agar tidak merusak konfigurasi bila terjadi gangguan.
- **`[Keputusan kami]` Panel Settings** berupa **`NSWindow` kompak terpisah** (~480×420 pt), dibuka lewat tombol `⚙` di header popover atau klik kanan menu bar, dengan 2 tab:
  - **Tab `General`:**
    - Interval refresh global (default: **`2s`** saat popover tertutup; **`1s`** saat popover terbuka).
    - Toggle **Launch at Login**.
    - Mode tema/warna (Adaptif monokrom vs Pewarnaan threshold).
    - Tombol **Buka `config.toml`** (membuka di editor default macOS).
    - Tombol **Reset Default** (dengan dialog konfirmasi).
  - **Tab `Modules`:**
    - Toggle ON/OFF masing-masing dari 5 modul.
    - Atur urutan tampilan modul di menu bar (dan urutan tab popover).
    - Pengaturan per modul: `widget_style` (`Label`, `MiniBar`, `Sparkline`, `Combined`), format nilai ringkas (untuk RAM/Disk), opsi override refresh interval per modul, threshold **Warning** & **Critical**, serta toggle info opsional (suhu / Watt).
- **`[Keputusan kami]` Penjadwalan refresh & ring buffer:**
  - Scheduler menggunakan *next-due deadline* per modul (hanya bangun saat modul paling awal jatuh tempo).
  - Saat popover terbuka, **hanya tab modul yang sedang aktif** dipercepat menjadi `min(interval_modul, popover_interval)` (default `1s`); modul lain tetap mengikuti interval masing-masing agar hemat daya dan grafik latar konsisten.
  - Ring buffer menyimpan **60 sampel beserta timestamp** per modul; sumbu waktu grafik menampilkan rentang aktual secara dinamis (mis. `~2m` pada interval `2s`, `~1m` pada interval `1s`).
- **`[Keputusan kami]` Lifecycle jendela Settings:** `NSWindow` Settings dibuat secara *lazy* saat pertama dibuka dan dilepas memorinya saat ditutup agar RSS saat idle tetap ramping.
- **Sinkronisasi dua arah:**
  - Perubahan lewat panel Settings langsung diterapkan secara real-time ke menu bar/popover dan disimpan ke `config.toml`.
  - Edit manual pada `config.toml` terdeteksi otomatis dan langsung di-reload. Jika file TOML gagal di-parse atau berisi nilai tidak valid, aplikasi **mempertahankan konfigurasi valid terakhir**, mencatat error, dan menampilkan indikator peringatan ringan tanpa crash.

---

## 6. Arsitektur Internal & Concurrency

Struktur modul internal dipisahkan secara tegas agar mudah diuji dan tetap ramping:

```text
src/
├── collectors/   # Trait MetricCollector + cpu, gpu, ram, disk, battery + ring buffer
├── config/       # Struct Config (serde + toml), validasi, atomic save, config watcher
├── runtime/      # Scheduler background polling, lazy popover flag, snapshot channel
└── ui/           # NSStatusItem manager, CoreGraphics renderer, NSPopover, NSWindow Settings
```

- **`collectors`:**
  - Setiap modul mengimplementasikan trait `MetricCollector` yang independen sehingga kegagalan satu sensor tidak memengaruhi modul lain.
  - Riwayat grafik disimpan dalam **fixed-capacity ring buffer** (`N = 60` sampel default) untuk menghindari alokasi heap berulang.
  - Modul `cpu`, `ram`, `disk`, dan `gpu` menyimpan state sebelumnya untuk perhitungan *delta* yang akurat.
- **`config`:**
  - Struct `Config` dengan `serde` + `toml`, validasi batas aman (mis. interval minimal agar tidak menghabiskan CPU, dan polaritas threshold per modul: `Warning ≤ Critical` untuk CPU/GPU/RAM/Disk, serta `Warning ≥ Critical` untuk Baterai).
  - *Atomic write* dan *lightweight file watcher* yang hanya memicu reload saat file `config.toml` berubah.
- **`runtime`:**
  - Seluruh *polling* syscall/`IOKit`/`IOReport` berjalan di **background thread** (tidak pernah memblokir main thread macOS).
  - Mengirim snapshot data *immutable* ke main thread melalui GCD (`dispatch_async` ke main queue) untuk memperbarui tampilan.
  - Mendukung dua ritme: ritme idle (ringan, default `2s`, tanpa `libproc` top processes) dan ritme aktif saat popover terbuka (default `1s`, termasuk top processes).
- **`ui`:**
  - Mengelola lifecycle `NSApplication`, **satu container `NSStatusItem` terpadu dengan *hit-testing* segmen per modul aktif**, `NSPopover` terpadu, `NSWindow` Settings, dan rendering CoreGraphics untuk widget menu bar maupun grafik popover.

---

## 7. Keputusan yang Diserahkan ke Builder (What's Left to the Builder)

Hal-hal berikut sengaja diserahkan kepada engineer pelaksana untuk dipilih secara pragmatis saat implementasi:
- Pemilihan crate pendukung di luar keluarga `objc2` (mis. versi `serde`/`toml`, implementasi watcher file config ringan, serta apakah akses `IOKit`/`CoreFoundation`/`IOReport` memakai crate helper atau minimal `extern "C"` FFI langsung).
- Detail piksel layout, spasi, tipografi (`SF Pro` & `SF Mono` / *tabular digits*), serta palet warna eksak yang selaras dengan macOS HIG.
- Skema field TOML final yang ergonomis dan bersih (selama mencakup seluruh opsi pada Bagian 5.4 dan terdokumentasi di file default).
- Mekanisme Launch at Login native macOS yang paling andal untuk aplikasi `.app` lokal non-sandboxed (`SMAppService` vs `LaunchAgents` plist).
- Skrip packaging `Macstats.app` (`Info.plist`, ikon `.icns` sederhana, dan ad-hoc code signing lokal bila diperlukan).
- Strategi pengujian: unit test untuk parsing/validasi `config.toml`, ring buffer, dan kalkulasi delta metrik; serta uji integrasi/smoke test langsung pada Apple M3 (termasuk pengukuran RAM/CPU aktual).

---

## 8. Kriteria Keberhasilan (Acceptance Criteria)

1. **Berjalan tanpa `sudo` di Apple M3:** Aplikasi dapat dikompilasi dengan `cargo` + Command Line Tools, dijalankan sebagai `Macstats.app`, dan menampilkan ke-5 modul (CPU, GPU, RAM, Disk, Baterai) secara real-time di menu bar maupun popover.
2. **Sangat ringan:** Dengan 5 modul aktif, interval refresh 2 detik, dan popover tertutup:
   - **`[Keputusan kami]` Cold idle** (setelah startup ±1 menit sebelum popover/Settings dibuka): **RAM RSS ≤ 25 MB** (target ideal **10–20 MB**) dan **CPU rata-rata < 1.5%**.
   - **`[Keputusan kami]` Steady-state** (setelah membuka lalu menutup popover dan Settings): **RAM RSS ≤ 35 MB** dan kembali ke **CPU rata-rata < 1.5%**.
3. **Kustomisasi dua arah berfungsi:** Mengubah urutan, toggle modul, `widget_style`, interval refresh, atau threshold lewat panel Settings langsung terlihat dan tersimpan ke `~/.config/macstats/config.toml`; mengedit file tersebut secara manual langsung di-reload; pengaturan tetap utuh setelah aplikasi di-restart.
4. **Tangguh & *graceful fallback*:** File `config.toml` yang rusak/tidak valid tidak membuat aplikasi crash (config aktif tetap dipertahankan); sensor opsional (mis. suhu atau daya dari `IOHID`/`IOReport`) yang gagal dibaca tampil bersih sebagai `N/A` tanpa *panic*.
5. **Pengalaman native macOS:** Tampilan tajam di layar Retina, otomatis beradaptasi dengan Light/Dark mode, tidak muncul di Dock (`LSUIElement`), dan popover tertutup otomatis saat klik di luar.
