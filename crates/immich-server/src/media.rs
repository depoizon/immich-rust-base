use crate::db::{AssetPaths, PhotoStore, now_ms, resolve_library_path};
use anyhow::Result;
use exif::{In, Tag, Value as ExifVal};
use image::{DynamicImage, ImageFormat, imageops::FilterType};
use immich_core::{ExifDto, SystemTelemetryDto};
use serde_json::Value;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command;
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub enum MediaJob {
    ProcessHeic {
        asset_id: String,
        owner_id: String,
        orig_rel: String,
    },
    ProcessVideo {
        asset_id: String,
        owner_id: String,
        orig_rel: String,
        ext_lower: String,
    },
}

pub fn classify_extension(filename: &str) -> (&'static str, String) {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind = match ext.as_str() {
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "3gp" | "mts" => "VIDEO",
        _ => "IMAGE",
    };
    (kind, ext)
}

pub fn is_pure_rust_image_ext(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "gif")
}

pub fn make_sharded_rel_dir(prefix: &str, owner_id: &str, asset_id: &str) -> String {
    let clean: String = asset_id.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let a = clean.get(0..2).unwrap_or("00");
    let b = clean.get(2..4).unwrap_or("00");
    format!("{prefix}/{owner_id}/{a}/{b}")
}

fn parse_exif_datetime_ms(s: &str) -> Option<i64> {
    // Format: "YYYY:MM:DD HH:MM:SS"
    let t = s.trim().trim_matches('"');
    if t.len() < 19 {
        return None;
    }
    let year: i32 = t.get(0..4)?.parse().ok()?;
    let month: u32 = t.get(5..7)?.parse().ok()?;
    let day: u32 = t.get(8..10)?.parse().ok()?;
    let hour: u32 = t.get(11..13)?.parse().ok()?;
    let min: u32 = t.get(14..16)?.parse().ok()?;
    let sec: u32 = t.get(17..19)?.parse().ok()?;
    if !(1970..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + (hour as i64) * 3_600 + (min as i64) * 60 + (sec as i64);
    // Treat naive local EXIF timestamps in WIB (UTC+7) so Indonesian photo dates group accurately
    Some((secs - 7 * 3600) * 1000)
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + if m > 2 { -3 } else { 9 }) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn gps_dms_to_deg(val: &ExifVal, neg: bool) -> Option<f64> {
    if let ExifVal::Rational(v) = val
        && v.len() >= 3
    {
        let deg = v[0].to_f64();
        let min = v[1].to_f64();
        let sec = v[2].to_f64();
        if deg.is_finite() && min.is_finite() && sec.is_finite() {
            let out = deg + min / 60.0 + sec / 3600.0;
            return Some(if neg { -out } else { out });
        }
    }
    None
}

pub fn extract_exif_from_file(path: &Path, file_size: i64) -> (ExifDto, Option<i64>, u32) {
    let mut dto = ExifDto {
        file_size_in_byte: file_size,
        ..Default::default()
    };
    let mut taken_ms = None;
    let mut orient_num = 1u32;

    let Ok(f) = File::open(path) else {
        return (dto, None, 1);
    };
    let mut buf = BufReader::new(f);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut buf) else {
        return (dto, None, 1);
    };

    let ascii_tag = |tag: Tag| -> Option<String> {
        let field = exif.get_field(tag, In::PRIMARY)?;
        let s = field
            .display_value()
            .to_string()
            .trim()
            .trim_matches('"')
            .trim()
            .to_string();
        (!s.is_empty()).then_some(s)
    };

    dto.make = ascii_tag(Tag::Make);
    dto.model = ascii_tag(Tag::Model);
    dto.lens_model = ascii_tag(Tag::LensModel);

    if let Some(dt_str) = ascii_tag(Tag::DateTimeOriginal).or_else(|| ascii_tag(Tag::DateTime)) {
        taken_ms = parse_exif_datetime_ms(&dt_str);
    }

    if let Some(f) = exif.get_field(Tag::FNumber, In::PRIMARY)
        && let ExifVal::Rational(ref r) = f.value
        && let Some(first) = r.first()
    {
        let v = first.to_f64();
        if v.is_finite() && v > 0.0 {
            dto.f_number = Some((v * 100.0).round() / 100.0);
        }
    }
    if let Some(f) = exif.get_field(Tag::FocalLength, In::PRIMARY)
        && let ExifVal::Rational(ref r) = f.value
        && let Some(first) = r.first()
    {
        let v = first.to_f64();
        if v.is_finite() && v > 0.0 {
            dto.focal_length = Some((v * 10.0).round() / 10.0);
        }
    }
    if let Some(f) = exif.get_field(Tag::PhotographicSensitivity, In::PRIMARY)
        && let Some(iso) = f.value.get_uint(0)
    {
        dto.iso = Some(i64::from(iso));
    }
    if let Some(f) = exif.get_field(Tag::ExposureTime, In::PRIMARY) {
        let s = f.display_value().to_string();
        let clean = s.trim().trim_end_matches(" s").trim().to_string();
        if !clean.is_empty() {
            dto.exposure_time = Some(clean);
        }
    }
    if let Some(f) = exif.get_field(Tag::Orientation, In::PRIMARY)
        && let Some(o) = f.value.get_uint(0)
    {
        orient_num = o;
        dto.orientation = Some(o.to_string());
    }

    let lat_neg = ascii_tag(Tag::GPSLatitudeRef).is_some_and(|r| r.starts_with('S'));
    let lon_neg = ascii_tag(Tag::GPSLongitudeRef).is_some_and(|r| r.starts_with('W'));
    if let (Some(lat_f), Some(lon_f)) = (
        exif.get_field(Tag::GPSLatitude, In::PRIMARY),
        exif.get_field(Tag::GPSLongitude, In::PRIMARY),
    ) && let (Some(lat), Some(lon)) = (
        gps_dms_to_deg(&lat_f.value, lat_neg),
        gps_dms_to_deg(&lon_f.value, lon_neg),
    ) {
        dto.latitude = Some(lat);
        dto.longitude = Some(lon);
    }

    (dto, taken_ms, orient_num)
}

