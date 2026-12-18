use crate::db::{AuthUser, PhotoStore, RawSyncAsset, now_ms};
use axum::{
    Json,
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use immich_core::{AlbumDto, UserDto};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

pub fn is_mobile_or_api_client(headers: &HeaderMap) -> bool {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let ual = ua.to_ascii_lowercase();
    if ual.contains("immich") || ual.contains("dart/") || ual.contains("cfnetwork") {
        return true;
    }
    !ual.contains("mozilla/")
}

pub fn parse_client_app_version(headers: &HeaderMap) -> (i64, i64, i64) {
    // Immich mobile app sends User-Agent like "Immich_iOS_3.4.2" or "Immich_Android_3.4.2"
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    for token in ua.split([' ', '_', '/']) {
        let mut parts = token.trim_start_matches('v').split('.');
        if let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next())
            && let (Ok(maj), Ok(min)) = (a.parse::<i64>(), b.parse::<i64>())
        {
            let pat_digits: String = c.chars().take_while(|ch| ch.is_ascii_digit()).collect();
            if let Ok(pat) = pat_digits.parse::<i64>()
                && (1..=10).contains(&maj)
            {
                return (maj, min, pat);
            }
        }
    }
    // Default to v3.4.2 matching the user's iOS app & v3.x server API
    (3, 4, 2)
}

pub fn ms_to_iso(ms: i64) -> String {
    let clamped = ms.max(0) as u64;
    let secs = clamped / 1000;
    let millis = clamped % 1000;
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let z = (days as i64) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{millis:03}Z")
}

pub fn ms_to_month_bucket(ms: i64) -> String {
    let iso = ms_to_iso(ms);
    if iso.len() >= 7 {
        format!("{}-01T00:00:00.000Z", &iso[..7])
    } else {
        "2026-01-01T00:00:00.000Z".to_string()
    }
}

pub fn parse_flexible_timestamp_ms(raw: &str) -> Option<i64> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(ms) = t.parse::<i64>() {
        // Distinguish seconds vs milliseconds
        if ms > 100_000_000_000 {
            return Some(ms);
        } else if ms > 0 {
            return Some(ms * 1000);
        }
    }
    // Parse ISO-8601: YYYY-MM-DDTHH:MM:SS(.sss)?(Z|+HH:MM|-HH:MM)?
    if t.len() < 10 {
        return None;
    }
    let year: i64 = t.get(0..4)?.parse().ok()?;
    let month: i64 = t.get(5..7)?.parse().ok()?;
    let day: i64 = t.get(8..10)?.parse().ok()?;
    let mut hh: i64 = 0;
    let mut mm: i64 = 0;
    let mut ss: i64 = 0;
    let mut millis: i64 = 0;
    let mut tz_offset_secs: i64 = 0;

    if t.len() >= 19 {
        hh = t.get(11..13).and_then(|s| s.parse().ok()).unwrap_or(0);
        mm = t.get(14..16).and_then(|s| s.parse().ok()).unwrap_or(0);
        ss = t.get(17..19).and_then(|s| s.parse().ok()).unwrap_or(0);
        let rest = &t[19..];
        let mut idx = 0usize;
        let bytes = rest.as_bytes();
        if bytes.first() == Some(&b'.') {
            idx += 1;
            let start = idx;
            while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                idx += 1;
            }
            let frac = &rest[start..idx];
            if !frac.is_empty() {
                let mut padded = frac.chars().take(3).collect::<String>();
                while padded.len() < 3 {
                    padded.push('0');
                }
                millis = padded.parse().unwrap_or(0);
            }
        }
        let tz = &rest[idx..];
        if (tz.starts_with('+') || tz.starts_with('-')) && tz.len() >= 6 {
            let sign = if tz.starts_with('-') { -1i64 } else { 1i64 };
            let tzh: i64 = tz.get(1..3).and_then(|s| s.parse().ok()).unwrap_or(0);
            let tzm: i64 = tz.get(4..6).and_then(|s| s.parse().ok()).unwrap_or(0);
            tz_offset_secs = sign * (tzh * 3600 + tzm * 60);
        }
    }

    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + (doe as i64) - 719_468;
    let utc_secs = days * 86_400 + hh * 3600 + mm * 60 + ss - tz_offset_secs;
    Some(utc_secs * 1000 + millis)
}

