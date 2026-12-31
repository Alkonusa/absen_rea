# Rencana Pengembangan Aplikasi Absensi Wajah + Lokasi (Rust)

Dokumen ini berisi rencana dari awal sampai akhir, status pekerjaan yang sudah
dikerjakan, dan yang belum. Diperbarui: 31 Desember 2026.

## 1. Tujuan & Keputusan Pengguna

Membangun ulang secara *clean-room* fitur inti aplikasi absensi (referensi:
`id.xenopati.ngabsen--128.xapk`, aplikasi **Ngabsen.id**), **hanya** untuk:

- Absen masuk / pulang.
- Verifikasi wajah.
- Verifikasi lokasi dengan anti-mock ketat.

Keputusan yang sudah disepakati:

| # | Keputusan | Pilihan |
|---|-----------|---------|
| 1 | Backend | Server Rust (buat sendiri) |
| 2 | Mode operasi | Wajib online saat absen |
| 3 | Enrollment wajah | Selfie pertama dikirim ke server → jadi template untuk verifikasi berikutnya |
| 4 | Anti-mock | Ketat: satu sinyal mock/root/emulator/hook/attestation gagal = tolak |
| 5 | Target platform pertama | Bebas (Android/iOS diprioritaskan; desktop untuk admin) |
| 6 | UI | Dioxus |
| 7 | Desktop | Cukup untuk admin monitoring |

Prinsip: tidak menyalin kode, aset, atau branding aplikasi asli. Fungsional
setara, implementasi sendiri.

## 2. Arsitektur Target

```
absen/ (Cargo workspace)
├── crates/core/          # logika murni: anti-mock, geofence, face verification
├── crates/server/        # REST API Axum + SQLite + auth + audit + static admin
├── apps/admin-web/       # Dashboard admin Dioxus (Rust → WASM)
└── apps/mobile/          # (BELUM) Aplikasi karyawan Dioxus (Android/iOS)
    ├── platform/android  # (BELUM) bridge Kotlin: kamera, lokasi, anti-mock, Play Integrity
    ├── platform/ios      # (BELUM) bridge Swift: kamera, lokasi, anti-mock, App Attest
    └── face/             # (BELUM) pipeline ONNX: SCRFD + ArcFace + MiniFASNet
```

Komponen pendukung yang direncanakan:

- `platform/android/` & `platform/ios/` — kode native untuk sinyal perangkat.
- `docs/` — arsitektur, keamanan, SOP deployment.
- `deploy/` — Dockerfile, reverse proxy TLS, systemd.
- `.github/workflows/` — CI build & test lintas platform.

## 3. Alur End-to-End

1. **Login** — karyawan login (`employee_code` + password) → token Bearer.
2. **Challenge** — klien minta nonce sekali pakai (`purpose`: `enroll` atau
   `clock`, berlaku 120 detik).
3. **Enrollment (sekali)** — selfie pertama diambil, kualitas & liveness
   diperiksa di perangkat, embedding diekstrak, foto + embedding + lokasi +
   sinyal perangkat + attestation token dikirim ke server. Server:
   - verifikasi nonce (sekali pakai),
   - verifikasi attestation token terikat nonce,
   - kebijakan anti-mock ketat,
   - validasi liveness, dimensi & normalisasi embedding,
   - validasi gambar (JPEG/PNG, minimal 480px),
   - simpan template wajah + foto audit.
4. **Clock in / out** — ulangi challenge; klien kirim embedding baru, liveness,
   lokasi, sinyal perangkat, attestation token, foto. Server:
   - konsumsi nonce (replay selalu ditolak),
   - attestation + anti-mock ketat,
   - cosine similarity vs template ≥ threshold (default 0.68) dan liveness ≥ 0.80,
   - geofence kantor + akurasi GPS ≤ batas,
   - simpan absensi; semua penolakan dicatat di tabel `rejections`.
5. **Monitoring admin** — dashboard Dioxus menampilkan statistik, riwayat
   absensi + foto, daftar penolakan, daftar karyawan, dan pengaturan kebijakan
   (koordinat/radius kantor, threshold, wajib attestation).

Tidak ada mode offline: setiap enroll dan clock wajib mendapat challenge dan
verdict dari server.

## 4. Status Pekerjaan

Legenda: `[x]` selesai & terverifikasi, `[~]` sebagian, `[ ]` belum.

### Fase 0 — Riset & Desain
- [x] Analisis XAPK dengan REA (inventaris, isi, izin, Dart AOT, library
  Flutter: camera, geolocator, flutter_map, Firebase, TFLite face detector).
- [x] Menyepakati ruang lingkup & keputusan arsitektur (tabel bagian 1).
- [x] Desain skema data & kontrak API.

### Fase 1 — Core Rules (`crates/core`)
- [x] Tipe domain: `AttendanceKind`, `LocationFix`, `DeviceSignals`,
  `Platform`, `AttestationVerdict`.
