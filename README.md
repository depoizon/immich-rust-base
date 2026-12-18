# Immich Full-Rust (Base Image Nol / Zero-Data Edition)

Implementasi ulang server cloud foto & video pribadi kompatibel **Immich** yang ditulis **100% menggunakan Rust** (Backend **Axum + SQLite WAL** dan Frontend **Leptos WebAssembly**).

Repositori ini adalah **base image bersih ("image nol")** — **tidak memuat foto, video, database pengguna, kredensial, maupun konfigurasi domain pribadi** sehingga aman langsung di-upload ke GitHub publik maupun privat dan siap diinstal dari nol di server mana pun.

---

## 1. Kegunaan
- Menyimpan, mencadangkan (*auto-backup*), mengelompokkan, dan memutar koleksi foto, Live Photo, serta video pribadi secara *self-hosted*.
- Dapat diakses langsung melalui:
  - **Web Browser & PWA** (desktop, iOS, Android — antarmuka WebAssembly cepat & ringan).
  - **Aplikasi Resmi Immich iOS & Android** (mendukung protokol discovery `/.well-known/immich`, login sesi/API key, *SQLite Sync Stream v3* `POST /api/sync/stream`, *timeline buckets*, *bulk-upload-check* deduplikasi SHA-1, unggah foto/video hingga 4 GB, favorit, arsip, sampah, dan album).

---

## 2. Pengaruh & Perbandingan dengan Immich Standar

| Aspek | Immich Standar (Docker Stack) | Immich Full-Rust (Edisi Ini) |
| --- | --- | --- |
| **Konsumsi RAM Idle** | **~3.5 GB – 6+ GB** | **~6 MB – 18 MB** (hemat >99%) |
| **Arsitektur Proses** | 4+ container (Node.js/NestJS + PostgreSQL/pgvector + Redis/Valkey + Python ML) | **1 file binary statis tunggal** (`immich-server`, ~5.4 MB) |
| **Database** | Server PostgreSQL terpisah | **SQLite Embedded (WAL mode)** dengan batas *page cache* ketat `6 MB` |
| **Frontend Web** | Bundle SSR Node.js besar | **Rust -> WebAssembly (`immich_web_bg.wasm`)** statis tanpa runtime Node |
| **Waktu Startup** | ~15 – 45 detik | **< 0.1 detik** (instan) |
| **Beban CPU Idle** | Background worker & healthcheck kontinyu | **~0.0% CPU** saat tidak ada aktivitas unggah |

**Pengaruh utama pada server/VPS/Proxmox:**
- Bisa dijalankan dengan sangat lancar pada VPS kecil, Proxmox LXC/VM hemat RAM (misal alokasi RAM 256 MB – 512 MB), Raspberry Pi / mini-PC, tanpa mengorbankan kecepatan buka galeri maupun sinkronisasi aplikasi HP.

---

## 3. Apa Saja yang Berbeda?
1. **Tanpa Daemon Tambahan:** Tidak membutuhkan Docker wajib, PostgreSQL, Redis, ataupun worker Python yang terus memakan RAM di latar belakang.
2. **Pemrosesan Media Hibrida Hemat Memori:**
   - Format foto umum (**JPEG, PNG, WebP, GIF**) dibuat thumbnail & preview-nya langsung oleh kode murni Rust (`image` + pembaca EXIF `kamadak-exif`) di dalam *background worker* berantrean.
   - Format **HEIC/HEIF** (foto iPhone) dan **Video** (MP4/MOV/WebM) diproses *on-demand* memakai CLI ringan `heif-convert` dan `ffmpeg` yang langsung keluar dari memori begitu selesai (nol RAM mengendap).
3. **Streaming Video HTTP Range Asli:** Mendukung `HTTP 206 Partial Content` sehingga *scrubbing*/geser durasi video besar di iPhone Safari maupun Android langsung responsif.
4. **Kompatibilitas Aplikasi Mobile Immich v3:** Menyesuaikan versi protokol secara dinamis dengan versi aplikasi mobile klien dan menyuplai urutan entitas *foreign-key* (`SYNC_TYPES_ORDER`) pada `/api/sync/stream`.
5. **Fitur Machine Learning Berat Dinonaktifkan Terencana:** Fitur pengenalan wajah (*facial recognition*) dan pencarian teks AI CLIP (*smart search*) sengaja dinonaktifkan (`/api/server/features` melaporkan `false` secara resmi ke aplikasi) karena model AI Python membutuhkan ratusan MB hingga beberapa GB RAM. Pencarian nama file, kamera, lokasi EXIF, favorit, album, arsip, dan sampah tetap berfungsi penuh.
6. **Setup Awal "Image Nol" Otomatis:** Saat database masih kosong (`0 user`), membuka web di browser otomatis menampilkan layar **Buat Akun Admin Pertama** (juga bisa lewat endpoint resmi `POST /api/auth/admin-sign-up`, variabel `.env`, atau perintah CLI).

---