pub fn checksum_hex_to_base64(hex_s: &str) -> String {
    let trimmed = hex_s.trim();
    if let Ok(bytes) = hex::decode(trimmed)
        && !bytes.is_empty()
    {
        return B64.encode(bytes);
    }
    if trimmed.is_empty() {
        B64.encode([0u8; 20])
    } else {
        B64.encode(trimmed.as_bytes())
    }
}

pub fn normalize_checksum_to_hex(input: &str) -> Option<String> {
    let t = input.trim();
    if t.is_empty() {
        return None;
    }
    if t.len() == 40 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(t.to_ascii_lowercase());
    }
    if let Ok(decoded) = B64.decode(t)
        && !decoded.is_empty()
    {
        return Some(hex::encode(decoded));
    }
    None
}

pub fn parse_duration_secs_opt(raw: &str, asset_type: &str) -> Option<i32> {
    if asset_type != "VIDEO" && asset_type != "AUDIO" {
        return None;
    }
    let t = raw.trim();
    if t.is_empty() {
        return Some(0);
    }
    let parts: Vec<&str> = t.split(':').collect();
    let secs: f64 = match parts.as_slice() {
        [h, m, s] => {
            h.parse::<f64>().unwrap_or(0.0) * 3600.0
                + m.parse::<f64>().unwrap_or(0.0) * 60.0
                + s.parse::<f64>().unwrap_or(0.0)
        }
        [m, s] => m.parse::<f64>().unwrap_or(0.0) * 60.0 + s.parse::<f64>().unwrap_or(0.0),
        [s] => s.parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    };
    Some(secs.round().max(0.0) as i32)
}

fn sanitize_avatar_color(c: &str) -> &'static str {
    match c.trim().to_ascii_lowercase().as_str() {
        "pink" => "pink",
        "red" => "red",
        "yellow" => "yellow",
        "blue" => "blue",
        "green" => "green",
        "purple" => "purple",
        "orange" => "orange",
        "gray" => "gray",
        "amber" => "amber",
        _ => "primary",
    }
}

pub fn user_to_openapi_json(u: &UserDto, created_ms: i64) -> Value {
    let iso = ms_to_iso(created_ms);
    json!({
        "id": u.id,
        "email": u.email,
        "name": u.name,
        "isAdmin": u.is_admin,
        "profileImagePath": u.profile_image_path,
        "profileChangedAt": iso,
        "avatarColor": sanitize_avatar_color(&u.avatar_color),
        "clusterGroupId": null,
        "storageLabel": u.is_admin.then_some("admin"),
        "shouldChangePassword": u.should_change_password,
        "createdAt": iso,
        "deletedAt": null,
        "updatedAt": iso,
        "oauthId": "",
        "quotaSizeInBytes": u.quota_size_in_bytes,
        "quotaUsageInBytes": u.quota_usage_in_bytes,
        "status": "active",
        "license": null
    })
}

pub fn guess_mime_from_filename(name: &str, asset_type: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".heic") {
        "image/heic"
    } else if lower.ends_with(".heif") {
        "image/heif"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".avif") {
        "image/avif"
    } else if lower.ends_with(".dng") {
        "image/x-adobe-dng"
    } else if lower.ends_with(".mov") {
        "video/quicktime"
    } else if lower.ends_with(".mp4") || lower.ends_with(".m4v") {
        "video/mp4"
    } else if lower.ends_with(".webm") {
        "video/webm"
    } else if asset_type == "VIDEO" {
        "video/mp4"
    } else {
        "image/jpeg"
    }
}