- [x] Kebijakan anti-mock ketat (`evaluate_device`) dengan kode pelanggaran:
  mock flag/provider/app/developer options, root, jailbreak, emulator, hook,
  developer options, attestation missing/failed/invalid, platform tidak
  diizinkan, sensor tidak ada, koordinat tidak valid, akurasi rendah.
- [x] Geofence haversine + batas akurasi GPS.
- [x] Face: normalisasi L2, cosine similarity, verifikasi template + liveness,
  guard dimensi/non-finite/zero-norm, validasi header JPEG/PNG minimal 480px.
- [x] 15 unit test lulus (`cargo test -p absen-core`).

### Fase 2 — Server (`crates/server`)
- [x] Axum + SQLite (WAL, foreign key) + skema: employees, face_templates,
  sessions, challenges, attendance, rejections, settings.
- [x] Auth: password Argon2, token Bearer 12 jam, role employee/admin, bootstrap
  admin dari env.
- [x] Endpoint: `/api/health`, `/api/auth/login`, `/api/challenge`, `/api/enroll`,
  `/api/clock`, `/api/me`, `/api/me/attendance`.
- [x] Endpoint admin: `/api/admin/overview`, `/attendance`, `/employees`
  (GET/POST), `/rejections`, `/settings` (GET/PUT).
- [x] Challenge nonce sekali pakai + kedaluwarsa; replay ditolak.
- [x] Attestation token terikat nonce, platform, verdict, masa berlaku
  (adapter HMAC untuk pengembangan) + `/api/dev/attest` (dapat dinonaktifkan).
- [x] Logging penolakan ke tabel `rejections` (kode + detail JSON).
- [x] Penyimpanan foto audit dengan nama acak 128-bit + validasi header.
- [x] Serve dashboard admin di `/admin/` dan redirect `/` → `/admin/`.
- [x] Integration test end-to-end lulus (12 skenario: enroll, clock sukses,
  replay, mock location, root, tanpa attestation, wajah salah, di luar
  geofence, platform desktop ditolak, monitoring admin, settings).
- [ ] Verifikasi **Play Integrity API** asli (Google) di server.
- [ ] Verifikasi **Apple App Attest** asli di server.
- [ ] Middleware rate limiting / brute-force protection login.
- [ ] Endpoint logout / pencabutan sesi.
- [ ] Ganti password admin / manajemen kredensial awal.
- [ ] Proteksi URL foto (signed URL / auth) — saat ini mengandalkan nama acak.
- [ ] Migrasi skema berversi (saat ini `CREATE TABLE IF NOT EXISTS`).
- [ ] Backup & retensi data; enkripsi at-rest untuk embedding/foto.
- [ ] Opsi PostgreSQL untuk produksi (saat ini SQLite).

### Fase 3 — Dashboard Admin Dioxus (`apps/admin-web`)
- [x] Aplikasi Dioxus 0.7 (target WASM) di-build ke `apps/admin-web/dist`.
- [x] Halaman login admin + simpan token di localStorage + logout.
- [x] Kartu ringkasan: karyawan, enrolled, masuk, pulang, ditolak hari ini.
- [x] Tab Attendance: 100 data terbaru, lokasi, jarak, skor wajah, liveness,
  badge integritas, thumbnail foto.
- [x] Tab Rejections: kode penolakan + detail JSON.
- [x] Tab Employees: tambah karyawan + daftar status enroll.
- [x] Tab Settings: ubah koordinat/radius kantor, akurasi maks, threshold
  wajah/liveness, wajib attestation.
- [x] Smoke test: `/admin/` 200 HTML, JS & WASM MIME benar, login admin sukses.
- [ ] Filter tanggal & pagination di UI.
- [ ] Peta sebaran lokasi absen (belum ada).
- [ ] Export CSV/Excel.
- [ ] Auto-refresh / polling.
- [ ] Ganti password / kelola akun admin dari UI.

### Fase 4 — Aplikasi Mobile Karyawan (`apps/mobile`) — BELUM DIMULAI
- [ ] Scaffold Dioxus mobile (Android/iOS) + struktur `platform/` dan `face/`.
- [ ] UI: login, enrollment selfie, tombol clock-in/out, riwayat pribadi,
  penanganan error penolakan (mock/root/attestation/wajah/geofence).
- [ ] Kamera native: CameraX (Android) / AVFoundation (iOS) via bridge JNI/Swift.
- [ ] Lokasi native: FusedLocationProvider (Android) / CoreLocation (iOS).
- [ ] Pengumpulan sinyal anti-mock Android: `Location.isMock()` /
  `isFromMockProvider()`, AppOps mock location, daftar aplikasi mock di
  Developer Options, root, emulator, hook/Frida, sensor.
- [ ] Sinyal iOS: `isSimulatedBySoftware` / `isProducedByAccessory`, jailbreak,
  emulator, sensor.
