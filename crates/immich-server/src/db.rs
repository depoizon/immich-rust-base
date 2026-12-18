use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use immich_core::{
    AlbumDetailDto, AlbumDto, ApiKeyDto, AssetDto, AssetsPageResponse, BulkActionRequest,
    CameraStatDto, ExifDto, PlaceStatDto, SessionInfoDto, UpdateAssetRequest,
    UserDto,
};
use rusqlite::{Connection, OptionalExtension, params, types::Value as SqlVal};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn normalize_stored_rel_path(raw: &str, library_root: &Path) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if let Some(rest) = t.strip_prefix("/data/") {
        return rest.trim_start_matches('/').to_string();
    }
    if let Some(rest) = t.strip_prefix("/usr/src/app/upload/") {
        return rest.trim_start_matches('/').to_string();
    }
    let root_str = library_root.to_string_lossy();
    if !root_str.is_empty()
        && let Some(rest) = t.strip_prefix(root_str.as_ref())
    {
        return rest.trim_start_matches(['/', '\\']).replace('\\', "/");
    }
    t.to_string()
}

pub fn resolve_library_path(library_root: &Path, stored: &str) -> Option<PathBuf> {
    let t = stored.trim();
    if t.is_empty() || t.contains("..") {
        return None;
    }
    if let Some(rest) = t.strip_prefix("/data/") {
        return Some(library_root.join(rest));
    }
    if let Some(rest) = t.strip_prefix("/usr/src/app/upload/") {
        return Some(library_root.join(rest));
    }
    let p = Path::new(t);
    if p.is_absolute() {
        Some(p.to_path_buf())
    } else {
        Some(library_root.join(t))
    }
}

pub fn token_candidates(raw_token: &str) -> [String; 3] {
    let trimmed = raw_token.trim();
    let digest = Sha256::digest(trimmed.as_bytes());
    let b64 = B64.encode(digest);
    let hex_s = hex::encode(digest);
    [trimmed.to_string(), b64, hex_s]
}

pub fn hash_token_immich_b64(raw_token: &str) -> String {
    let digest = Sha256::digest(raw_token.trim().as_bytes());
    B64.encode(digest)
}

#[derive(Clone)]
pub struct AssetPaths {
    pub id: String,
    pub owner_id: String,
    pub asset_type: String,
    pub original_file_name: String,
    pub original_path: String,
    pub thumb_path: Option<String>,
    pub preview_path: Option<String>,
    pub encoded_video_path: Option<String>,
}

#[derive(Clone)]
pub struct AuthUser {
    pub user: UserDto,
    pub password_hash: String,
    pub session_id: Option<String>,
}

#[derive(Default, Debug)]
pub struct ImportSummary {
    pub users: usize,
    pub sessions: usize,
    pub api_keys: usize,
    pub albums: usize,
    pub album_assets: usize,
    pub assets: usize,
}

#[derive(Default, Debug)]
pub struct MediaCounts {
    pub photos: usize,
    pub videos: usize,
    pub live_photos: usize,
    pub favorites: usize,
    pub archived: usize,
    pub trashed: usize,
    pub albums: usize,
    pub media_bytes: u64,
}

#[derive(Clone, Default)]
pub struct AssetQuery {
    pub owner_id: String,
    pub view: String, // "timeline" | "favorites" | "archive" | "trash" | "photos" | "videos" | "live"
    pub search: String,
    pub camera: String,
    pub city: String,
    pub offset: usize,
    pub limit: usize,
    pub include_exif: bool,
}

#[derive(Clone)]
pub struct PhotoStore {
    conn: Arc<Mutex<Connection>>,
}