pub fn raw_asset_to_openapi_json(a: &RawSyncAsset, owner: Option<(&UserDto, i64)>) -> Value {
    let taken_iso = ms_to_iso(a.taken_at);
    let created_iso = ms_to_iso(a.created_at);
    let vis = match a.visibility.as_str() {
        "archive" | "hidden" | "locked" => a.visibility.as_str(),
        _ => "timeline",
    };
    let owner_obj = owner.map(|(u, cms)| {
        let u_iso = ms_to_iso(cms);
        json!({
            "id": u.id,
            "name": u.name,
            "email": u.email,
            "profileImagePath": u.profile_image_path,
            "avatarColor": sanitize_avatar_color(&u.avatar_color),
            "profileChangedAt": u_iso
        })
    });

    json!({
        "id": a.id,
        "deviceAssetId": a.id,
        "ownerId": a.owner_id,
        "owner": owner_obj,
        "deviceId": "immich-rust",
        "libraryId": null,
        "type": a.asset_type,
        "originalPath": a.original_path,
        "originalFileName": a.original_file_name,
        "originalMimeType": guess_mime_from_filename(&a.original_file_name, &a.asset_type),
        "thumbhash": null,
        "fileCreatedAt": taken_iso,
        "fileModifiedAt": taken_iso,
        "localDateTime": taken_iso,
        "createdAt": created_iso,
        "updatedAt": created_iso,
        "isFavorite": a.is_favorite,
        "isArchived": vis == "archive",
        "isTrashed": a.status == "trashed",
        "isOffline": false,
        "hasMetadata": true,
        "visibility": vis,
        "duration": parse_duration_secs_opt(&a.duration, &a.asset_type),
        "livePhotoVideoId": a.live_photo_video_id,
        "people": [],
        "unassignedFaces": [],
        "checksum": checksum_hex_to_base64(&a.checksum_hex),
        "stack": null,
        "isEdited": false,
        "duplicateId": null,
        "resized": true,
        "width": (a.width > 0).then_some(a.width),
        "height": (a.height > 0).then_some(a.height),
        "tags": [],
        "exifInfo": {
            "make": a.make,
            "model": a.model,
            "exifImageWidth": (a.width > 0).then_some(a.width),
            "exifImageHeight": (a.height > 0).then_some(a.height),
            "fileSizeInByte": (a.file_size > 0).then_some(a.file_size),
            "orientation": a.orientation,
            "dateTimeOriginal": taken_iso,
            "modifyDate": taken_iso,
            "timeZone": "Asia/Jakarta",
            "lensModel": a.lens_model,
            "fNumber": a.f_number,
            "focalLength": a.focal_length,
            "iso": a.iso,
            "exposureTime": a.exposure_time,
            "fps": a.fps,
            "latitude": a.latitude,
            "longitude": a.longitude,
            "city": a.city,
            "state": a.state,
            "country": a.country,
            "description": a.description,
            "projectionType": null,
            "rating": null
        }
    })
}

pub fn album_to_openapi_json(
    al: &AlbumDto,
    owner: (&UserDto, i64),
    assets: Option<&[RawSyncAsset]>,
) -> Value {
    let c_iso = ms_to_iso(al.created_at);
    let u_iso = ms_to_iso(al.updated_at);
    let owner_iso = ms_to_iso(owner.1);
    let owner_mini = json!({
        "id": owner.0.id,
        "name": owner.0.name,
        "email": owner.0.email,
        "profileImagePath": owner.0.profile_image_path,
        "avatarColor": sanitize_avatar_color(&owner.0.avatar_color),
        "profileChangedAt": owner_iso
    });
    let assets_arr: Vec<Value> = assets
        .map(|list| {
            list.iter()
                .map(|a| raw_asset_to_openapi_json(a, Some(owner)))
                .collect()
        })
        .unwrap_or_default();

    json!({
        "id": al.id,
        "ownerId": al.owner_id,
        "owner": owner_mini,
        "albumName": al.album_name,
        "description": al.description,
        "createdAt": c_iso,
        "updatedAt": u_iso,
        "albumThumbnailAssetId": al.album_thumbnail_asset_id,
        "shared": false,
        "albumUsers": [],
        "hasSharedLink": false,
        "assets": assets_arr,
        "assetCount": al.asset_count,
        "isActivityEnabled": true,
        "order": "desc"
    })
}

pub fn default_user_preferences_json() -> Value {
    json!({
        "albums": { "defaultAssetOrder": "desc" },
        "avatar": { "color": "primary" },
        "cast": { "gCastEnabled": false },
        "download": { "archiveSize": 4294967296u64, "includeEmbeddedVideos": false },
        "emailNotifications": { "enabled": false, "albumInvite": false, "albumUpdate": false },
        "folders": { "enabled": false, "sidebarWeb": false },
        "memories": { "enabled": true, "duration": 5, "sidebarWeb": true },
        "people": { "enabled": false, "sidebarWeb": false, "updateStrategy": "default" },
        "purchase": { "showSupportBadge": false, "hideBuyButtonUntil": "2099-01-01T00:00:00.000Z" },
        "ratings": { "enabled": false },
        "sharedLinks": { "enabled": true, "sidebarWeb": true },
        "tags": { "enabled": false, "sidebarWeb": false }
    })
}

