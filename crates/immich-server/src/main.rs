#![recursion_limit = "512"]

mod db;
mod http_range;
mod media;
mod mobile_compat;

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, State},
    http::{HeaderMap, HeaderValue, Request, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, delete, get, post, put},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64_URL};
use db::{AssetQuery, AuthUser, PhotoStore, now_ms, resolve_library_path};
use http_range::serve_file_with_range;
use immich_core::{
    AdminSignUpRequest, BulkActionRequest, CreateAlbumRequest, ExifDto, LoginRequest,
    LoginResponse, UpdateAssetRequest, UpdateProfileRequest, UploadAssetResponse, format_bytes,
};
use media::{
    MediaJob, classify_extension, collect_system_telemetry, delete_physical_asset_files,
    extract_exif_from_file, generate_rust_image_derivatives, is_pure_rust_image_ext,
    make_sharded_rel_dir, start_media_worker,
};
use mobile_compat::{
    SyncStreamBody, album_to_openapi_json, build_sync_stream_response,
    build_timeline_bucket_detail, build_timeline_buckets, default_user_preferences_json,
    is_mobile_or_api_client, ms_to_iso, normalize_checksum_to_hex, parse_client_app_version,
    parse_flexible_timestamp_ms, raw_asset_to_openapi_json, user_to_openapi_json,
};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Value, json};
use sha1::{Digest as _, Sha1};
use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

#[derive(Clone)]
struct AppState {
    store: PhotoStore,
    library_root: PathBuf,
    dist_dir: PathBuf,
    worker_tx: mpsc::Sender<MediaJob>,
}

fn generate_random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    B64_URL.encode(bytes)
}

fn verify_bcrypt_any(password: &str, pw_hash: &str) -> bool {
    let trimmed = pw_hash.trim();
    if trimmed.is_empty() {
        return false;
    }
    let normalized = if let Some(rest) = trimmed.strip_prefix("$2y$") {
        format!("$2b${rest}")
    } else if let Some(rest) = trimmed.strip_prefix("$2a$") {
        format!("$2b${rest}")
    } else {
        trimmed.to_string()
    };
    bcrypt::verify(password, &normalized).unwrap_or(false)
}

fn extract_raw_token(headers: &HeaderMap, query: Option<&HashMap<String, String>>) -> Option<String> {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(tok) = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
        {
            let clean = tok.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    for hdr_name in ["x-immich-user-token", "x-immich-session-token", "x-api-key"] {
        if let Some(val) = headers.get(hdr_name).and_then(|v| v.to_str().ok()) {
            let clean = val.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_hdr.split(';') {
            let trimmed = part.trim();
            if let Some(val) = trimmed.strip_prefix("immich_access_token=") {
                let clean = val.trim();
                if !clean.is_empty() {
                    return Some(clean.to_string());
                }
            }
        }
    }
    if let Some(q) = query
        && let Some(tok) = q
            .get("apiKey")
            .or_else(|| q.get("sessionKey"))
            .or_else(|| q.get("token"))
            .or_else(|| q.get("key"))
    {
        let clean = tok.trim();
        if !clean.is_empty() {
            return Some(clean.to_string());
        }
    }
    None
}

fn unauthorized_json(msg: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "message": msg,
            "error": "Unauthorized",
            "statusCode": 401
        })),
    )
        .into_response()
}

fn require_auth(
    st: &AppState,
    headers: &HeaderMap,
    query: Option<&HashMap<String, String>>,
) -> Result<AuthUser, Response> {
    let Some(raw) = extract_raw_token(headers, query) else {
        return Err(unauthorized_json(
            "Sesi tidak ditemukan. Silakan masuk terlebih dahulu.",
        ));
    };
    st.store
        .authenticate_token(&raw)
        .ok_or_else(|| unauthorized_json("Sesi telah berakhir. Silakan masuk kembali."))
}

fn parse_user_agent(headers: &HeaderMap) -> (String, String) {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let ual = ua.to_ascii_lowercase();
    let os = if ual.contains("iphone") || ual.contains("ipad") || ual.contains("ios") {
        "iOS"
    } else if ual.contains("android") {
        "Android"
    } else if ual.contains("windows") {
        "Windows"
    } else if ual.contains("mac os") || ual.contains("macintosh") {
        "macOS"
    } else if ual.contains("linux") {
        "Linux"
    } else {
        "Web"
    };
    let dev = if ual.contains("immich") {
        "Immich App"
    } else if ual.contains("iphone") && ual.contains("safari") && !ual.contains("crios") {
        "Mobile Safari"
    } else if ual.contains("edg/") {
        "Edge"
    } else if ual.contains("chrome") || ual.contains("crios") {
        "Chrome"
    } else if ual.contains("firefox") {
        "Firefox"
    } else if ual.contains("safari") {
        "Safari"
    } else {
        "Browser"
    };
    (dev.to_string(), os.to_string())
}

async fn log_mobile_requests(req: Request<Body>, next: Next) -> Response {
    let is_mob = is_mobile_or_api_client(req.headers());
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let ua = req
        .headers()
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let trace = is_mob
        && !path.ends_with("/thumbnail")
        && !path.ends_with("/original")
        && !path.starts_with("/assets/");
    let resp = next.run(req).await;
    if trace {
        println!(
            "[MOBILE-API] {} {} -> {} (ua={})",
            method,
            path,
            resp.status().as_u16(),
            ua
        );
    }
    resp
}

// ---------- Well-Known Discovery & Server Endpoints ----------

async fn well_known_immich() -> Json<Value> {
    Json(json!({
        "api": {
            "endpoint": "/api"
        }
    }))
}

async fn api_ping() -> Json<Value> {
    Json(json!({ "res": "pong" }))
}

async fn api_version(headers: HeaderMap) -> Json<Value> {
    let (major, minor, patch) = parse_client_app_version(&headers);
    Json(json!({
        "major": major,
        "minor": minor,
        "patch": patch,
        "prerelease": null
    }))
}

async fn api_version_history(headers: HeaderMap) -> Json<Value> {
    let (major, minor, patch) = parse_client_app_version(&headers);
    Json(json!([
        {
            "id": "00000000-0000-4000-8000-000000000001",
            "version": format!("{major}.{minor}.{patch}"),
            "createdAt": "2026-01-01T00:00:00.000Z"
        }
    ]))
}

async fn api_version_check(headers: HeaderMap) -> Json<Value> {
    let (major, minor, patch) = parse_client_app_version(&headers);
    let ver = format!("{major}.{minor}.{patch}");
    Json(json!({
        "isAvailable": false,
        "checkedAt": ms_to_iso(now_ms()),
        "serverVersion": ver,
        "releaseVersion": ver,
        "type": "stable"
    }))
}