fn apply_orientation(img: DynamicImage, orient: u32) -> DynamicImage {
    match orient {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

/// Pure-Rust thumbnail & preview generator for JPEG/PNG/WebP/GIF images.
pub fn generate_rust_image_derivatives(
    orig_full: &Path,
    library_root: &Path,
    owner_id: &str,
    asset_id: &str,
    orient: u32,
) -> Result<(String, String, i64, i64)> {
    let decoded = image::open(orig_full)?;
    let img = apply_orientation(decoded, orient);
    let w = i64::from(img.width());
    let h = i64::from(img.height());

    let rel_dir = make_sharded_rel_dir("thumbs", owner_id, asset_id);
    let full_dir = library_root.join(&rel_dir);
    fs::create_dir_all(&full_dir)?;

    let preview_rel = format!("{rel_dir}/{asset_id}_preview.jpeg");
    let thumb_rel = format!("{rel_dir}/{asset_id}_thumbnail.jpeg");

    let preview_img = if img.width().max(img.height()) > 1440 {
        img.resize(1440, 1440, FilterType::Triangle)
    } else {
        img.clone()
    };
    save_jpeg(&preview_img, &library_root.join(&preview_rel), 86)?;

    let thumb_img = preview_img.resize(320, 320, FilterType::Triangle);
    drop(preview_img);
    drop(img);
    save_jpeg(&thumb_img, &library_root.join(&thumb_rel), 82)?;

    Ok((thumb_rel, preview_rel, w, h))
}

fn save_jpeg(img: &DynamicImage, dest: &Path, quality: u8) -> Result<()> {
    let rgb = img.to_rgb8();
    let f = File::create(dest)?;
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(f, quality);
    enc.encode_image(&rgb)?;
    Ok(())
}

/// Spawns a single serialized background worker so `ffmpeg` / `heif-convert` jobs never run in parallel
/// and never spike server RAM above a few dozen MB.
pub fn start_media_worker(store: PhotoStore, library_root: PathBuf) -> mpsc::Sender<MediaJob> {
    let (tx, mut rx) = mpsc::channel::<MediaJob>(256);
    tokio::spawn(async move {
        while let Some(job) = rx.recv().await {
            let st = store.clone();
            let root = library_root.clone();
            let _ = tokio::task::spawn_blocking(move || match job {
                MediaJob::ProcessHeic {
                    asset_id,
                    owner_id,
                    orig_rel,
                } => process_heic_sync(&st, &root, &asset_id, &owner_id, &orig_rel),
                MediaJob::ProcessVideo {
                    asset_id,
                    owner_id,
                    orig_rel,
                    ext_lower,
                } => process_video_sync(&st, &root, &asset_id, &owner_id, &orig_rel, &ext_lower),
            })
            .await;
        }
    });
    tx
}

fn process_heic_sync(
    store: &PhotoStore,
    library_root: &Path,
    asset_id: &str,
    owner_id: &str,
    orig_rel: &str,
) {
    let Some(orig_full) = resolve_library_path(library_root, orig_rel) else {
        return;
    };
    let rel_dir = make_sharded_rel_dir("thumbs", owner_id, asset_id);
    let full_dir = library_root.join(&rel_dir);
    if fs::create_dir_all(&full_dir).is_err() {
        return;
    }
    let preview_rel = format!("{rel_dir}/{asset_id}_preview.jpeg");
    let preview_full = library_root.join(&preview_rel);

    // Try `heif-convert` first, fallback to `ffmpeg`
    let converted = Command::new("heif-convert")
        .args(["-q", "86"])
        .arg(&orig_full)
        .arg(&preview_full)
        .output()
        .is_ok_and(|o| o.status.success() && preview_full.is_file())
        || Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&orig_full)
            .args(["-frames:v", "1", "-q:v", "3"])
            .arg(&preview_full)
            .output()
            .is_ok_and(|o| o.status.success() && preview_full.is_file());

    if converted
        && let Ok((thumb_rel, prev_rel2, w, h)) =
            generate_rust_image_derivatives(&preview_full, library_root, owner_id, asset_id, 1)
    {
        store.update_asset_derived_media(
            asset_id,
            Some(&thumb_rel),
            Some(&prev_rel2),
            None,
            Some(w),
            Some(h),
            None,
            None,
        );
    }
}

fn process_video_sync(
    store: &PhotoStore,
    library_root: &Path,
    asset_id: &str,
    owner_id: &str,
    orig_rel: &str,
    ext_lower: &str,
) {
    let Some(orig_full) = resolve_library_path(library_root, orig_rel) else {
        return;
    };

    // 1. Probe metadata via ffprobe
    let mut width = 0i64;
    let mut height = 0i64;
    let mut duration_str = String::new();
    let mut codec_name = String::new();

    if let Ok(out) = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(&orig_full)
        .output()
        && out.status.success()
        && let Ok(val) = serde_json::from_slice::<Value>(&out.stdout)
    {
        if let Some(dur) = val
            .pointer("/format/duration")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<f64>().ok())
        {
            let h = (dur as u64) / 3600;
            let m = ((dur as u64) % 3600) / 60;
            let s = dur % 60.0;
            duration_str = format!("{h}:{m:02}:{s:06.3}");
        }
        if let Some(streams) = val.get("streams").and_then(Value::as_array) {
            for st in streams {
                if st.get("codec_type").and_then(Value::as_str) == Some("video") {
                    width = st.get("width").and_then(Value::as_i64).unwrap_or(0);
                    height = st.get("height").and_then(Value::as_i64).unwrap_or(0);
                    codec_name = st
                        .get("codec_name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    break;
                }
            }
        }
    }

    // 2. Extract poster frame via ffmpeg -> preview + thumbnail
    let rel_dir = make_sharded_rel_dir("thumbs", owner_id, asset_id);
    let _ = fs::create_dir_all(library_root.join(&rel_dir));
    let preview_rel = format!("{rel_dir}/{asset_id}_preview.jpeg");
    let preview_full = library_root.join(&preview_rel);
    let mut thumb_rel_opt = None;
    let mut prev_rel_opt = None;

    let frame_ok = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-ss", "0.2", "-i"])
        .arg(&orig_full)
        .args(["-frames:v", "1", "-vf", "scale='min(1280,iw)':-2", "-q:v", "4"])
        .arg(&preview_full)
        .output()
        .is_ok_and(|o| o.status.success() && preview_full.is_file())
        || Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&orig_full)
            .args(["-frames:v", "1", "-vf", "scale='min(1280,iw)':-2", "-q:v", "4"])
            .arg(&preview_full)
            .output()
            .is_ok_and(|o| o.status.success() && preview_full.is_file());

    if frame_ok
        && let Ok((t_rel, p_rel, fw, fh)) =
            generate_rust_image_derivatives(&preview_full, library_root, owner_id, asset_id, 1)
    {
        if width <= 0 {
            width = fw;
            height = fh;
        }
        thumb_rel_opt = Some(t_rel);
        prev_rel_opt = Some(p_rel);
    }

    // 3. Transcode non-web-native videos (e.g. iPhone .MOV / HEVC) to H.264 MP4 with 1 thread
    let mut enc_rel_opt = None;
    let already_web_mp4 = ext_lower == "mp4" && codec_name == "h264";
    if !already_web_mp4 {
        let enc_dir = make_sharded_rel_dir("encoded-video", owner_id, asset_id);
        let _ = fs::create_dir_all(library_root.join(&enc_dir));
        let enc_rel = format!("{enc_dir}/{asset_id}.mp4");
        let enc_full = library_root.join(&enc_rel);
        if Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-threads", "1", "-i"])
            .arg(&orig_full)
            .args([
                "-c:v",
                "libx264",
                "-crf",
                "23",
                "-preset",
                "medium",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale='min(1920,iw)':-2",
                "-movflags",
                "+faststart",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
            ])
            .arg(&enc_full)
            .output()
            .is_ok_and(|o| o.status.success() && enc_full.is_file())
        {
            enc_rel_opt = Some(enc_rel);
        }
    }

    store.update_asset_derived_media(
        asset_id,
        thumb_rel_opt.as_deref(),
        prev_rel_opt.as_deref(),
        enc_rel_opt.as_deref(),
        (width > 0).then_some(width),
        (height > 0).then_some(height),
        (!duration_str.is_empty()).then_some(duration_str.as_str()),
        None,
    );
}