// ---------- Immich v3.3.5 / v3.4.2 JSON Lines Sync v2 (`/api/sync/stream`) ----------

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncStreamBody {
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub reset: Option<bool>,
}

fn append_sync_line(buf: &mut String, entity_type: &str, data: Value, ack_id: &str) {
    let ack = format!("{entity_type}|{ack_id}");
    if let Ok(line) = serde_json::to_string(&json!({
        "type": entity_type,
        "data": data,
        "ack": ack
    })) {
        buf.push_str(&line);
        buf.push('\n');
    }
}

pub fn build_sync_stream_response(
    store: &PhotoStore,
    auth: &AuthUser,
    body: &SyncStreamBody,
) -> Response {
    let session_key = auth
        .session_id
        .clone()
        .unwrap_or_else(|| format!("user:{}", auth.user.id));

    if body.reset == Some(true) {
        store.delete_sync_acks(&session_key, None);
    }

    let existing_acks: HashMap<String, String> =
        store.get_sync_acks(&session_key).into_iter().collect();
    let stamp = store.compute_Sync_version_stamp(&auth.user.id);
    let user_created_ms = store.get_user_created_ms(&auth.user.id);
    let user_iso = ms_to_iso(user_created_ms);

    let mut out = String::with_capacity(64 * 1024);
    if body.reset == Some(true) {
        append_sync_line(&mut out, "SyncResetV1", json!({}), "reset");
    }

    let need_assets = body.types.iter().any(|t| {
        matches!(
            t.as_str(),
            "AssetsV2" | "AssetsV1" | "AssetExifsV1" | "AlbumAssetsV1" | "AlbumAssetsV2"
        )
    });
    let all_assets = if need_assets {
        store.list_all_assets_raw(&auth.user.id)
    } else {
        Vec::new()
    };

    const SYNC_TYPES_ORDER: &[&str] = &[
        "AuthUsersV1",
        "AuthUsersV2",
        "UsersV1",
        "PartnersV1",
        "AssetsV1",
        "AssetsV2",
        "PartnerAssetsV1",
        "PartnerAssetsV2",
        "AssetExifsV1",
        "PartnerAssetExifsV1",
        "AlbumsV1",
        "AlbumsV2",
        "AlbumUsersV1",
        "AlbumAssetsV1",
        "AlbumAssetsV2",
        "AlbumAssetExifsV1",
        "AlbumToAssetsV1",
        "MemoriesV1",
        "MemoriesV2",
        "MemoryToAssetsV1",
        "MemoryToAssetsV2",
        "StacksV1",
        "PeopleV1",
        "AssetFacesV1",
        "AssetFacesV2",
        "AssetFacesV3",
        "AssetEditsV1",
        "AssetMetadataV1",
        "AssetOcrV1",
        "UserMetadataV1",
    ];
    let mut ordered_types: Vec<String> = Vec::with_capacity(body.types.len());
    for &canonical in SYNC_TYPES_ORDER {
        if body.types.iter().any(|t| t == canonical) {
            ordered_types.push(canonical.to_string());
        }
    }
    for t in &body.types {
        if !ordered_types.iter().any(|x| x == t) {
            ordered_types.push(t.clone());
        }
    }

    for req_type in &ordered_types {
        match req_type.as_str() {
            "AuthUsersV1" => {
                let target_ack = format!("AuthUserV1|{stamp}");
                if existing_acks.get("AuthUserV1") != Some(&target_ack) {
                    append_sync_line(
                        &mut out,
                        "AuthUserV1",
                        json!({
                            "id": auth.user.id,
                            "name": auth.user.name,
                            "email": auth.user.email,
                            "avatarColor": sanitize_avatar_color(&auth.user.avatar_color),
                            "deletedAt": null,
                            "hasProfileImage": !auth.user.profile_image_path.is_empty(),
                            "profileChangedAt": user_iso,
                            "isAdmin": auth.user.is_admin,
                            "pinCode": null,
                            "oauthId": null,
                            "storageLabel": auth.user.is_admin.then_some("admin"),
                            "quotaSizeInBytes": auth.user.quota_size_in_bytes,
                            "quotaUsageInBytes": auth.user.quota_usage_in_bytes
                        }),
                        &stamp,
                    );
                }
            }
            "AuthUsersV2" => {
                let target_ack = format!("AuthUserV2|{stamp}");
                if existing_acks.get("AuthUserV2") != Some(&target_ack) {
                    append_sync_line(
                        &mut out,
                        "AuthUserV2",
                        json!({
                            "id": auth.user.id,
                            "name": auth.user.name,
                            "email": auth.user.email,
                            "avatarColor": sanitize_avatar_color(&auth.user.avatar_color),
                            "deletedAt": null,
                            "hasProfileImage": !auth.user.profile_image_path.is_empty(),
                            "profileChangedAt": user_iso,
                            "isAdmin": auth.user.is_admin,
                            "pinCode": null,
                            "storageLabel": auth.user.is_admin.then_some("admin"),
                            "quotaSizeInBytes": auth.user.quota_size_in_bytes,
                            "quotaUsageInBytes": auth.user.quota_usage_in_bytes,
                            "oauthId": null
                        }),
                        &stamp,
                    );
                }
            }
            "UsersV1" => {
                let target_ack = format!("UserV1|{stamp}");
                if existing_acks.get("UserV1") != Some(&target_ack) {
                    for (u, cms) in store.list_all_users() {
                        append_sync_line(
                            &mut out,
                            "UserV1",
                            json!({
                                "id": u.id,
                                "name": u.name,
                                "email": u.email,
                                "avatarColor": sanitize_avatar_color(&u.avatar_color),
                                "deletedAt": null,
                                "hasProfileImage": !u.profile_image_path.is_empty(),
                                "profileChangedAt": ms_to_iso(cms)
                            }),
                            &stamp,
                        );
                    }
                }
            }
            "AssetsV2" | "AssetsV1" => {
                let etype = if req_type == "AssetsV1" {
                    "AssetV1"
                } else {
                    "AssetV2"
                };
                let target_ack = format!("{etype}|{stamp}");
                if existing_acks.get(etype) != Some(&target_ack) {
                    for a in &all_assets {
                        let taken_iso = ms_to_iso(a.taken_at);
                        let created_iso = ms_to_iso(a.created_at);
                        let del_iso = if a.status == "trashed" {
                            Some(ms_to_iso(a.deleted_at.unwrap_or(a.created_at)))
                        } else {
                            None
                        };
                        let vis = match a.visibility.as_str() {
                            "archive" | "hidden" | "locked" => a.visibility.as_str(),
                            _ => "timeline",
                        };
                        append_sync_line(
                            &mut out,
                            etype,
                            json!({
                                "id": a.id,
                                "ownerId": a.owner_id,
                                "originalFileName": a.original_file_name,
                                "thumbhash": null,
                                "checksum": checksum_hex_to_base64(&a.checksum_hex),
                                "fileCreatedAt": taken_iso,
                                "fileModifiedAt": taken_iso,
                                "createdAt": created_iso,
                                "localDateTime": taken_iso,
                                "duration": parse_duration_secs_opt(&a.duration, &a.asset_type),
                                "type": a.asset_type,
                                "deletedAt": del_iso,
                                "isFavorite": a.is_favorite,
                                "visibility": vis,
                                "livePhotoVideoId": a.live_photo_video_id,
                                "stackId": null,
                                "libraryId": null,
                                "width": (a.width > 0).then_some(a.width),
                                "height": (a.height > 0).then_some(a.height),
                                "isEdited": false
                            }),
                            &stamp,
                        );
                    }
                    // Emit SyncAckV1 checkpoint even if 0 assets
                    if all_assets.is_empty() {
                        let _ = serde_json::to_string(&json!({
                            "type": "SyncAckV1",
                            "data": {},
                            "ack": target_ack
                        }))
                        .map(|l| {
                            out.push_str(&l);
                            out.push('\n');
                        });
                    }
                }
            }
            "AssetExifsV1" => {
                let target_ack = format!("AssetExifV1|{stamp}");
                if existing_acks.get("AssetExifV1") != Some(&target_ack) {
                    for a in &all_assets {
                        let taken_iso = ms_to_iso(a.taken_at);
                        append_sync_line(
                            &mut out,
                            "AssetExifV1",
                            json!({
                                "assetId": a.id,
                                "description": a.description,
                                "exifImageWidth": (a.width > 0).then_some(a.width),
                                "exifImageHeight": (a.height > 0).then_some(a.height),
                                "fileSizeInByte": (a.file_size > 0).then_some(a.file_size),
                                "orientation": a.orientation,
                                "dateTimeOriginal": taken_iso,
                                "modifyDate": taken_iso,
                                "timeZone": "Asia/Jakarta",
                                "latitude": a.latitude,
                                "longitude": a.longitude,
                                "projectionType": null,
                                "city": a.city,
                                "state": a.state,
                                "country": a.country,
                                "make": a.make,
                                "model": a.model,
                                "lensModel": a.lens_model,
                                "fNumber": a.f_number,
                                "focalLength": a.focal_length,
                                "iso": a.iso,
                                "exposureTime": a.exposure_time,
                                "profileDescription": null,
                                "rating": null,
                                "fps": a.fps
                            }),
                            &stamp,
                        );
                    }
                }
            }
            "AlbumsV1" | "AlbumsV2" => {
                let etype = if req_type == "AlbumsV1" {
                    "AlbumV1"
                } else {
                    "AlbumV2"
                };
                let target_ack = format!("{etype}|{stamp}");
                if existing_acks.get(etype) != Some(&target_ack) {
                    let albums = store.list_albums(&auth.user.id);
                    for al in albums {
                        append_sync_line(
                            &mut out,
                            etype,
                            json!({
                                "id": al.id,
                                "ownerId": al.owner_id,
                                "name": al.album_name,
                                "description": al.description,
                                "createdAt": ms_to_iso(al.created_at),
                                "updatedAt": ms_to_iso(al.updated_at),
                                "thumbnailAssetId": al.album_thumbnail_asset_id,
                                "isActivityEnabled": true,
                                "order": "desc"
                            }),
                            &stamp,
                        );
                    }
                }
            }
            "AlbumUsersV1" => {
                let target_ack = format!("AlbumUserV1|{stamp}");
                if existing_acks.get("AlbumUserV1") != Some(&target_ack) {
                    for al in store.list_albums(&auth.user.id) {
                        append_sync_line(
                            &mut out,
                            "AlbumUserV1",
                            json!({
                                "albumId": al.id,
                                "userId": al.owner_id,
                                "role": "owner"
                            }),
                            &stamp,
                        );
                    }
                }
            }
            "AlbumToAssetsV1" => {
                let target_ack = format!("AlbumToAssetV1|{stamp}");
                if existing_acks.get("AlbumToAssetV1") != Some(&target_ack) {
                    for (album_id, asset_id) in store.list_album_asset_pairs(&auth.user.id) {
                        append_sync_line(
                            &mut out,
                            "AlbumToAssetV1",
                            json!({
                                "albumId": album_id,
                                "assetId": asset_id
                            }),
                            &stamp,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    append_sync_line(&mut out, "SyncCompleteV1", json!({}), &now_ms().to_string());

    let mut resp = Response::new(Body::from(out));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/jsonlines+json; charset=utf-8"),
    );
    resp
}

// ---------- Timeline Buckets (`/api/timeline/buckets` & `/api/timeline/bucket`) ----------

fn filter_timeline_assets<'a>(
    all: &'a [RawSyncAsset],
    query: &HashMap<String, String>,
    album_ids_filter: Option<&[String]>,
) -> Vec<&'a RawSyncAsset> {
    let want_trashed = query
        .get("isTrashed")
        .is_some_and(|v| v == "true" || v == "1");
    let want_fav = query
        .get("isFavorite")
        .is_some_and(|v| v == "true" || v == "1");
    let vis_filter = query.get("visibility").map(String::as_str);

    let mut filtered: Vec<&RawSyncAsset> = all
        .iter()
        .filter(|a| {
            if want_trashed {
                if a.status != "trashed" {
                    return false;
                }
            } else if a.status != "active" {
                return false;
            }
            if let Some(allowed_ids) = album_ids_filter {
                if !allowed_ids.iter().any(|x| x == &a.id) {
                    return false;
                }
            } else if !want_trashed && !want_fav {
                let expected_vis = vis_filter.unwrap_or("timeline");
                if a.visibility != expected_vis {
                    return false;
                }
            }
            if want_fav && !a.is_favorite {
                return false;
            }
            true
        })
        .collect();

    let asc = query
        .get("order")
        .is_some_and(|o| o.eq_ignore_ascii_case("asc"));
    if asc {
        filtered.sort_by_key(|a| a.taken_at);
    }
    filtered
}

pub fn build_timeline_buckets(
    store: &PhotoStore,
    owner_id: &str,
    query: &HashMap<String, String>,
) -> Response {
    let all = store.list_all_assets_raw(owner_id);
    let album_filter = query
        .get("albumId")
        .filter(|s| !s.is_empty())
        .map(|aid| store.list_album_asset_ids(aid));
    let filtered = filter_timeline_assets(&all, query, album_filter.as_deref());

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for a in filtered {
        let bk = ms_to_month_bucket(a.taken_at);
        *counts.entry(bk).or_insert(0) += 1;
    }

    let asc = query
        .get("order")
        .is_some_and(|o| o.eq_ignore_ascii_case("asc"));
    let mut list: Vec<Value> = if asc {
        counts
            .into_iter()
            .map(|(tb, c)| json!({ "timeBucket": tb, "count": c }))
            .collect()
    } else {
        counts
            .into_iter()
            .rev()
            .map(|(tb, c)| json!({ "timeBucket": tb, "count": c }))
            .collect()
    };
    if list.is_empty() {
        list = Vec::new();
    }
    Json(list).into_response()
}

pub fn build_timeline_bucket_detail(
    store: &PhotoStore,
    owner_id: &str,
    query: &HashMap<String, String>,
) -> Response {
    let target_bucket = query.get("timeBucket").cloned().unwrap_or_default();
    let target_prefix = target_bucket.get(..7).unwrap_or("");
    let all = store.list_all_assets_raw(owner_id);
    let album_filter = query
        .get("albumId")
        .filter(|s| !s.is_empty())
        .map(|aid| store.list_album_asset_ids(aid));
    let filtered: Vec<&RawSyncAsset> = filter_timeline_assets(&all, query, album_filter.as_deref())
        .into_iter()
        .filter(|a| {
            let bk = ms_to_month_bucket(a.taken_at);
            target_prefix.is_empty() || bk.starts_with(target_prefix)
        })
        .collect();

    let n = filtered.len();
    let mut ids = Vec::with_capacity(n);
    let mut owner_ids = Vec::with_capacity(n);
    let mut ratios = Vec::with_capacity(n);
    let mut is_fav = Vec::with_capacity(n);
    let mut vis_arr = Vec::with_capacity(n);
    let mut is_trashed = Vec::with_capacity(n);
    let mut is_image = Vec::with_capacity(n);
    let mut thumbhash = Vec::with_capacity(n);
    let mut created_at = Vec::with_capacity(n);
    let mut file_created_at = Vec::with_capacity(n);
    let mut local_offset_hours = Vec::with_capacity(n);
    let mut duration = Vec::with_capacity(n);
    let mut projection_type = Vec::with_capacity(n);
    let mut live_photo_id = Vec::with_capacity(n);
    let mut city = Vec::with_capacity(n);
    let mut country = Vec::with_capacity(n);
    let mut latitude = Vec::with_capacity(n);
    let mut longitude = Vec::with_capacity(n);

    for a in filtered {
        ids.push(a.id.clone());
        owner_ids.push(a.owner_id.clone());
        let r = if a.width > 0 && a.height > 0 {
            (a.width as f64) / (a.height as f64)
        } else {
            1.0
        };
        ratios.push(r);
        is_fav.push(a.is_favorite);
        let v = match a.visibility.as_str() {
            "archive" | "hidden" | "locked" => a.visibility.clone(),
            _ => "timeline".to_string(),
        };
        vis_arr.push(v);
        is_trashed.push(a.status == "trashed");
        is_image.push(a.asset_type == "IMAGE");
        thumbhash.push(Value::Null);
        created_at.push(ms_to_iso(a.created_at));
        file_created_at.push(ms_to_iso(a.taken_at));
        local_offset_hours.push(7);
        duration.push(parse_duration_secs_opt(&a.duration, &a.asset_type));
        projection_type.push(Value::Null);
        live_photo_id.push(a.live_photo_video_id.clone());
        city.push(a.city.clone());
        country.push(a.country.clone());
        latitude.push(a.latitude);
        longitude.push(a.longitude);
    }

    Json(json!({
        "id": ids,
        "ownerId": owner_ids,
        "ratio": ratios,
        "isFavorite": is_fav,
        "visibility": vis_arr,
        "isTrashed": is_trashed,
        "isImage": is_image,
        "thumbhash": thumbhash,
        "createdAt": created_at,
        "fileCreatedAt": file_created_at,
        "localOffsetHours": local_offset_hours,
        "duration": duration,
        "projectionType": projection_type,
        "livePhotoVideoId": live_photo_id,
        "city": city,
        "country": country,
        "latitude": latitude,
        "longitude": longitude
    }))
    .into_response()
}