async fn api_features() -> Json<Value> {
    Json(json!({
        "smartSearch": false,
        "facialRecognition": false,
        "duplicateDetection": true,
        "map": true,
        "reverseGeocoding": false,
        "import": true,
        "sidecar": true,
        "search": true,
        "trash": true,
        "oauth": false,
        "oauthAutoLaunch": false,
        "passwordLogin": true,
        "configFile": false,
        "email": false,
        "ocr": false
    }))
}

async fn api_config(State(st): State<AppState>) -> Json<Value> {
    let initialized = st.store.user_count() > 0;
    let ext_domain = env::var("IMMICH_EXTERNAL_DOMAIN").unwrap_or_default();
    Json(json!({
        "loginPageMessage": "",
        "trashDays": 30,
        "userDeleteDelay": 7,
        "oauthButtonText": "",
        "isInitialized": initialized,
        "isOnboarded": initialized,
        "externalDomain": ext_domain,
        "publicUsers": true,
        "mapDarkStyleUrl": "https://tiles.immich.cloud/v1/style/dark.json",
        "mapLightStyleUrl": "https://tiles.immich.cloud/v1/style/light.json",
        "maintenanceMode": false,
        "minFaces": 3
    }))
}

async fn api_theme() -> Json<Value> {
    Json(json!({ "customCss": "" }))
}

async fn api_media_types() -> Json<Value> {
    Json(json!({
        "video": [".3gp", ".avi", ".flv", ".insv", ".m2ts", ".m4v", ".mkv", ".mov", ".mp4", ".mpg", ".mts", ".webm", ".wmv"],
        "image": [".avif", ".bmp", ".dng", ".gif", ".heic", ".heif", ".insp", ".jpe", ".jpeg", ".jpg", ".nef", ".orf", ".png", ".raf", ".raw", ".rw2", ".svg", ".tif", ".tiff", ".webp"],
        "sidecar": [".xmp"]
    }))
}

async fn api_apk_links() -> Json<Value> {
    Json(json!({
        "arm64v8a": "https://github.com/immich-app/immich/releases/latest",
        "armeabiv7a": "https://github.com/immich-app/immich/releases/latest",
        "universal": "https://github.com/immich-app/immich/releases/latest",
        "x86_64": "https://github.com/immich-app/immich/releases/latest"
    }))
}

async fn api_license_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "message": "License not found", "statusCode": 404 })),
    )
        .into_response()
}

async fn api_about(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    let (maj, min, pat) = parse_client_app_version(&headers);
    let ver_url = env::var("IMMICH_EXTERNAL_DOMAIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "https://github.com/immich-app/immich".to_string());
    Json(json!({
        "version": format!("v{maj}.{min}.{pat}"),
        "versionUrl": ver_url,
        "licensed": false,
        "build": "rust-musl-static",
        "engine": "Axum + SQLite WAL + Leptos WASM"
    }))
    .into_response()
}

async fn api_storage(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let tel = collect_system_telemetry(&st.store, &auth.user.id, &st.library_root);
    let pct = if tel.disk_total_bytes > 0 {
        ((tel.disk_used_bytes as f64 / tel.disk_total_bytes as f64) * 100.0).round()
    } else {
        0.0
    };
    Json(json!({
        "diskSize": format_bytes(tel.disk_total_bytes),
        "diskUse": format_bytes(tel.disk_used_bytes),
        "diskAvailable": format_bytes(tel.disk_available_bytes),
        "diskSizeRaw": tel.disk_total_bytes,
        "diskUseRaw": tel.disk_used_bytes,
        "diskAvailableRaw": tel.disk_available_bytes,
        "diskUsagePercentage": pct
    }))
    .into_response()
}

async fn api_server_statistics(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let counts = st.store.get_media_counts(&auth.user.id);
    Json(json!({
        "photos": counts.photos,
        "videos": counts.videos,
        "usage": counts.media_bytes,
        "usagePhotos": counts.media_bytes,
        "usageVideos": 0,
        "usageByUser": [
            {
                "userId": auth.user.id,
                "userName": auth.user.name,
                "photos": counts.photos,
                "videos": counts.videos,
                "usage": counts.media_bytes,
                "usagePhotos": counts.media_bytes,
                "usageVideos": 0,
                "quotaSizeInBytes": auth.user.quota_size_in_bytes
            }
        ]
    }))
    .into_response()
}

async fn api_telemetry(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let tel = collect_system_telemetry(&st.store, &auth.user.id, &st.library_root);
    Json(tel).into_response()
}

// ---------- Auth & Profile Endpoints ----------

async fn api_admin_sign_up(
    State(st): State<AppState>,
    Json(req): Json<AdminSignUpRequest>,
) -> Response {
    if st.store.user_count() > 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "message": "Server sudah memiliki akun admin.",
                "statusCode": 400
            })),
        )
            .into_response();
    }
    let clean_email = req.email.trim();
    if !clean_email.contains('@') || clean_email.len() < 4 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "message": "Format email tidak valid.", "statusCode": 400 })),
        )
            .into_response();
    }
    if req.password.len() < 6 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "message": "Kata sandi minimal 6 karakter.", "statusCode": 400 })),
        )
            .into_response();
    }
    let pw_hash = match bcrypt::hash(&req.password, 10) {
        Ok(h) => h,
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "message": "Gagal mengenkripsi kata sandi.", "statusCode": 500 })),
            )
                .into_response();
        }
    };
    match st.store.create_user(clean_email, &pw_hash, &req.name, true) {
        Ok(u) => {
            let cms = st.store.get_user_created_ms(&u.id);
            (StatusCode::CREATED, Json(user_to_openapi_json(&u, cms))).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "message": e.to_string(), "statusCode": 400 })),
        )
            .into_response(),
    }
}