pub fn delete_physical_asset_files(library_root: &Path, list: &[AssetPaths]) {
    for p in list {
        for cand in [
            Some(p.original_path.as_str()),
            p.thumb_path.as_deref(),
            p.preview_path.as_deref(),
            p.encoded_video_path.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(full) = resolve_library_path(library_root, cand) {
                let _ = fs::remove_file(full);
            }
        }
    }
}

pub fn collect_system_telemetry(
    store: &PhotoStore,
    owner_id: &str,
    library_root: &Path,
) -> SystemTelemetryDto {
    let counts = store.get_media_counts(owner_id);
    let process_rss_bytes = read_proc_self_rss_bytes();
    let (mem_total_bytes, mem_available_bytes) = read_proc_meminfo();
    let mem_used_bytes = mem_total_bytes.saturating_sub(mem_available_bytes);
    let (disk_total_bytes, disk_used_bytes, disk_available_bytes) = read_df_bytes(library_root);

    SystemTelemetryDto {
        version: "v3.3.5-rust.1".to_string(),
        engine: "100% Rust Native (Axum + SQLite WAL + Leptos WASM)".to_string(),
        process_rss_bytes,
        mem_total_bytes,
        mem_used_bytes,
        mem_available_bytes,
        disk_total_bytes,
        disk_used_bytes,
        disk_available_bytes,
        photos_count: counts.photos,
        videos_count: counts.videos,
        live_photos_count: counts.live_photos,
        favorites_count: counts.favorites,
        archived_count: counts.archived,
        trashed_count: counts.trashed,
        albums_count: counts.albums,
        media_bytes: counts.media_bytes,
    }
}