## 4. Struktur Repositori
```text
immich-rust-base/
├── Cargo.toml / Cargo.lock          # Workspace Rust
├── crates/
│   ├── immich-core/                 # Tipe DTO bersama (Server <-> WebAssembly)
│   ├── immich-server/               # Server HTTP Axum, SQLite WAL, media worker, mobile sync v3
│   ├── immich-web/                  # Antarmuka Web PWA berbasis Leptos (Rust -> WASM)
│   └── immich-xtask/                # Build tool pembuat bundle dist/ ber-hash
├── public/ & styles/                # Ikon, manifest PWA, dan stylesheet aplikasi
├── dist/                            # Bundle WebAssembly siap pakai hasil kompilasi
├── prebuilt/linux-x86_64/           # Binary statis Linux x86_64 musl siap jalan (~5.4 MB)
├── deploy/immich-rust.service       # Unit systemd Linux
├── scripts/migrate-from-official-immich.sh  # Opsional: migrasi dari Postgres Immich resmi
├── install.sh                       # Installer cepat 1 perintah untuk Linux / LXC / VM
├── Dockerfile & docker-compose.yml  # Opsional: instalasi berbasis Docker ringan
└── .env.example                     # Contoh konfigurasi environment
```

---

## 5. Cara Instalasi (Mulai dari Nol / Tanpa Data)

### Opsi A — Instalasi Langsung di Linux / Proxmox LXC / VM (Paling Ringan & Direkomendasikan)
Tidak memerlukan Docker sama sekali. Cukup jalankan pada Ubuntu/Debian `x86_64`:

```bash
git clone https://github.com/USERNAME_ANDA/NAMA_REPO_ANDA.git
cd NAMA_REPO_ANDA
sudo bash install.sh
```

> Jika arsitektur server Anda bukan `x86_64` (misalnya `aarch64` / ARM64), installer otomatis mengompilasi dari source Rust, atau paksa kompilasi ulang dengan `sudo bash install.sh --build`.

Setelah selesai:
1. Buka `http://IP-SERVER:2283` di browser.
2. Karena database masih kosong, halaman **Buat Akun Admin Pertama** akan langsung tampil. Isi Nama, Email, dan Kata Sandi (minimal 6 karakter).
3. Untuk login di **aplikasi Immich iOS / Android**, masukkan URL server `http://IP-SERVER:2283` (atau domain HTTPS Anda, tanpa `/api` ataupun dengan `/api` — keduanya didukung otomatis).

---

### Opsi B — Menggunakan Docker Compose
Jika ingin tetap memakai Docker (hanya **1 container ringan**, bukan 4 container):

```bash
cp .env.example .env
docker compose up -d --build
```
Data SQLite akan tersimpan di `./data` dan file foto/video di `./library` (sudah di-ignore oleh `.gitignore`).

---

### Opsi C — Build Manual dari Source Code Rust
Prasyarat: Rust toolchain (`rustup`, minimal Rust 1.85):

```bash
# 1. (Opsional) Build ulang bundle frontend WebAssembly jika mengubah crates/immich-web
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo run -p immich-xtask -- build-web

# 2. Build binary server release
cargo build --release -p immich-server

# 3. Jalankan dengan folder kosong lokal
IMMICH_BIND=0.0.0.0:2283 \
IMMICH_RUST_DATA=./data \
IMMICH_LIBRARY_ROOT=./library \
IMMICH_DIST_DIR=./dist \
./target/release/immich-server
```

---

### Membuat Akun Admin via CLI atau `.env` (Opsional)
Selain lewat halaman web pertama kali, Anda juga bisa membuat akun admin lewat CLI:
```bash
/opt/immich-rust/immich-server create-admin admin@domain.com KataSandiKuat "Nama Admin"
```
Atau mengisi `IMMICH_ADMIN_EMAIL` dan `IMMICH_ADMIN_PASSWORD` di `/etc/immich-rust.env` sebelum menjalankan service pertama kali.

---

### Contoh Reverse Proxy Nginx (HTTPS / Domain Publik)
Jika dipasang di balik Nginx / Cloudflare untuk domain publik (agar bisa diakses aplikasi iPhone/Android dari luar jaringan):
```nginx
server {
    listen 80;
    server_name foto.domainanda.com;
    client_max_body_size 4096M;

    location / {
        proxy_pass http://127.0.0.1:2283;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_request_buffering off;
        proxy_read_timeout 600s;
    }
}
```

---

## 6. Cara Meng-upload Paket Ini ke GitHub Anda
1. Buat repository kosong baru di GitHub (misalnya `immich-rust`), **jangan** centang *Add a README* agar langsung bersih.
2. Buka terminal / PowerShell di dalam folder `immich-rust-base` ini, lalu jalankan:
   ```bash
   git init
   git branch -M main
   git add .
   git commit -m "Initial release: Immich Full-Rust zero-data base"
   git remote add origin https://github.com/USERNAME_ANDA/immich-rust.git
   git push -u origin main
   ```
   *(Seluruh ukuran file termasuk binary prebuilt Linux ~5.4 MB dan WASM ~930 KB berada jauh di bawah batas 100 MB GitHub, sehingga tidak memerlukan Git LFS.)*
