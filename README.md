# Ngabsen — Absensi Masuk/Pulang (Wajah + Lokasi, Anti-Mock)

Implementasi clean-room dengan Rust: server absensi (Axum + PostgreSQL via
Docker Compose), aturan inti anti-mock/geofence/radius dinamis yang dipakai
bersama, dan dashboard admin **Dioxus** (web) untuk monitoring.

> Mobile clock-in (Dioxus Android/iOS + kamera + ONNX + Play Integrity/App
> Attest) adalah milestone berikutnya; lihat [Rencana mobile](#rencana-mobile).

## Struktur

```
crates/core      # logika murni: anti-mock ketat, haversine/evaluate_radius, verifikasi embedding wajah
crates/server    # REST API Axum + PostgreSQL + migrasi berversi + auth + audit + /admin
apps/admin-web   # dashboard monitoring Dioxus (Rust -> WASM)
```

## Menjalankan

```bash
cp .env.example .env    # sesuaikan secret/kantor
docker compose up -d db # PostgreSQL 16 (+ database absen_test untuk integration test)
set -a; source .env; set +a
cargo run -p absen-server
# buka http://localhost:8080/admin/  (admin default: ADMIN / admin12345)
```

Migrasi dijalankan otomatis saat server mulai (`schema_migrations`):
`v1` = skema lama kantor tunggal, `v2` = `offices`, `office_radius_history`,
`radius_override_m`, dan snapshot radius/jarak pada `attendance`. Bila policy
lama memuat `office_lat`/`office_lon`/`office_radius_m`, nilai itu dipindahkan
ke kantor `DEFAULT` dan dihapus dari `settings.policy`; koordinat default dari
env hanya dipakai bila policy lama tidak memilikinya.

Build ulang dashboard Dioxus setelah mengubah `apps/admin-web/src/main.rs`:

```bash
cargo build -p absen-admin-web --target wasm32-unknown-unknown --release
wasm-bindgen --target web --no-typescript \
  --out-dir apps/admin-web/dist --out-name absen_admin_web \
  target/wasm32-unknown-unknown/release/absen-admin-web.wasm
```

Server otomatis menyajikan `apps/admin-web/dist` di `/admin/`
(atur `ADMIN_WEB_DIR` bila berbeda).

## Test

```bash
cargo test -p absen-core -p absen-server
```

- `absen-core`: 19 unit test (anti-mock, geofence haversine, `evaluate_radius`
  pada batas tepat/akurasi/koordinat tidak valid, cosine/liveness, validasi
  header JPEG/PNG, guard dimensi).
- `absen-server`: 4 integration test terhadap PostgreSQL (`absen_test`): alur
  absen end-to-end + migrasi v1→v2 tanpa kehilangan data + seed kantor default
  + validasi seed.

## Alur & API

1. `POST /api/auth/login` `{employee_code, password}` → `token` (Bearer, 12 jam).
2. `POST /api/challenge` `{purpose: "enroll"|"clock"}` → nonce sekali pakai
   (kedaluwarsa 120 detik).
3. `POST /api/enroll` — selfie pertama + embedding + liveness + foto + lokasi +
   sinyal perangkat → template wajah disimpan di server.
4. `POST /api/clock` `{kind: "in"|"out", ...}` — server memverifikasi:
   nonce, attestation token yang terikat nonce, kebijakan anti-mock ketat,
   liveness, cosine similarity terhadap template, geofence + akurasi GPS.
   Semua penolakan dicatat di tabel `rejections`.
5. Monitoring admin: `GET /api/admin/overview`, `/attendance`, `/employees`,
   `/rejections`, `GET/PUT /settings` (geser titik/radius kantor, threshold,
   wajib attestation).

Endpoint `POST /api/dev/attest` hanya untuk demo/tes (penerbit token HMAC);
nonaktifkan dengan `ENABLE_DEV_ATTEST=0` di produksi.

## Kebijakan anti-mock (ketat)

Satu pelanggaran = ditolak (`403 integrity_failed`) dengan kode:
`mock_location_flag`, `mock_location_provider`, `mock_location_app_installed`,
`mock_location_developer_options`, `rooted_device`, `jailbroken_device`,
`emulator_detected`, `hook_detected`, `developer_options_enabled`,
`attestation_missing/failed/invalid`, `platform_not_allowed` (default hanya
Android/iOS), `missing_sensors`, `invalid_coordinates`, `accuracy_too_low`.

Attestation: server memverifikasi token bertanda tangan yang mengikat nonce,
platform, verdict `passed`, dan masa berlaku. Adapter HMAC disediakan untuk
pengembangan; produksi wajib mengganti `verify_token` di
`crates/server/src/attestation.rs` dengan verifier Google Play Integrity /
Apple App Attest asli. Tanpa itu, token bisa dipalsukan oleh klien yang
memiliki secret pengembangan.

## Rencana mobile

1. `apps/mobile` Dioxus (Android/iOS): UI login → enroll selfie → clock in/out.
2. Bridge native (Kotlin/Swift): kamera (CameraX/AVFoundation), lokasi
   (FusedLocation/CoreLocation), sinyal anti-mock (`isMock`, daftar aplikasi
   mock, root/jailbreak/emulator/hook, sensor), Play Integrity / App Attest.
3. Pipeline wajah on-device via `ort` (ONNX): SCRFD/RetinaFace + ArcFace/
   MobileFaceNet + MiniFASNet liveness; kirim embedding + skor liveness + foto.
4. Server-side verifikasi token Play Integrity/App Attest asli.

Catatan hukum: aplikasi asli bersifat proprietary; proyek ini implementasi
fungsional setara tanpa menyalin kode, aset, atau branding aslinya.