fn read_proc_self_rss_bytes() -> u64 {
    let Ok(txt) = fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    for line in txt.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            return kb * 1024;
        }
    }
    0
}

fn read_proc_meminfo() -> (u64, u64) {
    let Ok(txt) = fs::read_to_string("/proc/meminfo") else {
        return (0, 0);
    };
    let mut total = 0u64;
    let mut avail = 0u64;
    for line in txt.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024;
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024;
        }
    }
    (total, avail)
}

fn read_df_bytes(path: &Path) -> (u64, u64, u64) {
    let Ok(out) = Command::new("df")
        .arg("-B1")
        .arg("--output=size,used,avail")
        .arg(path)
        .output()
    else {
        return (0, 0, 0);
    };
    if !out.status.success() {
        return (0, 0, 0);
    }
    let s = String::from_utf8_lossy(&out.stdout);
    if let Some(line) = s.lines().nth(1) {
        let mut it = line.split_whitespace();
        let total = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let used = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let avail = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        return (total, used, avail);
    }
    (0, 0, 0)
}

#[allow(dead_code)]
pub fn save_profile_avatar(
    bytes: &[u8],
    library_root: &Path,
    owner_id: &str,
) -> Result<String> {
    let img = image::load_from_memory(bytes)?;
    let resized = img.resize_to_fill(256, 256, FilterType::Triangle);
    let rel_dir = format!("profile/{owner_id}");
    fs::create_dir_all(library_root.join(&rel_dir))?;
    let rel_path = format!("{rel_dir}/avatar-{}.jpg", now_ms());
    let full = library_root.join(&rel_path);
    let mut f = File::create(&full)?;
    resized.write_to(&mut f, ImageFormat::Jpeg)?;
    Ok(rel_path)
}