- [ ] Attestation klien: Play Integrity (Android) / App Attest (iOS) + ambil
  token untuk nonce challenge.
- [ ] Pipeline wajah on-device via `ort` (ONNX): deteksi/alignment (SCRFD /
  RetinaFace), embedding (ArcFace/MobileFaceNet), liveness pasif (MiniFASNet)
  + challenge aktif opsional (kedip/tengok).
- [ ] Manajemen model ONNX (unduh/bundle, lisensi, integritas hash).
- [ ] Secure storage token (Keystore/Keychain) & TLS pinning.
- [ ] Pengujian di perangkat nyata, termasuk skenario fake GPS app, root,
  emulator, dan variasi pencahayaan wajah.

### Fase 5 — Hardening, Privasi & Kepatuhan
- [ ] TLS di depan server (reverse proxy/Caddy/Nginx) + HSTS.
- [ ] Manajemen secret (tidak memakai default `ATTESTATION_HMAC_SECRET`).
- [ ] Kepatuhan UU PDP: consent biometrik, kebijakan retensi, hak hapus,
  enkripsi data biometrik.
- [ ] Audit log admin, pembatasan akses foto.
- [ ] Uji penetrasi / review keamanan sebelum produksi.

### Fase 6 — Deployment & CI
- [ ] Dockerfile multi-stage server + volume data.
- [ ] `docker-compose` dengan reverse proxy TLS.
- [ ] CI: test core/server, build WASM admin, build Android (cargo-ndk +
  Gradle), build iOS (Xcode), build desktop admin.
- [ ] Rilis bertanda tangan (APK/IPA) & distribusi internal.
- [ ] Monitoring/logging server (tracing sudah ada, belum ada agregator).

## 5. Sudah Dikerjakan (Ringkasan File)

| File / direktori | Isi |
|---|---|
| `Cargo.toml` | Workspace: core, server, admin-web |
| `crates/core/src/types.rs` | Tipe domain bersama |
| `crates/core/src/anti_mock.rs` | Kebijakan anti-mock ketat + unit test |
| `crates/core/src/geo.rs` | Haversine & geofence + unit test |
| `crates/core/src/face.rs` | Cosine, liveness, validasi gambar + unit test |
| `crates/server/src/config.rs` | Config env + settings runtime |
| `crates/server/src/db.rs` | Skema & helper SQLite, hashing password |
| `crates/server/src/attestation.rs` | Token attestation terikat nonce (HMAC dev) |
| `crates/server/src/api.rs` | Semua handler REST, kebijakan, logging penolakan |
| `crates/server/src/main.rs` | Entrypoint server |
| `crates/server/tests/api.rs` | Integration test end-to-end |
| `apps/admin-web/src/main.rs` | UI dashboard Dioxus |
| `apps/admin-web/dist/` | Bundle WASM + index.html siap saji |
| `README.md`, `.env.example`, `.gitignore` | Dokumentasi & konfigurasi |

Perintah build/test yang sudah lulus:

```bash
cargo test -p absen-core -p absen-server
cargo build -p absen-admin-web --target wasm32-unknown-unknown --release
wasm-bindgen --target web --no-typescript --out-dir apps/admin-web/dist \
  --out-name absen_admin_web \
  target/wasm32-unknown-unknown/release/absen-admin-web.wasm
```

## 6. Risiko & Catatan Penting

- **Attestation masih adapter HMAC.** Klien yang tahu secret pengembangan bisa
  memalsukan verdict. Produksi wajib verifier Play Integrity / App Attest asli
  dan `ENABLE_DEV_ATTEST=0`.
- **Anti-mock tidak 100% kebal** di perangkat root/Xposed/Frida; lapisan
  attestation + deteksi root/hook adalah pertahanan utama.
- **Embedding diekstrak di klien.** Server memverifikasi skor & template, tetapi
  belum menjalankan inferensi wajah sendiri; klien jahat bisa mengirim
  embedding arbitrer bila attestation lemah.
- **Desktop hanya admin monitoring**, bukan untuk clock-in (ditolak oleh
  kebijakan `platform_not_allowed`).
- **Kualitas wajah** sangat bergantung pada model ONNX dan pencahayaan; perlu
  kalibrasi threshold dengan data nyata.

## 7. Langkah Berikutnya (Urutan Prioritas)

1. Scaffold `apps/mobile` Dioxus + bridge Android (kamera, lokasi, anti-mock).
2. Integrasikan pipeline wajah ONNX + liveness di perangkat.
3. Implementasi Play Integrity (Android) dan verifier server-nya.
4. Tambah App Attest (iOS) + bridge AVFoundation/CoreLocation.
5. Hardening server: rate limit, logout, proteksi foto, TLS, Docker.
6. Uji lapangan dengan fake GPS, root, emulator, dan variasi wajah.