async fn api_login(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Response {
    let clean_email = req.email.trim();
    let Some((user, pw_hash)) = st.store.find_user_by_email(clean_email) else {
        return unauthorized_json("Email atau kata sandi salah.");
    };
    if !verify_bcrypt_any(&req.password, &pw_hash) {
        return unauthorized_json("Email atau kata sandi salah.");
    }

    let token = generate_random_token();
    let (dev, os) = parse_user_agent(&headers);
    if let Err(e) = st.store.create_session(&user.id, &token, &dev, &os) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "message": format!("Gagal membuat sesi: {e}"), "statusCode": 500 })),
        )
            .into_response();
    }

    let body = LoginResponse {
        access_token: token.clone(),
        user_id: user.id,
        user_email: user.email,
        name: user.name,
        is_admin: user.is_admin,
        profile_image_path: user.profile_image_path,
        should_change_password: false,
        is_onboarded: true,
    };
    let mut resp = (StatusCode::CREATED, Json(body)).into_response();
    let cookie1 = format!(
        "immich_access_token={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=34560000"
    );
    let cookie2 = "immich_is_authenticated=true; Path=/; SameSite=Lax; Max-Age=34560000";
    let cookie3 = "immich_auth_type=password; Path=/; HttpOnly; SameSite=Lax; Max-Age=34560000";
    for c in [cookie1.as_str(), cookie2, cookie3] {
        if let Ok(v) = HeaderValue::from_str(c) {
            resp.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    resp
}

async fn api_logout(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(tok) = extract_raw_token(&headers, None) {
        st.store.delete_session_by_token(&tok);
    }
    let mut resp = Json(json!({ "successful": true, "redirectUri": "/auth/login" })).into_response();
    for clr in [
        "immich_access_token=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
        "immich_is_authenticated=; Path=/; SameSite=Lax; Max-Age=0",
        "immich_auth_type=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
    ] {
        if let Ok(v) = HeaderValue::from_str(clr) {
            resp.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    resp
}

async fn api_validate_token(State(st): State<AppState>, headers: HeaderMap) -> Response {
    match require_auth(&st, &headers, None) {
        Ok(_) => Json(json!({ "authStatus": true })).into_response(),
        Err(e) => e,
    }
}

async fn api_auth_status(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    Json(json!({
        "isElevated": true,
        "pinCode": false,
        "password": true,
        "pinCodeChangeDate": null
    }))
    .into_response()
}

async fn api_no_content_authed(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn api_users_me(State(st): State<AppState>, headers: HeaderMap) -> Response {
    match require_auth(&st, &headers, None) {
        Ok(auth) => {
            let cms = st.store.get_user_created_ms(&auth.user.id);
            Json(user_to_openapi_json(&auth.user, cms)).into_response()
        }
        Err(e) => e,
    }
}

async fn api_users_list(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    let list: Vec<Value> = st
        .store
        .list_all_users()
        .into_iter()
        .map(|(u, cms)| user_to_openapi_json(&u, cms))
        .collect();
    Json(list).into_response()
}

async fn api_user_by_id(
    State(st): State<AppState>,
    AxumPath(uid): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    match st.store.get_user_by_id(&uid) {
        Some((u, _)) => {
            let cms = st.store.get_user_created_ms(&u.id);
            Json(user_to_openapi_json(&u, cms)).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn api_get_preferences(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let mut base = default_user_preferences_json();
    if let Some(saved) = st.store.get_user_prefs(&auth.user.id)
        && let Ok(Value::Object(saved_map)) = serde_json::from_str::<Value>(&saved)
        && let Some(base_map) = base.as_object_mut()
    {
        for (k, v) in saved_map {
            base_map.insert(k, v);
        }
    }
    Json(base).into_response()
}

async fn api_put_preferences(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(patch_val): Json<Value>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let mut base = default_user_preferences_json();
    if let Some(saved) = st.store.get_user_prefs(&auth.user.id)
        && let Ok(Value::Object(saved_map)) = serde_json::from_str::<Value>(&saved)
        && let Some(base_map) = base.as_object_mut()
    {
        for (k, v) in saved_map {
            base_map.insert(k, v);
        }
    }
    if let Value::Object(patch_map) = patch_val
        && let Some(base_map) = base.as_object_mut()
    {
        for (k, v) in patch_map {
            base_map.insert(k, v);
        }
    }
    if let Ok(s) = serde_json::to_string(&base) {
        st.store.save_user_prefs(&auth.user.id, &s);
    }
    Json(base).into_response()
}

async fn api_onboarding(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    Json(json!({ "isOnboarded": true })).into_response()
}

async fn api_update_me(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateProfileRequest>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let mut new_hash_opt: Option<String> = None;
    if let Some(ref npw) = req.new_password
        && !npw.trim().is_empty()
    {
        if npw.len() < 6 {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "message": "Kata sandi baru minimal 6 karakter." })),
            )
                .into_response();
        }
        let cur = req.current_password.as_deref().unwrap_or("");
        if !verify_bcrypt_any(cur, &auth.password_hash) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "message": "Kata sandi saat ini tidak sesuai." })),
            )
                .into_response();
        }
        match bcrypt::hash(npw, 10) {
            Ok(h) => new_hash_opt = Some(h),
            Err(_) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "message": "Gagal mengenkripsi kata sandi." })),
                )
                    .into_response();
            }
        }
    }

    if let Err(e) =
        st.store
            .update_user_profile(&auth.user.id, req.name.as_deref(), new_hash_opt.as_deref())
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "message": e.to_string() })),
        )
            .into_response();
    }
    match st.store.get_user_by_id(&auth.user.id) {
        Some((u, _)) => {
            let cms = st.store.get_user_created_ms(&u.id);
            Json(user_to_openapi_json(&u, cms)).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn api_user_profile_image(
    State(st): State<AppState>,
    AxumPath(user_id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = require_auth(&st, &headers, Some(&query)) {
        return e;
    }
    let Some((user, _)) = st.store.get_user_by_id(&user_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if user.profile_image_path.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(full) = resolve_library_path(&st.library_root, &user.profile_image_path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    serve_file_with_range(&full, &headers, "private, max-age=3600", None).await
}

async fn api_list_sessions(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let list = st
        .store
        .list_sessions(&auth.user.id, auth.session_id.as_deref());
    if is_mobile_or_api_client(&headers) {
        let oa: Vec<Value> = list
            .into_iter()
            .map(|s| {
                let iso = ms_to_iso(s.created_at);
                json!({
                    "id": s.id,
                    "createdAt": iso,
                    "updatedAt": iso,
                    "current": s.current,
                    "deviceType": s.device_type,
                    "deviceOS": s.device_os,
                    "appVersion": s.app_version,
                    "expiresAt": null,
                    "isPendingSyncReset": false
                })
            })
            .collect();
        return Json(oa).into_response();
    }
    Json(list).into_response()
}

async fn api_delete_session(
    State(st): State<AppState>,
    AxumPath(sid): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    st.store.delete_session_by_id(&auth.user.id, &sid);
    if is_mobile_or_api_client(&headers) {
        return StatusCode::NO_CONTENT.into_response();
    }
    Json(json!({ "ok": true })).into_response()
}

async fn api_list_keys(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    Json(st.store.list_api_keys(&auth.user.id)).into_response()
}

#[derive(Deserialize)]
struct CreateKeyBody {
    name: String,
}

async fn api_create_key(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateKeyBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let secret = generate_random_token();
    match st.store.create_api_key(&auth.user.id, &body.name, &secret) {
        Ok(dto) => Json(dto).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "message": e.to_string() })),
        )
            .into_response(),
    }
}

async fn api_delete_key(
    State(st): State<AppState>,
    AxumPath(kid): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    st.store.delete_api_key(&auth.user.id, &kid);
    Json(json!({ "ok": true })).into_response()
}

// ---------- Immich v3 Sync Stream & Timeline Endpoints ----------

async fn api_sync_stream(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SyncStreamBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let store = st.store.clone();
    tokio::task::spawn_blocking(move || build_sync_stream_response(&store, &auth, &body))
        .await
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn api_sync_ack_get(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let skey = auth
        .session_id
        .unwrap_or_else(|| format!("user:{}", auth.user.id));
    let acks: Vec<Value> = st
        .store
        .get_sync_acks(&skey)
        .into_iter()
        .map(|(t, a)| json!({ "type": t, "ack": a }))
        .collect();
    Json(acks).into_response()
}

#[derive(Deserialize, Default)]
struct SyncAckSetBody {
    #[serde(default)]
    acks: Vec<Value>,
}

async fn api_sync_ack_post(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SyncAckSetBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let skey = auth
        .session_id
        .unwrap_or_else(|| format!("user:{}", auth.user.id));
    let mut parsed = Vec::with_capacity(body.acks.len());
    for item in body.acks {
        if let Some(s) = item.as_str() {
            parsed.push(s.to_string());
        } else if let Some(s) = item.get("ack").and_then(Value::as_str) {
            parsed.push(s.to_string());
        }
    }
    st.store.set_sync_acks(&skey, &parsed);
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize, Default)]
struct SyncAckDeleteBody {
    #[serde(default)]
    types: Option<Vec<String>>,
}

async fn api_sync_ack_delete(
    State(st): State<AppState>,
    headers: HeaderMap,
    body_opt: Option<Json<SyncAckDeleteBody>>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let skey = auth
        .session_id
        .unwrap_or_else(|| format!("user:{}", auth.user.id));
    let types = body_opt.and_then(|Json(b)| b.types);
    st.store.delete_sync_acks(&skey, types.as_deref());
    StatusCode::NO_CONTENT.into_response()
}

async fn api_timeline_buckets(
    State(st): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let auth = match require_auth(&st, &headers, Some(&query)) {
        Ok(u) => u,
        Err(e) => return e,
    };
    build_timeline_buckets(&st.store, &auth.user.id, &query)
}

async fn api_timeline_bucket(
    State(st): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let auth = match require_auth(&st, &headers, Some(&query)) {
        Ok(u) => u,
        Err(e) => return e,
    };
    build_timeline_bucket_detail(&st.store, &auth.user.id, &query)
}

// ---------- Asset Listing, Search, Detail, Media Streaming & Upload ----------

async fn api_list_assets(
    State(st): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let auth = match require_auth(&st, &headers, Some(&query)) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let view = query
        .get("view")
        .cloned()
        .unwrap_or_else(|| "timeline".to_string());
    let search = query
        .get("q")
        .or_else(|| query.get("query"))
        .cloned()
        .unwrap_or_default();
    let camera = query.get("camera").cloned().unwrap_or_default();
    let city = query.get("city").cloned().unwrap_or_default();
    let offset = query
        .get("offset")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let limit = query
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(180);
    let include_exif = query.get("exif").map(String::as_str) == Some("1");

    let page = st.store.query_assets(&AssetQuery {
        owner_id: auth.user.id,
        view,
        search,
        camera,
        city,
        offset,
        limit,
        include_exif,
    });
    Json(page).into_response()
}

async fn api_get_asset(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let auth = match require_auth(&st, &headers, Some(&query)) {
        Ok(u) => u,
        Err(e) => return e,
    };
    if is_mobile_or_api_client(&headers) {
        return match st.store.get_raw_asset(&id) {
            Some(raw) => {
                let cms = st.store.get_user_created_ms(&auth.user.id);
                Json(raw_asset_to_openapi_json(&raw, Some((&auth.user, cms)))).into_response()
            }
            None => (
                StatusCode::NOT_FOUND,
                Json(json!({ "message": "Aset tidak ditemukan.", "statusCode": 404 })),
            )
                .into_response(),
        };
    }
    match st.store.get_asset_detail(&id) {
        Some(a) => Json(a).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "message": "Aset tidak ditemukan." })),
        )
            .into_response(),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FlexibleUpdateAssetBody {
    #[serde(default)]
    is_favorite: Option<bool>,
    #[serde(default)]
    is_archived: Option<bool>,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

async fn api_update_asset(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<FlexibleUpdateAssetBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let arch = body
        .is_archived
        .or_else(|| body.visibility.as_deref().map(|v| v == "archive"));
    let req = UpdateAssetRequest {
        is_favorite: body.is_favorite,
        is_archived: arch,
        description: body.description,
    };
    match st.store.update_asset_meta(&auth.user.id, &id, &req) {
        Some(a) => {
            if is_mobile_or_api_client(&headers)
                && let Some(raw) = st.store.get_raw_asset(&id)
            {
                let cms = st.store.get_user_created_ms(&auth.user.id);
                return Json(raw_asset_to_openapi_json(&raw, Some((&auth.user, cms))))
                    .into_response();
            }
            Json(a).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct OfficialPutAssetsBody {
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    is_favorite: Option<bool>,
    #[serde(default)]
    is_archived: Option<bool>,
    #[serde(default)]
    visibility: Option<String>,
}

async fn api_put_assets_official(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<OfficialPutAssetsBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let arch = body
        .is_archived
        .or_else(|| body.visibility.as_deref().map(|v| v == "archive"));
    let req = BulkActionRequest {
        ids: body.ids,
        is_favorite: body.is_favorite,
        is_archived: arch,
        ..Default::default()
    };
    let _ = st.store.bulk_update_assets(&auth.user.id, &req);
    StatusCode::NO_CONTENT.into_response()
}

async fn api_bulk_assets(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<BulkActionRequest>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let to_unlink = st.store.bulk_update_assets(&auth.user.id, &req);
    let cnt = to_unlink.len();
    if !to_unlink.is_empty() {
        let root = st.library_root.clone();
        tokio::task::spawn_blocking(move || {
            delete_physical_asset_files(&root, &to_unlink);
        });
    }
    Json(json!({ "ok": true, "deletedFiles": cnt })).into_response()
}

#[derive(Deserialize, Default)]
struct ImmichDeleteBody {
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    force: bool,
}

async fn api_delete_assets_compat(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ImmichDeleteBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let req = BulkActionRequest {
        ids: body.ids,
        trash: (!body.force).then_some(true),
        force_delete: body.force.then_some(true),
        ..Default::default()
    };
    let to_unlink = st.store.bulk_update_assets(&auth.user.id, &req);
    if !to_unlink.is_empty() {
        let root = st.library_root.clone();
        tokio::task::spawn_blocking(move || {
            delete_physical_asset_files(&root, &to_unlink);
        });
    }
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize, Default)]
struct BulkUploadCheckItem {
    id: String,
    checksum: String,
}

#[derive(Deserialize, Default)]
struct BulkUploadCheckReq {
    #[serde(default)]
    assets: Vec<BulkUploadCheckItem>,
}

async fn api_bulk_upload_check(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<BulkUploadCheckReq>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let mut results = Vec::with_capacity(body.assets.len());
    for item in body.assets {
        if let Some(hex_cs) = normalize_checksum_to_hex(&item.checksum)
            && let Some(existing) = st.store.find_by_checksum(&auth.user.id, &hex_cs)
        {
            results.push(json!({
                "id": item.id,
                "action": "reject",
                "reason": "duplicate",
                "assetId": existing.id,
                "isTrashed": existing.is_trashed
            }));
        } else {
            results.push(json!({
                "id": item.id,
                "action": "accept"
            }));
        }
    }
    Json(json!({ "results": results })).into_response()
}

async fn api_assets_exist(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    Json(json!({ "existingIds": [] })).into_response()
}

async fn api_assets_device(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    Json(json!([])).into_response()
}

async fn api_assets_statistics(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let counts = st.store.get_media_counts(&auth.user.id);
    Json(json!({
        "images": counts.photos,
        "videos": counts.videos,
        "total": counts.photos + counts.videos
    }))
    .into_response()
}

async fn api_empty_trash(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let to_unlink = st.store.empty_trash(&auth.user.id);
    let cnt = to_unlink.len();
    if !to_unlink.is_empty() {
        let root = st.library_root.clone();
        tokio::task::spawn_blocking(move || {
            delete_physical_asset_files(&root, &to_unlink);
        });
    }
    Json(json!({ "ok": true, "count": cnt })).into_response()
}

#[derive(Deserialize, Default)]
struct RestoreTrashBody {
    #[serde(default)]
    ids: Vec<String>,
}

async fn api_restore_trash_assets(
    State(st): State<AppState>,
    headers: HeaderMap,
    body_opt: Option<Json<RestoreTrashBody>>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    if let Some(Json(b)) = body_opt
        && !b.ids.is_empty()
    {
        let _ = st.store.bulk_update_assets(
            &auth.user.id,
            &BulkActionRequest {
                ids: b.ids,
                restore: Some(true),
                ..Default::default()
            },
        );
    }
    Json(json!({ "count": 0 })).into_response()
}

async fn api_asset_thumbnail(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = require_auth(&st, &headers, Some(&query)) {
        return e;
    }
    let Some(paths) = st.store.get_asset_paths(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let want_preview = matches!(
        query.get("size").map(String::as_str),
        Some("preview") | Some("fullsize")
    );
    let candidates: [Option<&str>; 3] = if want_preview {
        [
            paths.preview_path.as_deref(),
            paths.thumb_path.as_deref(),
            (paths.asset_type == "IMAGE").then_some(paths.original_path.as_str()),
        ]
    } else {
        [
            paths.thumb_path.as_deref(),
            paths.preview_path.as_deref(),
            (paths.asset_type == "IMAGE").then_some(paths.original_path.as_str()),
        ]
    };

    for cand in candidates.into_iter().flatten() {
        if let Some(full) = resolve_library_path(&st.library_root, cand)
            && tokio::fs::metadata(&full).await.is_ok_and(|m| m.is_file())
        {
            return serve_file_with_range(
                &full,
                &headers,
                "private, max-age=31536000, immutable",
                None,
            )
            .await;
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn api_asset_original(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = require_auth(&st, &headers, Some(&query)) {
        return e;
    }
    let Some(paths) = st.store.get_asset_paths(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(full) = resolve_library_path(&st.library_root, &paths.original_path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let dl = if query.get("download").map(String::as_str) == Some("0") {
        None
    } else {
        Some(paths.original_file_name.as_str())
    };
    serve_file_with_range(&full, &headers, "private, max-age=86400", dl).await
}

async fn api_asset_video_playback(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = require_auth(&st, &headers, Some(&query)) {
        return e;
    }
    let Some(paths) = st.store.get_asset_paths(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    for cand in [
        paths.encoded_video_path.as_deref(),
        Some(paths.original_path.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(full) = resolve_library_path(&st.library_root, cand)
            && tokio::fs::metadata(&full).await.is_ok_and(|m| m.is_file())
        {
            return serve_file_with_range(&full, &headers, "private, max-age=86400", None).await;
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn api_upload_asset(
    State(st): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };

    let tmp_dir = st.library_root.join("upload").join(&auth.user.id).join("tmp");
    if let Err(e) = tokio::fs::create_dir_all(&tmp_dir).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "message": format!("Gagal menyiapkan direktori unggah: {e}") })),
        )
            .into_response();
    }

    let asset_id = uuid::Uuid::new_v4().to_string();
    let tmp_path = tmp_dir.join(format!("{asset_id}.part"));
    let mut orig_filename = String::new();
    let mut client_created_ms: Option<i64> = None;
    let mut is_fav_upload = false;
    let mut file_written = false;
    let mut file_size: i64 = 0;
    let mut sha1 = Sha1::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        if matches!(name.as_str(), "assetData" | "file") {
            if let Some(fnm) = field.file_name() {
                orig_filename = fnm.to_string();
            }
            let mut out = match tokio::fs::File::create(&tmp_path).await {
                Ok(f) => f,
                Err(e) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "message": format!("Gagal membuat berkas: {e}") })),
                    )
                        .into_response();
                }
            };
            while let Ok(Some(chunk)) = field.chunk().await {
                sha1.update(&chunk);
                file_size += chunk.len() as i64;
                if let Err(e) = out.write_all(&chunk).await {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "message": format!("Gagal menulis berkas: {e}") })),
                    )
                        .into_response();
                }
            }
            let _ = out.flush().await;
            file_written = true;
        } else if name == "filename" {
            if orig_filename.is_empty()
                && let Ok(txt) = field.text().await
            {
                orig_filename = txt;
            }
        } else if matches!(name.as_str(), "fileCreatedAt" | "takenAt" | "fileModifiedAt") {
            if client_created_ms.is_none()
                && let Ok(txt) = field.text().await
            {
                client_created_ms = parse_flexible_timestamp_ms(&txt);
            }
        } else if name == "isFavorite"
            && let Ok(txt) = field.text().await
        {
            is_fav_upload = matches!(txt.trim(), "true" | "1");
        }
    }

    if !file_written || file_size <= 0 {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "message": "Tidak ada berkas foto atau video yang dikirim." })),
        )
            .into_response();
    }

    if orig_filename.trim().is_empty() {
        orig_filename = format!("IMG_{asset_id}.jpg");
    }

    let checksum_hex = hex::encode(sha1.finalize());
    if let Some(existing) = st.store.find_by_checksum(&auth.user.id, &checksum_hex) {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return (
            StatusCode::OK,
            Json(UploadAssetResponse {
                id: existing.id.clone(),
                status: "duplicate".to_string(),
                asset: Some(existing),
            }),
        )
            .into_response();
    }

    let (asset_type, ext_lower) = classify_extension(&orig_filename);
    let safe_ext = if ext_lower.is_empty() {
        if asset_type == "VIDEO" { "mp4" } else { "jpg" }
    } else {
        ext_lower.as_str()
    };

    let rel_dir = make_sharded_rel_dir("upload", &auth.user.id, &asset_id);
    let final_dir = st.library_root.join(&rel_dir);
    let _ = tokio::fs::create_dir_all(&final_dir).await;
    let orig_rel = format!("{rel_dir}/{asset_id}.{safe_ext}");
    let orig_full = st.library_root.join(&orig_rel);

    if tokio::fs::rename(&tmp_path, &orig_full).await.is_err() {
        if tokio::fs::copy(&tmp_path, &orig_full).await.is_err() {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "message": "Gagal memindahkan berkas ke pustaka." })),
            )
                .into_response();
        }
        let _ = tokio::fs::remove_file(&tmp_path).await;
    }

    let root_cl = st.library_root.clone();
    let orig_cl = orig_full.clone();
    let uid_cl = auth.user.id.clone();
    let aid_cl = asset_id.clone();
    let ext_cl = safe_ext.to_string();
    let is_img = asset_type == "IMAGE";

    let (exif_dto, taken_exif, thumb_rel, preview_rel, w, h) =
        tokio::task::spawn_blocking(move || {
            if is_img {
                let (exif_dto, taken_ms, orient) = extract_exif_from_file(&orig_cl, file_size);
                if is_pure_rust_image_ext(&ext_cl)
                    && let Ok((t_rel, p_rel, w, h)) =
                        generate_rust_image_derivatives(&orig_cl, &root_cl, &uid_cl, &aid_cl, orient)
                {
                    return (exif_dto, taken_ms, Some(t_rel), Some(p_rel), w, h);
                }
                (exif_dto, taken_ms, None, None, 0, 0)
            } else {
                (
                    ExifDto {
                        file_size_in_byte: file_size,
                        ..Default::default()
                    },
                    None,
                    None,
                    None,
                    0,
                    0,
                )
            }
        })
        .await
        .unwrap_or_default();

    let taken_at = taken_exif.or(client_created_ms).unwrap_or_else(now_ms);
    let inserted = match st.store.insert_uploaded_asset(
        &asset_id,
        &auth.user.id,
        asset_type,
        &orig_rel,
        thumb_rel.as_deref(),
        preview_rel.as_deref(),
        None,
        &orig_filename,
        taken_at,
        &checksum_hex,
        "",
        w,
        h,
        file_size,
        &exif_dto,
    ) {
        Ok(a) => a,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "message": format!("Gagal menyimpan metadata: {e}") })),
            )
                .into_response();
        }
    };

    if is_fav_upload {
        let _ = st.store.update_asset_meta(
            &auth.user.id,
            &asset_id,
            &UpdateAssetRequest {
                is_favorite: Some(true),
                ..Default::default()
            },
        );
    }

    if asset_type == "VIDEO" {
        let _ = st
            .worker_tx
            .send(MediaJob::ProcessVideo {
                asset_id: asset_id.clone(),
                owner_id: auth.user.id,
                orig_rel,
                ext_lower: safe_ext.to_string(),
            })
            .await;
    } else if !is_pure_rust_image_ext(safe_ext) {
        let _ = st
            .worker_tx
            .send(MediaJob::ProcessHeic {
                asset_id: asset_id.clone(),
                owner_id: auth.user.id,
                orig_rel,
            })
            .await;
    }

    (
        StatusCode::CREATED,
        Json(UploadAssetResponse {
            id: asset_id,
            status: "created".to_string(),
            asset: Some(inserted),
        }),
    )
        .into_response()
}