impl PhotoStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)
            .with_context(|| format!("Gagal membuka SQLite di {}", db_path.display()))?;

        // Strict low-RAM SQLite tuning: 6 MB page cache cap, no mmap bloat, WAL concurrency.
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -6000;
            PRAGMA mmap_size = 0;
            PRAGMA busy_timeout = 5000;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY,
                email TEXT UNIQUE NOT NULL,
                password_hash TEXT NOT NULL,
                name TEXT NOT NULL,
                is_admin INTEGER NOT NULL DEFAULT 1,
                profile_image_path TEXT NOT NULL DEFAULT '',
                avatar_color TEXT NOT NULL DEFAULT 'primary',
                quota_bytes INTEGER,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                token_hash TEXT UNIQUE NOT NULL,
                user_id TEXT NOT NULL,
                device_type TEXT NOT NULL DEFAULT '',
                device_os TEXT NOT NULL DEFAULT '',
                app_version TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                expires_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_sessions_token ON sessions(token_hash);
            CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);

            CREATE TABLE IF NOT EXISTS api_keys (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                key_hash TEXT UNIQUE NOT NULL,
                user_id TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_apikeys_hash ON api_keys(key_hash);

            CREATE TABLE IF NOT EXISTS assets (
                id TEXT PRIMARY KEY,
                owner_id TEXT NOT NULL,
                asset_type TEXT NOT NULL,
                original_path TEXT NOT NULL,
                thumb_path TEXT,
                preview_path TEXT,
                encoded_video_path TEXT,
                original_file_name TEXT NOT NULL,
                taken_at INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                is_favorite INTEGER NOT NULL DEFAULT 0,
                visibility TEXT NOT NULL DEFAULT 'timeline',
                status TEXT NOT NULL DEFAULT 'active',
                deleted_at INTEGER,
                live_photo_video_id TEXT,
                checksum_hex TEXT NOT NULL DEFAULT '',
                duration TEXT NOT NULL DEFAULT '',
                width INTEGER NOT NULL DEFAULT 0,
                height INTEGER NOT NULL DEFAULT 0,
                file_size INTEGER NOT NULL DEFAULT 0,
                make TEXT,
                model TEXT,
                lens_model TEXT,
                f_number REAL,
                focal_length REAL,
                iso INTEGER,
                exposure_time TEXT,
                fps REAL,
                orientation TEXT,
                latitude REAL,
                longitude REAL,
                city TEXT,
                state TEXT,
                country TEXT,
                description TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS idx_assets_timeline
                ON assets(owner_id, status, visibility, taken_at DESC);
            CREATE INDEX IF NOT EXISTS idx_assets_fav
                ON assets(owner_id, status, is_favorite, taken_at DESC);
            CREATE INDEX IF NOT EXISTS idx_assets_checksum
                ON assets(owner_id, checksum_hex);
            CREATE INDEX IF NOT EXISTS idx_assets_type
                ON assets(owner_id, status, visibility, asset_type, taken_at DESC);

            CREATE TABLE IF NOT EXISTS albums (
                id TEXT PRIMARY KEY,
                owner_id TEXT NOT NULL,
                album_name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                thumb_asset_id TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_albums_owner ON albums(owner_id, updated_at DESC);

            CREATE TABLE IF NOT EXISTS album_assets (
                album_id TEXT NOT NULL,
                asset_id TEXT NOT NULL,
                added_at INTEGER NOT NULL,
                PRIMARY KEY (album_id, asset_id)
            );
            CREATE INDEX IF NOT EXISTS idx_album_assets_album ON album_assets(album_id, added_at DESC);

            CREATE TABLE IF NOT EXISTS sync_acks (
                session_id TEXT NOT NULL,
                entity_type TEXT NOT NULL,
                ack TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (session_id, entity_type)
            );

            CREATE TABLE IF NOT EXISTS user_prefs (
                user_id TEXT PRIMARY KEY,
                prefs_json TEXT NOT NULL
            );
            ",
        )?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn user_count(&self) -> usize {
        let Ok(db) = self.conn.lock() else { return 0 };
        db.query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            .max(0) as usize
    }

    pub fn create_user(
        &self,
        email: &str,
        password_hash: &str,
        name: &str,
        is_admin: bool,
    ) -> Result<UserDto> {
        let clean_email = email.trim().to_string();
        if clean_email.is_empty() {
            bail!("Email tidak boleh kosong.");
        }
        let clean_name = if name.trim().is_empty() {
            clean_email
                .split('@')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("Admin")
                .to_string()
        } else {
            name.trim().to_string()
        };
        let uid = uuid::Uuid::new_v4().to_string();
        let now = now_ms();
        let db = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("Mutex SQLite terkunci"))?;
        db.execute(
            "INSERT INTO users (id, email, password_hash, name, is_admin, profile_image_path, avatar_color, quota_bytes, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, '', 'primary', NULL, ?6)",
            params![
                uid,
                clean_email,
                password_hash,
                clean_name,
                if is_admin { 1i64 } else { 0i64 },
                now
            ],
        )
        .context("Gagal menyimpan akun pengguna baru")?;
        Ok(UserDto {
            id: uid,
            email: clean_email,
            name: clean_name,
            is_admin,
            profile_image_path: String::new(),
            avatar_color: "primary".to_string(),
            quota_size_in_bytes: None,
            quota_usage_in_bytes: 0,
            should_change_password: false,
        })
    }

    fn compute_user_usage(db: &Connection, user_id: &str) -> i64 {
        db.query_row(
            "SELECT COALESCE(SUM(file_size), 0) FROM assets WHERE owner_id = ?1 AND status != 'deleted'",
            params![user_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
    }

    pub fn find_user_by_email(&self, email: &str) -> Option<(UserDto, String)> {
        let db = self.conn.lock().ok()?;
        let row = db
            .query_row(
                "SELECT id, email, password_hash, name, is_admin, profile_image_path, avatar_color, quota_bytes
                 FROM users WHERE LOWER(email) = LOWER(?1) LIMIT 1",
                params![email.trim()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)? != 0,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<i64>>(7)?,
                    ))
                },
            )
            .optional()
            .ok()??;
        let usage = Self::compute_user_usage(&db, &row.0);
        Some((
            UserDto {
                id: row.0,
                email: row.1,
                name: row.3,
                is_admin: row.4,
                profile_image_path: row.5,
                avatar_color: row.6,
                quota_size_in_bytes: row.7,
                quota_usage_in_bytes: usage,
                should_change_password: false,
            },
            row.2,
        ))
    }

    pub fn get_user_by_id(&self, user_id: &str) -> Option<(UserDto, String)> {
        let db = self.conn.lock().ok()?;
        let row = db
            .query_row(
                "SELECT id, email, password_hash, name, is_admin, profile_image_path, avatar_color, quota_bytes
                 FROM users WHERE id = ?1 LIMIT 1",
                params![user_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)? != 0,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<i64>>(7)?,
                    ))
                },
            )
            .optional()
            .ok()??;
        let usage = Self::compute_user_usage(&db, &row.0);
        Some((
            UserDto {
                id: row.0,
                email: row.1,
                name: row.3,
                is_admin: row.4,
                profile_image_path: row.5,
                avatar_color: row.6,
                quota_size_in_bytes: row.7,
                quota_usage_in_bytes: usage,
                should_change_password: false,
            },
            row.2,
        ))
    }

    pub fn authenticate_token(&self, raw_token: &str) -> Option<AuthUser> {
        let t = raw_token.trim();
        if t.is_empty() {
            return None;
        }
        let [c0, c1, c2] = token_candidates(t);
        let now = now_ms();
        let (user_id, session_id) = {
            let db = self.conn.lock().ok()?;
            if let Some((sid, uid, exp)) = db
                .query_row(
                    "SELECT id, user_id, expires_at FROM sessions
                     WHERE token_hash IN (?1, ?2, ?3) LIMIT 1",
                    params![c0, c1, c2],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<i64>>(2)?,
                        ))
                    },
                )
                .optional()
                .ok()?
            {
                if exp.is_some_and(|e| e > 0 && e < now) {
                    let _ = db.execute("DELETE FROM sessions WHERE id = ?1", params![sid]);
                    return None;
                }
                (uid, Some(sid))
            } else if let Some(uid) = db
                .query_row(
                    "SELECT user_id FROM api_keys WHERE key_hash IN (?1, ?2, ?3) LIMIT 1",
                    params![c0, c1, c2],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()?
            {
                (uid, None)
            } else {
                return None;
            }
        };
        let (user, password_hash) = self.get_user_by_id(&user_id)?;
        Some(AuthUser {
            user,
            password_hash,
            session_id,
        })
    }

    pub fn create_session(
        &self,
        user_id: &str,
        raw_token: &str,
        device_type: &str,
        device_os: &str,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let token_hash = hash_token_immich_b64(raw_token);
        let now = now_ms();
        let expires = now + 365 * 24 * 3600 * 1000;
        let db = self.conn.lock().map_err(|_| anyhow::anyhow!("DB terkunci"))?;
        db.execute(
            "INSERT INTO sessions(id, token_hash, user_id, device_type, device_os, app_version, created_at, expires_at)
             VALUES(?1, ?2, ?3, ?4, ?5, 'rust-1.0', ?6, ?7)",
            params![id, token_hash, user_id, device_type, device_os, now, expires],
        )?;
        Ok(id)
    }

    pub fn delete_session_by_token(&self, raw_token: &str) {
        let [c0, c1, c2] = token_candidates(raw_token);
        if let Ok(db) = self.conn.lock() {
            let _ = db.execute(
                "DELETE FROM sessions WHERE token_hash IN (?1, ?2, ?3)",
                params![c0, c1, c2],
            );
        }
    }

    pub fn delete_session_by_id(&self, user_id: &str, session_id: &str) {
        if let Ok(db) = self.conn.lock() {
            let _ = db.execute(
                "DELETE FROM sessions WHERE id = ?1 AND user_id = ?2",
                params![session_id, user_id],
            );
        }
    }

    pub fn list_sessions(&self, user_id: &str, current_sid: Option<&str>) -> Vec<SessionInfoDto> {
        let Ok(db) = self.conn.lock() else { return vec![] };
        let mut out = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT id, device_type, device_os, app_version, created_at
             FROM sessions WHERE user_id = ?1 ORDER BY created_at DESC LIMIT 50",
        ) && let Ok(rows) = stmt.query_map(params![user_id], |r| {
            let id: String = r.get(0)?;
            let is_cur = current_sid.is_some_and(|c| c == id);
            Ok(SessionInfoDto {
                id,
                device_type: r.get(1)?,
                device_os: r.get(2)?,
                app_version: r.get(3)?,
                created_at: r.get(4)?,
                current: is_cur,
            })
        }) {
            for s in rows.flatten() {
                out.push(s);
            }
        }
        out
    }

    pub fn list_api_keys(&self, user_id: &str) -> Vec<ApiKeyDto> {
        let Ok(db) = self.conn.lock() else { return vec![] };
        let mut out = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT id, name, created_at FROM api_keys WHERE user_id = ?1 ORDER BY created_at DESC",
        ) && let Ok(rows) = stmt.query_map(params![user_id], |r| {
            Ok(ApiKeyDto {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                secret: None,
            })
        }) {
            for k in rows.flatten() {
                out.push(k);
            }
        }
        out
    }

    pub fn create_api_key(&self, user_id: &str, name: &str, raw_secret: &str) -> Result<ApiKeyDto> {
        let id = uuid::Uuid::new_v4().to_string();
        let key_hash = hash_token_immich_b64(raw_secret);
        let now = now_ms();
        let clean_name = if name.trim().is_empty() {
            "API Key"
        } else {
            name.trim()
        };
        let db = self.conn.lock().map_err(|_| anyhow::anyhow!("DB terkunci"))?;
        db.execute(
            "INSERT INTO api_keys(id, name, key_hash, user_id, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![id, clean_name, key_hash, user_id, now],
        )?;
        Ok(ApiKeyDto {
            id,
            name: clean_name.to_string(),
            created_at: now,
            secret: Some(raw_secret.to_string()),
        })
    }

    pub fn delete_api_key(&self, user_id: &str, key_id: &str) {
        if let Ok(db) = self.conn.lock() {
            let _ = db.execute(
                "DELETE FROM api_keys WHERE id = ?1 AND user_id = ?2",
                params![key_id, user_id],
            );
        }
    }

    pub fn update_user_profile(
        &self,
        user_id: &str,
        new_name: Option<&str>,
        new_password_hash: Option<&str>,
    ) -> Result<()> {
        let db = self.conn.lock().map_err(|_| anyhow::anyhow!("DB terkunci"))?;
        if let Some(nm) = new_name.map(str::trim).filter(|s| !s.is_empty()) {
            db.execute("UPDATE users SET name = ?1 WHERE id = ?2", params![nm, user_id])?;
        }
        if let Some(pw) = new_password_hash.filter(|s| !s.is_empty()) {
            db.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                params![pw, user_id],
            )?;
        }
        Ok(())
    }

    fn row_to_asset(r: &rusqlite::Row<'_>, include_exif: bool) -> rusqlite::Result<AssetDto> {
        let visibility: String = r.get(9)?;
        let status: String = r.get(10)?;
        let make: Option<String> = r.get(16)?;
        let model: Option<String> = r.get(17)?;
        let camera_model = match (
            make.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            model.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        ) {
            (Some(mk), Some(md)) => {
                if md.to_lowercase().starts_with(&mk.to_lowercase()) {
                    Some(md.to_string())
                } else {
                    Some(format!("{mk} {md}"))
                }
            }
            (None, Some(md)) => Some(md.to_string()),
            (Some(mk), None) => Some(mk.to_string()),
            (None, None) => None,
        };
        let width: i64 = r.get(13)?;
        let height: i64 = r.get(14)?;
        let file_size: i64 = r.get(15)?;
        let city: Option<String> = r.get(27)?;
        let state: Option<String> = r.get(28)?;
        let country: Option<String> = r.get(29)?;
        let description: String = r.get::<_, Option<String>>(30)?.unwrap_or_default();

        let exif_info = if include_exif {
            Some(ExifDto {
                make,
                model,
                lens_model: r.get(18)?,
                f_number: r.get(19)?,
                focal_length: r.get(20)?,
                iso: r.get(21)?,
                exposure_time: r.get(22)?,
                fps: r.get(23)?,
                orientation: r.get(24)?,
                latitude: r.get(25)?,
                longitude: r.get(26)?,
                city: city.clone(),
                state,
                country: country.clone(),
                description,
                file_size_in_byte: file_size,
                exif_image_width: (width > 0).then_some(width),
                exif_image_height: (height > 0).then_some(height),
            })
        } else {
            None
        };

        Ok(AssetDto {
            id: r.get(0)?,
            owner_id: r.get(1)?,
            asset_type: r.get(2)?,
            original_file_name: r.get(3)?,
            taken_at: r.get(4)?,
            created_at: r.get(5)?,
            is_favorite: r.get::<_, i64>(6)? != 0,
            live_photo_video_id: r
                .get::<_, Option<String>>(7)?
                .filter(|s| !s.trim().is_empty()),
            checksum: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
            is_archived: visibility == "archive",
            is_trashed: status == "trashed",
            duration: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
            width,
            height,
            file_size,
            city: city.filter(|s| !s.trim().is_empty()),
            country: country.filter(|s| !s.trim().is_empty()),
            camera_model,
            exif_info,
        })
    }

    const ASSET_SELECT_COLS: &'static str = "
        id, owner_id, asset_type, original_file_name, taken_at, created_at,
        is_favorite, live_photo_video_id, checksum_hex, visibility, status,
        deleted_at, duration, width, height, file_size,
        make, model, lens_model, f_number, focal_length, iso, exposure_time,
        fps, orientation, latitude, longitude, city, state, country, description
    ";

    pub fn query_assets(&self, q: &AssetQuery) -> AssetsPageResponse {
        let Ok(db) = self.conn.lock() else {
            return AssetsPageResponse {
                items: vec![],
                total: 0,
                has_more: false,
                next_offset: 0,
            };
        };

        let mut where_sql = String::from("owner_id = ?");
        let mut args: Vec<SqlVal> = vec![SqlVal::Text(q.owner_id.clone())];

        match q.view.as_str() {
            "trash" => {
                where_sql.push_str(" AND status = 'trashed'");
            }
            "archive" => {
                where_sql.push_str(" AND status = 'active' AND visibility = 'archive'");
            }
            "favorites" => {
                where_sql.push_str(" AND status = 'active' AND is_favorite = 1 AND visibility != 'hidden'");
            }
            "photos" => {
                where_sql.push_str(" AND status = 'active' AND visibility = 'timeline' AND asset_type = 'IMAGE'");
            }
            "videos" => {
                where_sql.push_str(" AND status = 'active' AND visibility = 'timeline' AND asset_type = 'VIDEO'");
            }
            "live" => {
                where_sql.push_str(
                    " AND status = 'active' AND visibility = 'timeline' AND live_photo_video_id IS NOT NULL AND live_photo_video_id != ''",
                );
            }
            _ => {
                where_sql.push_str(" AND status = 'active' AND visibility = 'timeline'");
            }
        }

        let srch = q.search.trim();
        if !srch.is_empty() {
            let pat = format!("%{}%", srch.to_lowercase());
            where_sql.push_str(
                " AND (LOWER(original_file_name) LIKE ?
                    OR LOWER(COALESCE(make,'')) LIKE ?
                    OR LOWER(COALESCE(model,'')) LIKE ?
                    OR LOWER(COALESCE(city,'')) LIKE ?
                    OR LOWER(COALESCE(state,'')) LIKE ?
                    OR LOWER(COALESCE(country,'')) LIKE ?
                    OR LOWER(COALESCE(description,'')) LIKE ?)",
            );
            for _ in 0..7 {
                args.push(SqlVal::Text(pat.clone()));
            }
        }

        let cam = q.camera.trim();
        if !cam.is_empty() {
            let pat = format!("%{}%", cam.to_lowercase());
            where_sql.push_str(
                " AND (LOWER(COALESCE(model,'')) LIKE ? OR LOWER(COALESCE(make,'') || ' ' || COALESCE(model,'')) LIKE ?)",
            );
            args.push(SqlVal::Text(pat.clone()));
            args.push(SqlVal::Text(pat));
        }

        let city = q.city.trim();
        if !city.is_empty() {
            where_sql.push_str(" AND LOWER(COALESCE(city,'')) = LOWER(?)");
            args.push(SqlVal::Text(city.to_string()));
        }

        let count_sql = format!("SELECT COUNT(*) FROM assets WHERE {where_sql}");
        let total = db
            .query_row(
                &count_sql,
                rusqlite::params_from_iter(args.iter()),
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;

        let limit = q.limit.clamp(1, 1000);
        let order_col = if q.view == "trash" {
            "COALESCE(deleted_at, taken_at) DESC"
        } else {
            "taken_at DESC, created_at DESC"
        };
        let list_sql = format!(
            "SELECT {} FROM assets WHERE {where_sql} ORDER BY {order_col} LIMIT ? OFFSET ?",
            Self::ASSET_SELECT_COLS
        );
        args.push(SqlVal::Integer(limit as i64));
        args.push(SqlVal::Integer(q.offset as i64));

        let mut items = Vec::new();
        if let Ok(mut stmt) = db.prepare(&list_sql)
            && let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Self::row_to_asset(r, q.include_exif)
            })
        {
            for a in rows.flatten() {
                items.push(a);
            }
        }

        let next_offset = q.offset + items.len();
        let has_more = next_offset < total;
        AssetsPageResponse {
            items,
            total,
            has_more,
            next_offset,
        }
    }

    pub fn get_asset_detail(&self, asset_id: &str) -> Option<AssetDto> {
        let db = self.conn.lock().ok()?;
        let sql = format!(
            "SELECT {} FROM assets WHERE id = ?1 AND status != 'deleted' LIMIT 1",
            Self::ASSET_SELECT_COLS
        );
        db.query_row(&sql, params![asset_id], |r| Self::row_to_asset(r, true))
            .optional()
            .ok()?
    }

    pub fn get_asset_paths(&self, asset_id: &str) -> Option<AssetPaths> {
        let db = self.conn.lock().ok()?;
        db.query_row(
            "SELECT id, owner_id, asset_type, original_file_name, original_path,
                    thumb_path, preview_path, encoded_video_path
             FROM assets WHERE id = ?1 AND status != 'deleted' LIMIT 1",
            params![asset_id],
            |r| {
                Ok(AssetPaths {
                    id: r.get(0)?,
                    owner_id: r.get(1)?,
                    asset_type: r.get(2)?,
                    original_file_name: r.get(3)?,
                    original_path: r.get(4)?,
                    thumb_path: r.get::<_, Option<String>>(5)?.filter(|s| !s.is_empty()),
                    preview_path: r.get::<_, Option<String>>(6)?.filter(|s| !s.is_empty()),
                    encoded_video_path: r.get::<_, Option<String>>(7)?.filter(|s| !s.is_empty()),
                })
            },
        )
        .optional()
        .ok()?
    }

    pub fn find_by_checksum(&self, owner_id: &str, checksum_hex: &str) -> Option<AssetDto> {
        if checksum_hex.is_empty() {
            return None;
        }
        let id: String = {
            let db = self.conn.lock().ok()?;
            db.query_row(
                "SELECT id FROM assets
                 WHERE owner_id = ?1 AND checksum_hex = ?2 AND status != 'deleted' LIMIT 1",
                params![owner_id, checksum_hex],
                |r| r.get(0),
            )
            .optional()
            .ok()??
        };
        self.get_asset_detail(&id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_uploaded_asset(
        &self,
        id: &str,
        owner_id: &str,
        asset_type: &str,
        original_path: &str,
        thumb_path: Option<&str>,
        preview_path: Option<&str>,
        encoded_video_path: Option<&str>,
        original_file_name: &str,
        taken_at: i64,
        checksum_hex: &str,
        duration: &str,
        width: i64,
        height: i64,
        file_size: i64,
        exif: &ExifDto,
    ) -> Result<AssetDto> {
        let now = now_ms();
        {
            let db = self.conn.lock().map_err(|_| anyhow::anyhow!("DB terkunci"))?;
            db.execute(
                "INSERT INTO assets (
                    id, owner_id, asset_type, original_path, thumb_path, preview_path, encoded_video_path,
                    original_file_name, taken_at, created_at, is_favorite, visibility, status,
                    checksum_hex, duration, width, height, file_size,
                    make, model, lens_model, f_number, focal_length, iso, exposure_time,
                    fps, orientation, latitude, longitude, city, state, country, description
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    ?8, ?9, ?10, 0, 'timeline', 'active',
                    ?11, ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19, ?20, ?21, ?22,
                    ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30
                )",
                params![
                    id,
                    owner_id,
                    asset_type,
                    original_path,
                    thumb_path,
                    preview_path,
                    encoded_video_path,
                    original_file_name,
                    taken_at,
                    now,
                    checksum_hex,
                    duration,
                    width,
                    height,
                    file_size,
                    exif.make,
                    exif.model,
                    exif.lens_model,
                    exif.f_number,
                    exif.focal_length,
                    exif.iso,
                    exif.exposure_time,
                    exif.fps,
                    exif.orientation,
                    exif.latitude,
                    exif.longitude,
                    exif.city,
                    exif.state,
                    exif.country,
                    exif.description,
                ],
            )?;
        }
        self.get_asset_detail(id)
            .ok_or_else(|| anyhow::anyhow!("Aset gagal dimuat setelah insert"))
    }

    pub fn update_asset_derived_media(
        &self,
        asset_id: &str,
        thumb_path: Option<&str>,
        preview_path: Option<&str>,
        encoded_video_path: Option<&str>,
        width: Option<i64>,
        height: Option<i64>,
        duration: Option<&str>,
        taken_at: Option<i64>,
    ) {
        if let Ok(db) = self.conn.lock() {
            let _ = db.execute(
                "UPDATE assets SET
                    thumb_path = COALESCE(?2, thumb_path),
                    preview_path = COALESCE(?3, preview_path),
                    encoded_video_path = COALESCE(?4, encoded_video_path),
                    width = CASE WHEN COALESCE(?5, 0) > 0 THEN ?5 ELSE width END,
                    height = CASE WHEN COALESCE(?6, 0) > 0 THEN ?6 ELSE height END,
                    duration = CASE WHEN COALESCE(?7, '') != '' THEN ?7 ELSE duration END,
                    taken_at = CASE WHEN COALESCE(?8, 0) > 0 THEN ?8 ELSE taken_at END
                 WHERE id = ?1",
                params![
                    asset_id,
                    thumb_path,
                    preview_path,
                    encoded_video_path,
                    width,
                    height,
                    duration,
                    taken_at,
                ],
            );
        }
    }

    pub fn update_asset_meta(
        &self,
        owner_id: &str,
        asset_id: &str,
        req: &UpdateAssetRequest,
    ) -> Option<AssetDto> {
        {
            let db = self.conn.lock().ok()?;
            if let Some(fav) = req.is_favorite {
                let _ = db.execute(
                    "UPDATE assets SET is_favorite = ?1 WHERE id = ?2 AND owner_id = ?3",
                    params![i64::from(fav), asset_id, owner_id],
                );
            }
            if let Some(arch) = req.is_archived {
                let vis = if arch { "archive" } else { "timeline" };
                let _ = db.execute(
                    "UPDATE assets SET visibility = ?1 WHERE id = ?2 AND owner_id = ?3 AND visibility != 'hidden'",
                    params![vis, asset_id, owner_id],
                );
            }
            if let Some(ref desc) = req.description {
                let _ = db.execute(
                    "UPDATE assets SET description = ?1 WHERE id = ?2 AND owner_id = ?3",
                    params![desc.trim(), asset_id, owner_id],
                );
            }
        }
        self.get_asset_detail(asset_id)
    }

    /// Applies bulk operations and returns any physical paths to delete from disk (when `force_delete == Some(true)`).
    pub fn bulk_update_assets(&self, owner_id: &str, req: &BulkActionRequest) -> Vec<AssetPaths> {
        let mut to_unlink = Vec::new();
        let Ok(mut db) = self.conn.lock() else {
            return to_unlink;
        };
        let Ok(tx) = db.transaction() else {
            return to_unlink;
        };
        let now = now_ms();

        for id in &req.ids {
            if let Some(fav) = req.is_favorite {
                let _ = tx.execute(
                    "UPDATE assets SET is_favorite = ?1 WHERE id = ?2 AND owner_id = ?3",
                    params![i64::from(fav), id, owner_id],
                );
            }
            if let Some(arch) = req.is_archived {
                let vis = if arch { "archive" } else { "timeline" };
                let _ = tx.execute(
                    "UPDATE assets SET visibility = ?1 WHERE id = ?2 AND owner_id = ?3 AND visibility != 'hidden'",
                    params![vis, id, owner_id],
                );
            }
            if req.trash == Some(true) {
                let _ = tx.execute(
                    "UPDATE assets SET status = 'trashed', deleted_at = ?1 WHERE id = ?2 AND owner_id = ?3",
                    params![now, id, owner_id],
                );
            }
            if req.restore == Some(true) {
                let _ = tx.execute(
                    "UPDATE assets SET status = 'active', deleted_at = NULL WHERE id = ?1 AND owner_id = ?2",
                    params![id, owner_id],
                );
            }
            if req.force_delete == Some(true) {
                if let Ok(Some(paths)) = tx
                    .query_row(
                        "SELECT id, owner_id, asset_type, original_file_name, original_path,
                                thumb_path, preview_path, encoded_video_path
                         FROM assets WHERE id = ?1 AND owner_id = ?2",
                        params![id, owner_id],
                        |r| {
                            Ok(AssetPaths {
                                id: r.get(0)?,
                                owner_id: r.get(1)?,
                                asset_type: r.get(2)?,
                                original_file_name: r.get(3)?,
                                original_path: r.get(4)?,
                                thumb_path: r.get(5)?,
                                preview_path: r.get(6)?,
                                encoded_video_path: r.get(7)?,
                            })
                        },
                    )
                    .optional()
                {
                    to_unlink.push(paths);
                }
                let _ = tx.execute("DELETE FROM album_assets WHERE asset_id = ?1", params![id]);
                let _ = tx.execute(
                    "DELETE FROM assets WHERE id = ?1 AND owner_id = ?2",
                    params![id, owner_id],
                );
            }
        }
        let _ = tx.commit();
        to_unlink
    }

    pub fn empty_trash(&self, owner_id: &str) -> Vec<AssetPaths> {
        let ids: Vec<String> = {
            let Ok(db) = self.conn.lock() else { return vec![] };
            let mut v = Vec::new();
            if let Ok(mut stmt) =
                db.prepare("SELECT id FROM assets WHERE owner_id = ?1 AND status = 'trashed'")
                && let Ok(rows) = stmt.query_map(params![owner_id], |r| r.get::<_, String>(0))
            {
                for id in rows.flatten() {
                    v.push(id);
                }
            }
            v
        };
        if ids.is_empty() {
            return vec![];
        }
        self.bulk_update_assets(
            owner_id,
            &BulkActionRequest {
                ids,
                force_delete: Some(true),
                ..Default::default()
            },
        )
    }

    pub fn list_albums(&self, owner_id: &str) -> Vec<AlbumDto> {
        let Ok(db) = self.conn.lock() else { return vec![] };
        let mut out = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT
                al.id, al.owner_id, al.album_name, al.description, al.thumb_asset_id,
                al.created_at, al.updated_at,
                (SELECT COUNT(*) FROM album_assets aa
                 JOIN assets a ON a.id = aa.asset_id
                 WHERE aa.album_id = al.id AND a.status = 'active') AS cnt,
                (SELECT aa.asset_id FROM album_assets aa
                 JOIN assets a ON a.id = aa.asset_id
                 WHERE aa.album_id = al.id AND a.status = 'active'
                 ORDER BY a.taken_at DESC LIMIT 1) AS fallback_thumb
             FROM albums al
             WHERE al.owner_id = ?1
             ORDER BY al.updated_at DESC",
        ) && let Ok(rows) = stmt.query_map(params![owner_id], |r| {
            let explicit_thumb: Option<String> =
                r.get::<_, Option<String>>(4)?.filter(|s| !s.is_empty());
            let fallback_thumb: Option<String> =
                r.get::<_, Option<String>>(8)?.filter(|s| !s.is_empty());
            Ok(AlbumDto {
                id: r.get(0)?,
                owner_id: r.get(1)?,
                album_name: r.get(2)?,
                description: r.get(3)?,
                album_thumbnail_asset_id: explicit_thumb.or(fallback_thumb),
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
                asset_count: r.get::<_, i64>(7)?.max(0) as usize,
            })
        }) {
            for al in rows.flatten() {
                out.push(al);
            }
        }
        out
    }

    pub fn get_album_detail(&self, owner_id: &str, album_id: &str) -> Option<AlbumDetailDto> {
        let album = self
            .list_albums(owner_id)
            .into_iter()
            .find(|a| a.id == album_id)?;
        let db = self.conn.lock().ok()?;
        let sql = format!(
            "SELECT {} FROM assets a
             JOIN album_assets aa ON aa.asset_id = a.id
             WHERE aa.album_id = ?1 AND a.status = 'active'
             ORDER BY a.taken_at DESC",
            Self::ASSET_SELECT_COLS
                .split(',')
                .map(|c| format!("a.{}", c.trim()))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut assets = Vec::new();
        if let Ok(mut stmt) = db.prepare(&sql)
            && let Ok(rows) = stmt.query_map(params![album_id], |r| Self::row_to_asset(r, false))
        {
            for item in rows.flatten() {
                assets.push(item);
            }
        }
        Some(AlbumDetailDto { album, assets })
    }

    pub fn create_album(
        &self,
        owner_id: &str,
        name: &str,
        description: &str,
        asset_ids: &[String],
    ) -> Result<AlbumDto> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            bail!("Nama album tidak boleh kosong.");
        }
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_ms();
        let thumb = asset_ids.first().cloned();
        {
            let mut db = self.conn.lock().map_err(|_| anyhow::anyhow!("DB terkunci"))?;
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO albums(id, owner_id, album_name, description, thumb_asset_id, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, owner_id, clean_name, description.trim(), thumb, now, now],
            )?;
            for aid in asset_ids {
                let _ = tx.execute(
                    "INSERT OR IGNORE INTO album_assets(album_id, asset_id, added_at) VALUES(?1, ?2, ?3)",
                    params![id, aid, now],
                );
            }
            tx.commit()?;
        }
        self.list_albums(owner_id)
            .into_iter()
            .find(|a| a.id == id)
            .ok_or_else(|| anyhow::anyhow!("Album gagal dimuat"))
    }

    pub fn update_album(
        &self,
        owner_id: &str,
        album_id: &str,
        name: Option<&str>,
        description: Option<&str>,
    ) -> Option<AlbumDto> {
        let now = now_ms();
        if let Ok(db) = self.conn.lock() {
            if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
                let _ = db.execute(
                    "UPDATE albums SET album_name = ?1, updated_at = ?2 WHERE id = ?3 AND owner_id = ?4",
                    params![n, now, album_id, owner_id],
                );
            }
            if let Some(d) = description {
                let _ = db.execute(
                    "UPDATE albums SET description = ?1, updated_at = ?2 WHERE id = ?3 AND owner_id = ?4",
                    params![d.trim(), now, album_id, owner_id],
                );
            }
        }
        self.list_albums(owner_id)
            .into_iter()
            .find(|a| a.id == album_id)
    }

    pub fn delete_album(&self, owner_id: &str, album_id: &str) {
        if let Ok(db) = self.conn.lock() {
            let _ = db.execute("DELETE FROM album_assets WHERE album_id = ?1", params![album_id]);
            let _ = db.execute(
                "DELETE FROM albums WHERE id = ?1 AND owner_id = ?2",
                params![album_id, owner_id],
            );
        }
    }

    pub fn add_assets_to_album(&self, owner_id: &str, album_id: &str, ids: &[String]) -> usize {
        let Ok(mut db) = self.conn.lock() else { return 0 };
        let Ok(tx) = db.transaction() else { return 0 };
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM albums WHERE id = ?1 AND owner_id = ?2",
                params![album_id, owner_id],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !exists {
            return 0;
        }
        let now = now_ms();
        let mut added = 0usize;
        for aid in ids {
            if let Ok(n) = tx.execute(
                "INSERT OR IGNORE INTO album_assets(album_id, asset_id, added_at) VALUES(?1, ?2, ?3)",
                params![album_id, aid, now],
            ) {
                added += n;
            }
        }
        let _ = tx.execute(
            "UPDATE albums SET updated_at = ?1 WHERE id = ?2",
            params![now, album_id],
        );
        let _ = tx.commit();
        added
    }

    pub fn remove_assets_from_album(&self, owner_id: &str, album_id: &str, ids: &[String]) {
        let Ok(mut db) = self.conn.lock() else { return };
        let Ok(tx) = db.transaction() else { return };
        let now = now_ms();
        for aid in ids {
            let _ = tx.execute(
                "DELETE FROM album_assets WHERE album_id = ?1 AND asset_id = ?2",
                params![album_id, aid],
            );
        }
        let _ = tx.execute(
            "UPDATE albums SET updated_at = ?1 WHERE id = ?2 AND owner_id = ?3",
            params![now, album_id, owner_id],
        );
        let _ = tx.commit();
    }

    pub fn list_camera_stats(&self, owner_id: &str) -> Vec<CameraStatDto> {
        let Ok(db) = self.conn.lock() else { return vec![] };
        let mut out = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT
                CASE
                  WHEN LOWER(TRIM(model)) LIKE LOWER(TRIM(COALESCE(make,''))) || '%' THEN TRIM(model)
                  WHEN COALESCE(TRIM(make),'') != '' THEN TRIM(make) || ' ' || TRIM(model)
                  ELSE TRIM(model)
                END AS cam,
                COUNT(*) AS cnt
             FROM assets
             WHERE owner_id = ?1 AND status = 'active' AND visibility != 'hidden'
               AND COALESCE(TRIM(model), '') != ''
             GROUP BY cam
             ORDER BY cnt DESC LIMIT 24",
        ) && let Ok(rows) = stmt.query_map(params![owner_id], |r| {
            Ok(CameraStatDto {
                label: r.get(0)?,
                count: r.get::<_, i64>(1)?.max(0) as usize,
            })
        }) {
            for c in rows.flatten() {
                out.push(c);
            }
        }
        out
    }

    pub fn list_place_stats(&self, owner_id: &str) -> Vec<PlaceStatDto> {
        let Ok(db) = self.conn.lock() else { return vec![] };
        let mut out = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT
                TRIM(city) AS c_city,
                COALESCE(TRIM(country), '') AS c_country,
                COUNT(*) AS cnt,
                MAX(id) AS sample_id
             FROM assets
             WHERE owner_id = ?1 AND status = 'active' AND visibility != 'hidden'
               AND COALESCE(TRIM(city), '') != ''
             GROUP BY c_city, c_country
             ORDER BY cnt DESC LIMIT 36",
        ) && let Ok(rows) = stmt.query_map(params![owner_id], |r| {
            Ok(PlaceStatDto {
                city: r.get(0)?,
                country: r.get(1)?,
                count: r.get::<_, i64>(2)?.max(0) as usize,
                cover_asset_id: r.get(3)?,
            })
        }) {
            for p in rows.flatten() {
                out.push(p);
            }
        }
        out
    }

    pub fn get_media_counts(&self, owner_id: &str) -> MediaCounts {
        let Ok(db) = self.conn.lock() else {
            return MediaCounts::default();
        };
        let mut mc = MediaCounts::default();
        mc.photos = db
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE owner_id = ?1 AND status = 'active' AND visibility = 'timeline' AND asset_type = 'IMAGE'",
                params![owner_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;
        mc.videos = db
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE owner_id = ?1 AND status = 'active' AND visibility = 'timeline' AND asset_type = 'VIDEO'",
                params![owner_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;
        mc.live_photos = db
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE owner_id = ?1 AND status = 'active' AND visibility = 'timeline' AND live_photo_video_id IS NOT NULL AND live_photo_video_id != ''",
                params![owner_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;
        mc.favorites = db
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE owner_id = ?1 AND status = 'active' AND visibility != 'hidden' AND is_favorite = 1",
                params![owner_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;
        mc.archived = db
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE owner_id = ?1 AND status = 'active' AND visibility = 'archive'",
                params![owner_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;
        mc.trashed = db
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE owner_id = ?1 AND status = 'trashed'",
                params![owner_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;
        mc.albums = db
            .query_row(
                "SELECT COUNT(*) FROM albums WHERE owner_id = ?1",
                params![owner_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;
        mc.media_bytes = db
            .query_row(
                "SELECT COALESCE(SUM(file_size), 0) FROM assets WHERE owner_id = ?1 AND status != 'deleted'",
                params![owner_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as u64;
        mc
    }

    pub fn import_from_pg_export(
        &self,
        export_dir: &Path,
        library_root: &Path,
    ) -> Result<ImportSummary> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PgUser {
            id: String,
            email: String,
            password: String,
            name: String,
            #[serde(default)]
            is_admin: bool,
            #[serde(default)]
            profile_image_path: String,
            #[serde(default)]
            avatar_color: String,
            #[serde(default)]
            quota_size_in_bytes: Option<i64>,
            #[serde(default)]
            created_at_ms: i64,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PgSession {
            id: String,
            token: String,
            user_id: String,
            #[serde(default)]
            device_type: String,
            #[serde(default)]
            device_os: String,
            #[serde(default)]
            app_version: String,
            #[serde(default)]
            created_at_ms: i64,
            #[serde(default)]
            expires_at_ms: Option<i64>,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PgApiKey {
            id: String,
            name: String,
            key: String,
            user_id: String,
            #[serde(default)]
            created_at_ms: i64,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PgAlbum {
            id: String,
            owner_id: String,
            album_name: String,
            #[serde(default)]
            description: String,
            #[serde(default)]
            album_thumbnail_asset_id: Option<String>,
            #[serde(default)]
            created_at_ms: i64,
            #[serde(default)]
            updated_at_ms: i64,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PgAlbumAsset {
            album_id: String,
            asset_id: String,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PgAsset {
            id: String,
            owner_id: String,
            asset_type: String,
            original_path: String,
            original_file_name: String,
            #[serde(default)]
            taken_at_ms: i64,
            #[serde(default)]
            created_at_ms: i64,
            #[serde(default)]
            is_favorite: bool,
            #[serde(default)]
            visibility: String,
            #[serde(default)]
            status: String,
            #[serde(default)]
            deleted_at_ms: Option<i64>,
            #[serde(default)]
            live_photo_video_id: Option<String>,
            #[serde(default)]
            checksum_hex: Option<String>,
            #[serde(default)]
            duration: String,
            #[serde(default)]
            width: i64,
            #[serde(default)]
            height: i64,
            #[serde(default)]
            file_size: i64,
            #[serde(default)]
            make: Option<String>,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            lens_model: Option<String>,
            #[serde(default)]
            f_number: Option<f64>,
            #[serde(default)]
            focal_length: Option<f64>,
            #[serde(default)]
            iso: Option<i64>,
            #[serde(default)]
            exposure_time: Option<String>,
            #[serde(default)]
            fps: Option<f64>,
            #[serde(default)]
            orientation: Option<String>,
            #[serde(default)]
            latitude: Option<f64>,
            #[serde(default)]
            longitude: Option<f64>,
            #[serde(default)]
            city: Option<String>,
            #[serde(default)]
            state: Option<String>,
            #[serde(default)]
            country: Option<String>,
            #[serde(default)]
            description: String,
            #[serde(default)]
            thumb_path: Option<String>,
            #[serde(default)]
            preview_path: Option<String>,
            #[serde(default)]
            encoded_video_path: Option<String>,
        }

        let mut summary = ImportSummary::default();
        let mut db = self.conn.lock().map_err(|_| anyhow::anyhow!("DB terkunci"))?;
        let tx = db.transaction()?;

        let read_lines = |fname: &str| -> Vec<String> {
            let p = export_dir.join(fname);
            let Ok(f) = File::open(p) else { return vec![] };
            BufReader::new(f)
                .lines()
                .map_while(Result::ok)
                .filter(|l| !l.trim().is_empty())
                .collect()
        };

        for line in read_lines("users.jsonl") {
            let u: PgUser = serde_json::from_str(&line)
                .with_context(|| format!("Baris users.jsonl tidak valid: {line}"))?;
            let prof = normalize_stored_rel_path(&u.profile_image_path, library_root);
            tx.execute(
                "INSERT INTO users(id, email, password_hash, name, is_admin, profile_image_path, avatar_color, quota_bytes, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(id) DO UPDATE SET
                   email = excluded.email,
                   password_hash = excluded.password_hash,
                   name = excluded.name,
                   is_admin = excluded.is_admin,
                   profile_image_path = excluded.profile_image_path,
                   avatar_color = excluded.avatar_color,
                   quota_bytes = excluded.quota_bytes",
                params![
                    u.id,
                    u.email,
                    u.password,
                    u.name,
                    i64::from(u.is_admin),
                    prof,
                    u.avatar_color,
                    u.quota_size_in_bytes,
                    u.created_at_ms.max(1),
                ],
            )?;
            summary.users += 1;
        }

        for line in read_lines("sessions.jsonl") {
            if let Ok(s) = serde_json::from_str::<PgSession>(&line) {
                let _ = tx.execute(
                    "INSERT OR REPLACE INTO sessions(id, token_hash, user_id, device_type, device_os, app_version, created_at, expires_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        s.id,
                        s.token,
                        s.user_id,
                        s.device_type,
                        s.device_os,
                        s.app_version,
                        s.created_at_ms.max(1),
                        s.expires_at_ms,
                    ],
                );
                summary.sessions += 1;
            }
        }

        for line in read_lines("api_keys.jsonl") {
            if let Ok(k) = serde_json::from_str::<PgApiKey>(&line) {
                let _ = tx.execute(
                    "INSERT OR REPLACE INTO api_keys(id, name, key_hash, user_id, created_at)
                     VALUES(?1, ?2, ?3, ?4, ?5)",
                    params![k.id, k.name, k.key, k.user_id, k.created_at_ms.max(1)],
                );
                summary.api_keys += 1;
            }
        }

        for line in read_lines("albums.jsonl") {
            if let Ok(al) = serde_json::from_str::<PgAlbum>(&line) {
                let _ = tx.execute(
                    "INSERT OR REPLACE INTO albums(id, owner_id, album_name, description, thumb_asset_id, created_at, updated_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        al.id,
                        al.owner_id,
                        al.album_name,
                        al.description,
                        al.album_thumbnail_asset_id,
                        al.created_at_ms.max(1),
                        al.updated_at_ms.max(al.created_at_ms.max(1)),
                    ],
                );
                summary.albums += 1;
            }
        }

        let now = now_ms();
        for line in read_lines("album_assets.jsonl") {
            if let Ok(aa) = serde_json::from_str::<PgAlbumAsset>(&line) {
                let _ = tx.execute(
                    "INSERT OR IGNORE INTO album_assets(album_id, asset_id, added_at) VALUES(?1, ?2, ?3)",
                    params![aa.album_id, aa.asset_id, now],
                );
                summary.album_assets += 1;
            }
        }

        for line in read_lines("assets.jsonl") {
            let a: PgAsset = serde_json::from_str(&line)
                .with_context(|| "Gagal mengurai baris assets.jsonl")?;
            let orig_rel = normalize_stored_rel_path(&a.original_path, library_root);
            let thumb_rel = a
                .thumb_path
                .as_deref()
                .map(|p| normalize_stored_rel_path(p, library_root))
                .filter(|s| !s.is_empty());
            let prev_rel = a
                .preview_path
                .as_deref()
                .map(|p| normalize_stored_rel_path(p, library_root))
                .filter(|s| !s.is_empty());
            let enc_rel = a
                .encoded_video_path
                .as_deref()
                .map(|p| normalize_stored_rel_path(p, library_root))
                .filter(|s| !s.is_empty());

            let mut fsize = a.file_size;
            if fsize <= 0
                && let Some(full) = resolve_library_path(library_root, &orig_rel)
                && let Ok(md) = fs::metadata(full)
            {
                fsize = md.len() as i64;
            }

            let vis = if a.visibility.is_empty() {
                "timeline"
            } else {
                a.visibility.as_str()
            };
            let st = if a.status.is_empty() {
                if a.deleted_at_ms.is_some() {
                    "trashed"
                } else {
                    "active"
                }
            } else {
                a.status.as_str()
            };
            let taken = if a.taken_at_ms > 0 {
                a.taken_at_ms
            } else if a.created_at_ms > 0 {
                a.created_at_ms
            } else {
                now
            };

            tx.execute(
                "INSERT INTO assets (
                    id, owner_id, asset_type, original_path, thumb_path, preview_path, encoded_video_path,
                    original_file_name, taken_at, created_at, is_favorite, visibility, status, deleted_at,
                    live_photo_video_id, checksum_hex, duration, width, height, file_size,
                    make, model, lens_model, f_number, focal_length, iso, exposure_time,
                    fps, orientation, latitude, longitude, city, state, country, description
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17, ?18, ?19, ?20,
                    ?21, ?22, ?23, ?24, ?25, ?26, ?27,
                    ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35
                )
                ON CONFLICT(id) DO UPDATE SET
                    original_path = excluded.original_path,
                    thumb_path = COALESCE(excluded.thumb_path, assets.thumb_path),
                    preview_path = COALESCE(excluded.preview_path, assets.preview_path),
                    encoded_video_path = COALESCE(excluded.encoded_video_path, assets.encoded_video_path),
                    taken_at = excluded.taken_at,
                    is_favorite = excluded.is_favorite,
                    visibility = excluded.visibility,
                    status = excluded.status,
                    deleted_at = excluded.deleted_at,
                    live_photo_video_id = excluded.live_photo_video_id,
                    checksum_hex = excluded.checksum_hex,
                    duration = excluded.duration,
                    width = excluded.width,
                    height = excluded.height,
                    file_size = excluded.file_size,
                    make = excluded.make,
                    model = excluded.model,
                    lens_model = excluded.lens_model,
                    f_number = excluded.f_number,
                    focal_length = excluded.focal_length,
                    iso = excluded.iso,
                    exposure_time = excluded.exposure_time,
                    fps = excluded.fps,
                    orientation = excluded.orientation,
                    latitude = excluded.latitude,
                    longitude = excluded.longitude,
                    city = excluded.city,
                    state = excluded.state,
                    country = excluded.country,
                    description = excluded.description",
                params![
                    a.id,
                    a.owner_id,
                    a.asset_type.to_uppercase(),
                    orig_rel,
                    thumb_rel,
                    prev_rel,
                    enc_rel,
                    a.original_file_name,
                    taken,
                    a.created_at_ms.max(taken),
                    i64::from(a.is_favorite),
                    vis,
                    st,
                    a.deleted_at_ms,
                    a.live_photo_video_id,
                    a.checksum_hex.unwrap_or_default(),
                    a.duration,
                    a.width,
                    a.height,
                    fsize,
                    a.make,
                    a.model,
                    a.lens_model,
                    a.f_number,
                    a.focal_length,
                    a.iso,
                    a.exposure_time,
                    a.fps,
                    a.orientation,
                    a.latitude,
                    a.longitude,
                    a.city,
                    a.state,
                    a.country,
                    a.description,
                ],
            )?;
            summary.assets += 1;
        }

        tx.commit()?;
        let _ = db.execute_batch("ANALYZE;");
        Ok(summary)
    }

    pub fn get_user_created_ms(&self, user_id: &str) -> i64 {
        let Ok(db) = self.conn.lock() else {
            return now_ms();
        };
        db.query_row(
            "SELECT created_at FROM users WHERE id = ?1 LIMIT 1",
            params![user_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or_else(|_| now_ms())
    }

    pub fn list_all_users(&self) -> Vec<(UserDto, i64)> {
        let Ok(db) = self.conn.lock() else {
            return vec![];
        };
        let mut raw_rows = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT id, email, name, is_admin, profile_image_path, avatar_color, quota_bytes, created_at
             FROM users ORDER BY created_at ASC",
        ) && let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)? != 0,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, i64>(7)?,
            ))
        }) {
            for item in rows.flatten() {
                raw_rows.push(item);
            }
        }
        let mut out = Vec::with_capacity(raw_rows.len());
        for row in raw_rows {
            let usage = Self::compute_user_usage(&db, &row.0);
            out.push((
                UserDto {
                    id: row.0,
                    email: row.1,
                    name: row.2,
                    is_admin: row.3,
                    profile_image_path: row.4,
                    avatar_color: row.5,
                    quota_size_in_bytes: row.6,
                    quota_usage_in_bytes: usage,
                    should_change_password: false,
                },
                row.7,
            ));
        }
        out
    }

    pub fn list_all_assets_raw(&self, owner_id: &str) -> Vec<RawSyncAsset> {
        let Ok(db) = self.conn.lock() else {
            return vec![];
        };
        let mut out = Vec::new();
        let sql = "
            SELECT
                id, owner_id, asset_type, original_path, original_file_name,
                taken_at, created_at, is_favorite, visibility, status,
                deleted_at, live_photo_video_id, checksum_hex, duration,
                width, height, file_size,
                make, model, lens_model, f_number, focal_length, iso, exposure_time,
                fps, orientation, latitude, longitude, city, state, country, description
            FROM assets
            WHERE owner_id = ?1 AND status != 'deleted'
            ORDER BY taken_at DESC, created_at DESC
        ";
        if let Ok(mut stmt) = db.prepare(sql)
            && let Ok(rows) = stmt.query_map(params![owner_id], |r| {
                Ok(RawSyncAsset {
                    id: r.get(0)?,
                    owner_id: r.get(1)?,
                    asset_type: r.get(2)?,
                    original_path: r.get(3)?,
                    original_file_name: r.get(4)?,
                    taken_at: r.get(5)?,
                    created_at: r.get(6)?,
                    is_favorite: r.get::<_, i64>(7)? != 0,
                    visibility: r.get(8)?,
                    status: r.get(9)?,
                    deleted_at: r.get(10)?,
                    live_photo_video_id: r
                        .get::<_, Option<String>>(11)?
                        .filter(|s| !s.trim().is_empty()),
                    checksum_hex: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
                    duration: r.get::<_, Option<String>>(13)?.unwrap_or_default(),
                    width: r.get(14)?,
                    height: r.get(15)?,
                    file_size: r.get(16)?,
                    make: r.get(17)?,
                    model: r.get(18)?,
                    lens_model: r.get(19)?,
                    f_number: r.get(20)?,
                    focal_length: r.get(21)?,
                    iso: r.get(22)?,
                    exposure_time: r.get(23)?,
                    fps: r.get(24)?,
                    orientation: r.get(25)?,
                    latitude: r.get(26)?,
                    longitude: r.get(27)?,
                    city: r.get(28)?,
                    state: r.get(29)?,
                    country: r.get(30)?,
                    description: r.get::<_, Option<String>>(31)?.unwrap_or_default(),
                })
            })
        {
            for item in rows.flatten() {
                out.push(item);
            }
        }
        out
    }

    pub fn get_raw_asset(&self, asset_id: &str) -> Option<RawSyncAsset> {
        let db = self.conn.lock().ok()?;
        let sql = "
            SELECT
                id, owner_id, asset_type, original_path, original_file_name,
                taken_at, created_at, is_favorite, visibility, status,
                deleted_at, live_photo_video_id, checksum_hex, duration,
                width, height, file_size,
                make, model, lens_model, f_number, focal_length, iso, exposure_time,
                fps, orientation, latitude, longitude, city, state, country, description
            FROM assets
            WHERE id = ?1 AND status != 'deleted'
            LIMIT 1
        ";
        db.query_row(sql, params![asset_id], |r| {
            Ok(RawSyncAsset {
                id: r.get(0)?,
                owner_id: r.get(1)?,
                asset_type: r.get(2)?,
                original_path: r.get(3)?,
                original_file_name: r.get(4)?,
                taken_at: r.get(5)?,
                created_at: r.get(6)?,
                is_favorite: r.get::<_, i64>(7)? != 0,
                visibility: r.get(8)?,
                status: r.get(9)?,
                deleted_at: r.get(10)?,
                live_photo_video_id: r
                    .get::<_, Option<String>>(11)?
                    .filter(|s| !s.trim().is_empty()),
                checksum_hex: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
                duration: r.get::<_, Option<String>>(13)?.unwrap_or_default(),
                width: r.get(14)?,
                height: r.get(15)?,
                file_size: r.get(16)?,
                make: r.get(17)?,
                model: r.get(18)?,
                lens_model: r.get(19)?,
                f_number: r.get(20)?,
                focal_length: r.get(21)?,
                iso: r.get(22)?,
                exposure_time: r.get(23)?,
                fps: r.get(24)?,
                orientation: r.get(25)?,
                latitude: r.get(26)?,
                longitude: r.get(27)?,
                city: r.get(28)?,
                state: r.get(29)?,
                country: r.get(30)?,
                description: r.get::<_, Option<String>>(31)?.unwrap_or_default(),
            })
        })
        .optional()
        .ok()?
    }

    pub fn list_album_asset_pairs(&self, owner_id: &str) -> Vec<(String, String)> {
        let Ok(db) = self.conn.lock() else {
            return vec![];
        };
        let mut out = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT aa.album_id, aa.asset_id
             FROM album_assets aa
             JOIN albums al ON al.id = aa.album_id
             JOIN assets a ON a.id = aa.asset_id
             WHERE al.owner_id = ?1 AND a.status != 'deleted'
             ORDER BY aa.added_at ASC",
        ) && let Ok(rows) = stmt.query_map(params![owner_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            for p in rows.flatten() {
                out.push(p);
            }
        }
        out
    }

    pub fn list_album_asset_ids(&self, album_id: &str) -> Vec<String> {
        let Ok(db) = self.conn.lock() else {
            return vec![];
        };
        let mut out = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT aa.asset_id FROM album_assets aa
             JOIN assets a ON a.id = aa.asset_id
             WHERE aa.album_id = ?1 AND a.status != 'deleted'
             ORDER BY a.taken_at DESC",
        ) && let Ok(rows) = stmt.query_map(params![album_id], |r| r.get::<_, String>(0))
        {
            for id in rows.flatten() {
                out.push(id);
            }
        }
        out
    }

    pub fn get_sync_acks(&self, session_key: &str) -> Vec<(String, String)> {
        let Ok(db) = self.conn.lock() else {
            return vec![];
        };
        let mut out = Vec::new();
        if let Ok(mut stmt) = db.prepare(
            "SELECT entity_type, ack FROM sync_acks WHERE session_id = ?1 ORDER BY entity_type ASC",
        ) && let Ok(rows) = stmt.query_map(params![session_key], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            for item in rows.flatten() {
                out.push(item);
            }
        }
        out
    }

    pub fn set_sync_acks(&self, session_key: &str, acks: &[String]) {
        let Ok(mut db) = self.conn.lock() else {
            return;
        };
        let Ok(tx) = db.transaction() else {
            return;
        };
        let now = now_ms();
        for ack in acks {
            let trimmed = ack.trim();
            if trimmed.is_empty() {
                continue;
            }
            let etype = trimmed.split('|').next().unwrap_or("").trim();
            if etype.is_empty() {
                continue;
            }
            let _ = tx.execute(
                "INSERT INTO sync_acks (session_id, entity_type, ack, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id, entity_type) DO UPDATE SET
                   ack = excluded.ack,
                   updated_at = excluded.updated_at",
                params![session_key, etype, trimmed, now],
            );
        }
        let _ = tx.commit();
    }

    pub fn delete_sync_acks(&self, session_key: &str, types: Option<&[String]>) {
        let Ok(db) = self.conn.lock() else {
            return;
        };
        match types {
            Some(list) if !list.is_empty() => {
                for t in list {
                    let _ = db.execute(
                        "DELETE FROM sync_acks WHERE session_id = ?1 AND entity_type = ?2",
                        params![session_key, t],
                    );
                }
            }
            _ => {
                let _ = db.execute(
                    "DELETE FROM sync_acks WHERE session_id = ?1",
                    params![session_key],
                );
            }
        }
    }

    pub fn get_user_prefs(&self, user_id: &str) -> Option<String> {
        let db = self.conn.lock().ok()?;
        db.query_row(
            "SELECT prefs_json FROM user_prefs WHERE user_id = ?1 LIMIT 1",
            params![user_id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()?
    }

    pub fn save_user_prefs(&self, user_id: &str, prefs_json: &str) {
        if let Ok(db) = self.conn.lock() {
            let _ = db.execute(
                "INSERT INTO user_prefs (user_id, prefs_json) VALUES (?1, ?2)
                 ON CONFLICT(user_id) DO UPDATE SET prefs_json = excluded.prefs_json",
                params![user_id, prefs_json],
            );
        }
    }

    pub fn compute_Sync_version_stamp(&self, owner_id: &str) -> String {
        let Ok(db) = self.conn.lock() else {
            return "1".into();
        };
        let (cnt, max_created, max_taken, max_del, fav_sum): (i64, i64, i64, i64, i64) = db
            .query_row(
                "SELECT
                    COUNT(*),
                    COALESCE(MAX(created_at), 0),
                    COALESCE(MAX(taken_at), 0),
                    COALESCE(MAX(deleted_at), 0),
                    COALESCE(SUM(is_favorite), 0)
                 FROM assets WHERE owner_id = ?1 AND status != 'deleted'",
                params![owner_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap_or((0, 0, 0, 0, 0));
        let (al_cnt, al_upd, aa_cnt): (i64, i64, i64) = db
            .query_row(
                "SELECT
                    COUNT(*),
                    COALESCE(MAX(updated_at), 0),
                    (SELECT COUNT(*) FROM album_assets)
                 FROM albums WHERE owner_id = ?1",
                params![owner_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or((0, 0, 0));
        format!("{cnt}-{max_created}-{max_taken}-{max_del}-{fav_sum}-{al_cnt}-{al_upd}-{aa_cnt}")
    }
}

#[derive(Clone, Debug)]
pub struct RawSyncAsset {
    pub id: String,
    pub owner_id: String,
    pub asset_type: String,
    pub original_path: String,
    pub original_file_name: String,
    pub taken_at: i64,
    pub created_at: i64,
    pub is_favorite: bool,
    pub visibility: String,
    pub status: String,
    pub deleted_at: Option<i64>,
    pub live_photo_video_id: Option<String>,
    pub checksum_hex: String,
    pub duration: String,
    pub width: i64,
    pub height: i64,
    pub file_size: i64,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens_model: Option<String>,
    pub f_number: Option<f64>,
    pub focal_length: Option<f64>,
    pub iso: Option<i64>,
    pub exposure_time: Option<String>,
    pub fps: Option<f64>,
    pub orientation: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub description: String,
}