// ---------- Albums & Explore Endpoints ----------

async fn api_list_albums(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let albums = st.store.list_albums(&auth.user.id);
    if is_mobile_or_api_client(&headers) {
        let cms = st.store.get_user_created_ms(&auth.user.id);
        let oa: Vec<Value> = albums
            .iter()
            .map(|al| album_to_openapi_json(al, (&auth.user, cms), None))
            .collect();
        return Json(oa).into_response();
    }
    Json(albums).into_response()
}

async fn api_create_album(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateAlbumRequest>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    match st.store.create_album(
        &auth.user.id,
        &req.album_name,
        &req.description,
        &req.asset_ids,
    ) {
        Ok(al) => {
            if is_mobile_or_api_client(&headers) {
                let cms = st.store.get_user_created_ms(&auth.user.id);
                return (
                    StatusCode::CREATED,
                    Json(album_to_openapi_json(&al, (&auth.user, cms), None)),
                )
                    .into_response();
            }
            (StatusCode::CREATED, Json(al)).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "message": e.to_string() })),
        )
            .into_response(),
    }
}

async fn api_get_album(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let auth = match require_auth(&st, &headers, Some(&query)) {
        Ok(u) => u,
        Err(e) => return e,
    };
    if is_mobile_or_api_client(&headers) {
        let Some(al) = st
            .store
            .list_albums(&auth.user.id)
            .into_iter()
            .find(|a| a.id == id)
        else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let without_assets = query
            .get("withoutAssets")
            .is_some_and(|v| v == "true" || v == "1");
        let raw_assets = if without_assets {
            Vec::new()
        } else {
            let ids = st.store.list_album_asset_ids(&id);
            ids.into_iter()
                .filter_map(|aid| st.store.get_raw_asset(&aid))
                .collect()
        };
        let cms = st.store.get_user_created_ms(&auth.user.id);
        return Json(album_to_openapi_json(&al, (&auth.user, cms), Some(&raw_assets)))
            .into_response();
    }
    match st.store.get_album_detail(&auth.user.id, &id) {
        Some(d) => Json(d).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatchAlbumBody {
    #[serde(default)]
    album_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

async fn api_update_album(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<PatchAlbumBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    match st.store.update_album(
        &auth.user.id,
        &id,
        body.album_name.as_deref(),
        body.description.as_deref(),
    ) {
        Some(al) => {
            if is_mobile_or_api_client(&headers) {
                let cms = st.store.get_user_created_ms(&auth.user.id);
                return Json(album_to_openapi_json(&al, (&auth.user, cms), None)).into_response();
            }
            Json(al).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn api_delete_album(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    st.store.delete_album(&auth.user.id, &id);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct AlbumIdsBody {
    ids: Vec<String>,
}

async fn api_album_add_assets(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<AlbumIdsBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let added = st.store.add_assets_to_album(&auth.user.id, &id, &body.ids);
    if is_mobile_or_api_client(&headers) {
        let res: Vec<Value> = body
            .ids
            .iter()
            .map(|aid| json!({ "id": aid, "success": true }))
            .collect();
        return Json(res).into_response();
    }
    Json(json!({ "ok": true, "added": added })).into_response()
}

async fn api_album_remove_assets(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<AlbumIdsBody>,
) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    st.store
        .remove_assets_from_album(&auth.user.id, &id, &body.ids);
    if is_mobile_or_api_client(&headers) {
        let res: Vec<Value> = body
            .ids
            .iter()
            .map(|aid| json!({ "id": aid, "success": true }))
            .collect();
        return Json(res).into_response();
    }
    Json(json!({ "ok": true })).into_response()
}

async fn api_explore(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let cameras = st.store.list_camera_stats(&auth.user.id);
    let places = st.store.list_place_stats(&auth.user.id);
    let counts = st.store.get_media_counts(&auth.user.id);
    Json(json!({
        "cameras": cameras,
        "places": places,
        "photosCount": counts.photos,
        "videosCount": counts.videos,
        "livePhotosCount": counts.live_photos,
        "favoritesCount": counts.favorites,
        "archivedCount": counts.archived,
        "trashedCount": counts.trashed,
    }))
    .into_response()
}

// ---------- Auxiliary Mobile & Socket.IO Endpoints ----------

async fn api_empty_array(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    Json(json!([])).into_response()
}

async fn api_people_empty(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_auth(&st, &headers, None) {
        return e;
    }
    Json(json!({ "people": [], "total": 0, "hidden": 0, "hasNextPage": false })).into_response()
}

async fn api_map_markers(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let auth = match require_auth(&st, &headers, None) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let markers: Vec<Value> = st
        .store
        .list_all_assets_raw(&auth.user.id)
        .into_iter()
        .filter(|a| a.status == "active" && a.latitude.is_some() && a.longitude.is_some())
        .map(|a| {
            json!({
                "id": a.id,
                "lat": a.latitude,
                "lon": a.longitude,
                "city": a.city,
                "state": a.state,
                "country": a.country
            })
        })
        .collect();
    Json(markers).into_response()
}

async fn api_socketio_compat(Query(q): Query<HashMap<String, String>>) -> Response {
    if q.contains_key("sid") {
        // Engine.IO noop/ack keepalive
        "6".into_response()
    } else {
        let sid = generate_random_token();
        format!(
            "0{{\"sid\":\"{sid}\",\"upgrades\":[],\"pingInterval\":25000,\"pingTimeout\":20000,\"maxPayload\":1000000}}"
        )
        .into_response()
    }
}

// ---------- Static SPA & Hashed WASM Bundle Serving ----------

async fn static_or_spa(
    State(st): State<AppState>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let req_path = uri.path().trim_start_matches('/');
    if req_path.starts_with("api/") || req_path.starts_with(".well-known/") {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "message": "Endpoint API tidak ditemukan.", "statusCode": 404 })),
        )
            .into_response();
    }

    if !req_path.is_empty() && !req_path.contains("..") {
        let candidate = st.dist_dir.join(req_path);
        if tokio::fs::metadata(&candidate)
            .await
            .is_ok_and(|m| m.is_file())
        {
            let cache = if req_path.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "public, max-age=300"
            };
            return serve_file_with_range(&candidate, &headers, cache, None).await;
        }
    }

    let index = st.dist_dir.join("index.html");
    serve_file_with_range(&index, &headers, "no-cache", None).await
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    let data_dir = env::var("IMMICH_RUST_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/var/lib/immich-rust"));
    let library_root = env::var("IMMICH_LIBRARY_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/srv/immich-media/library"));
    let dist_dir = env::var("IMMICH_DIST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/opt/immich-rust/dist"));
    let bind_addr = env::var("IMMICH_BIND").unwrap_or_else(|_| "0.0.0.0:2283".to_string());

    let db_path = data_dir.join("immich.sqlite");
    let store = PhotoStore::open(&db_path)?;

    if args.get(1).map(String::as_str) == Some("import-pg") {
        let export_dir = args
            .get(2)
            .map(PathBuf::from)
            .context("Gunakan: immich-server import-pg <direktori-export-jsonl>")?;
        let summary = store.import_from_pg_export(&export_dir, &library_root)?;
        println!(
            "IMPORT_OK users={} sessions={} api_keys={} albums={} album_assets={} assets={}",
            summary.users,
            summary.sessions,
            summary.api_keys,
            summary.albums,
            summary.album_assets,
            summary.assets
        );
        return Ok(());
    }

    if args.get(1).map(String::as_str) == Some("create-admin") {
        let email = args
            .get(2)
            .context("Gunakan: immich-server create-admin <email> <password> [nama]")?;
        let password = args
            .get(3)
            .context("Gunakan: immich-server create-admin <email> <password> [nama]")?;
        let name = args.get(4).map(String::as_str).unwrap_or("Admin");
        let pw_hash = bcrypt::hash(password, 10).context("Gagal membuat hash bcrypt")?;
        let user = store.create_user(email, &pw_hash, name, true)?;
        println!("ADMIN_CREATED id={} email={} name={}", user.id, user.email, user.name);
        return Ok(());
    }

    if store.user_count() == 0
        && let (Ok(init_email), Ok(init_pw)) = (
            env::var("IMMICH_ADMIN_EMAIL"),
            env::var("IMMICH_ADMIN_PASSWORD"),
        )
        && !init_email.trim().is_empty()
        && init_pw.len() >= 6
    {
        let init_name = env::var("IMMICH_ADMIN_NAME").unwrap_or_else(|_| "Admin".to_string());
        if let Ok(pw_hash) = bcrypt::hash(&init_pw, 10)
            && let Ok(u) = store.create_user(&init_email, &pw_hash, &init_name, true)
        {
            println!("Initial admin seeded from env: {}", u.email);
        }
    }

    let worker_tx = start_media_worker(store.clone(), library_root.clone());
    let state = AppState {
        store,
        library_root: library_root.clone(),
        dist_dir,
        worker_tx,
    };

    let app = Router::new()
        // Discovery
        .route("/.well-known/immich", get(well_known_immich))
        // Immich server & telemetry endpoints (plus legacy /api/server-info/* aliases)
        .route("/api/server/ping", get(api_ping))
        .route("/api/server-info/ping", get(api_ping))
        .route("/api/server/version", get(api_version))
        .route("/api/server-info/version", get(api_version))
        .route("/api/server/version-history", get(api_version_history))
        .route("/api/server/version-check", get(api_version_check))
        .route("/api/server/features", get(api_features))
        .route("/api/server-info/features", get(api_features))
        .route("/api/server/config", get(api_config))
        .route("/api/server-info/config", get(api_config))
        .route("/api/server/theme", get(api_theme))
        .route("/api/server/media-types", get(api_media_types))
        .route("/api/server-info/media-types", get(api_media_types))
        .route("/api/server/apk-links", get(api_apk_links))
        .route("/api/server/license", get(api_license_not_found))
        .route("/api/server/about", get(api_about))
        .route("/api/server/storage", get(api_storage))
        .route("/api/server/statistics", get(api_server_statistics))
        .route("/api/rust/telemetry", get(api_telemetry))
        // Auth & profile
        .route("/api/auth/admin-sign-up", post(api_admin_sign_up))
        .route("/api/auth/login", post(api_login))
        .route("/api/auth/logout", post(api_logout))
        .route("/api/auth/validateToken", post(api_validate_token))
        .route("/api/auth/status", get(api_auth_status))
        .route("/api/auth/session/unlock", post(api_no_content_authed))
        .route("/api/auth/session/lock", post(api_no_content_authed))
        .route("/api/users", get(api_users_list))
        .route(
            "/api/users/me",
            get(api_users_me).put(api_update_me).patch(api_update_me),
        )
        .route(
            "/api/users/me/preferences",
            get(api_get_preferences)
                .put(api_put_preferences)
                .patch(api_put_preferences),
        )
        .route(
            "/api/users/me/onboarding",
            get(api_onboarding)
                .put(api_onboarding)
                .delete(api_no_content_authed),
        )
        .route("/api/users/me/license", get(api_license_not_found))
        .route("/api/users/profile-image/{id}", get(api_user_profile_image))
        .route("/api/users/{id}", get(api_user_by_id))
        .route("/api/users/{id}/profile-image", get(api_user_profile_image))
        .route("/api/sessions", get(api_list_sessions))
        .route("/api/sessions/{id}", delete(api_delete_session))
        .route("/api/api-keys", get(api_list_keys).post(api_create_key))
        .route("/api/api-keys/{id}", delete(api_delete_key))
        // Immich v3 Mobile SQLite Sync Stream & Timeline Buckets
        .route("/api/sync/stream", post(api_sync_stream))
        .route(
            "/api/sync/ack",
            get(api_sync_ack_get)
                .post(api_sync_ack_post)
                .delete(api_sync_ack_delete),
        )
        .route("/api/timeline/buckets", get(api_timeline_buckets))
        .route("/api/timeline/bucket", get(api_timeline_bucket))
        // Assets, streaming, backup check, & upload
        .route(
            "/api/assets",
            get(api_list_assets)
                .post(api_upload_asset)
                .put(api_put_assets_official)
                .delete(api_delete_assets_compat),
        )
        .route("/api/assets/bulk", post(api_bulk_assets))
        .route("/api/assets/bulk-upload-check", post(api_bulk_upload_check))
        .route("/api/assets/exist", post(api_assets_exist))
        .route("/api/assets/device/{id}", get(api_assets_device))
        .route("/api/assets/statistics", get(api_assets_statistics))
        .route("/api/assets/jobs", post(api_no_content_authed))
        .route("/api/trash/empty", post(api_empty_trash))
        .route("/api/trash/restore", post(api_restore_trash_assets))
        .route("/api/trash/restore/assets", post(api_restore_trash_assets))
        .route(
            "/api/assets/{id}",
            get(api_get_asset)
                .put(api_update_asset)
                .patch(api_update_asset),
        )
        .route("/api/assets/{id}/thumbnail", get(api_asset_thumbnail))
        .route("/api/assets/{id}/original", get(api_asset_original))
        .route(
            "/api/assets/{id}/video/playback",
            get(api_asset_video_playback),
        )
        // Albums & Explore
        .route("/api/albums", get(api_list_albums).post(api_create_album))
        .route(
            "/api/albums/{id}",
            get(api_get_album)
                .patch(api_update_album)
                .put(api_update_album)
                .delete(api_delete_album),
        )
        .route(
            "/api/albums/{id}/assets",
            put(api_album_add_assets).delete(api_album_remove_assets),
        )
        .route("/api/explore", get(api_explore))
        // Auxiliary mobile tabs & Socket.IO polling compatibility
        .route("/api/memories", get(api_empty_array))
        .route("/api/people", get(api_people_empty))
        .route("/api/stacks", get(api_empty_array))
        .route("/api/tags", get(api_empty_array))
        .route("/api/partners", get(api_empty_array))
        .route("/api/shared-links", get(api_empty_array))
        .route("/api/activities", get(api_empty_array))
        .route("/api/notifications", get(api_empty_array))
        .route("/api/map/markers", get(api_map_markers))
        .route("/api/socket.io/", any(api_socketio_compat))
        .route("/api/socket.io", any(api_socketio_compat))
        .layer(middleware::from_fn(log_mobile_requests))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024 * 1024))
        .fallback(static_or_spa)
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("Gagal bind ke {bind_addr}"))?;
    println!(
        "Immich Rust Server (Web + iOS/Android v3 Mobile Sync) listening on http://{bind_addr} (library: {}, users: {})",
        library_root.display(),
        PhotoStore::open(&db_path).map(|s| s.user_count()).unwrap_or(0)
    );
    axum::serve(listener, app).await?;
    Ok(())
}
