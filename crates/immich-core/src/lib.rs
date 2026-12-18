use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserDto {
    pub id: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    #[serde(default)]
    pub profile_image_path: String,
    #[serde(default)]
    pub avatar_color: String,
    #[serde(default)]
    pub quota_size_in_bytes: Option<i64>,
    #[serde(default)]
    pub quota_usage_in_bytes: i64,
    #[serde(default)]
    pub should_change_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminSignUpRequest {
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    pub access_token: String,
    pub user_id: String,
    pub user_email: String,
    pub name: String,
    pub is_admin: bool,
    pub profile_image_path: String,
    pub should_change_password: bool,
    pub is_onboarded: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ExifDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub make: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f_number: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focal_length: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iso: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub file_size_in_byte: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exif_image_width: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exif_image_height: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetDto {
    pub id: String,
    pub owner_id: String,
    #[serde(rename = "type")]
    pub asset_type: String, // "IMAGE" or "VIDEO"
    pub original_file_name: String,
    pub taken_at: i64,
    pub created_at: i64,
    pub is_favorite: bool,
    pub is_archived: bool,
    pub is_trashed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_photo_video_id: Option<String>,
    #[serde(default)]
    pub duration: String,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default)]
    pub file_size: i64,
    #[serde(default)]
    pub checksum: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exif_info: Option<ExifDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetsPageResponse {
    pub items: Vec<AssetDto>,
    pub total: usize,
    pub has_more: bool,
    pub next_offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumDto {
    pub id: String,
    pub owner_id: String,
    pub album_name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_thumbnail_asset_id: Option<String>,
    pub asset_count: usize,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumDetailDto {
    pub album: AlbumDto,
    pub assets: Vec<AssetDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraStatDto {
    pub label: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceStatDto {
    pub city: String,
    pub country: String,
    pub count: usize,
    pub cover_asset_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SystemTelemetryDto {
    pub version: String,
    pub engine: String,
    pub process_rss_bytes: u64,
    pub mem_total_bytes: u64,
    pub mem_used_bytes: u64,
    pub mem_available_bytes: u64,
    pub disk_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_available_bytes: u64,
    pub photos_count: usize,
    pub videos_count: usize,
    pub live_photos_count: usize,
    pub favorites_count: usize,
    pub archived_count: usize,
    pub trashed_count: usize,
    pub albums_count: usize,
    pub media_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyDto {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfoDto {
    pub id: String,
    pub device_type: String,
    pub device_os: String,
    pub app_version: String,
    pub created_at: i64,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BulkActionRequest {
    pub ids: Vec<String>,
    #[serde(default)]
    pub is_favorite: Option<bool>,
    #[serde(default)]
    pub is_archived: Option<bool>,
    #[serde(default)]
    pub trash: Option<bool>,
    #[serde(default)]
    pub restore: Option<bool>,
    #[serde(default)]
    pub force_delete: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAssetRequest {
    #[serde(default)]
    pub is_favorite: Option<bool>,
    #[serde(default)]
    pub is_archived: Option<bool>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAlbumRequest {
    pub album_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub asset_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProfileRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub current_password: Option<String>,
    #[serde(default)]
    pub new_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadAssetResponse {
    pub id: String,
    pub status: String, // "created" | "duplicate"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<AssetDto>,
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats Immich duration strings like `"0:00:14.23000"` or `"14.2"` into `"0:14"` or `"1:02:05"`.
pub fn format_video_duration(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() || t == "0" || t == "0:00:00.000000" || t == "0:00:00.00000" {
        return String::new();
    }
    let parts: Vec<&str> = t.split(':').collect();
    let total_secs: u64 = match parts.as_slice() {
        [h, m, s] => {
            let hh = h.parse::<u64>().unwrap_or(0);
            let mm = m.parse::<u64>().unwrap_or(0);
            let ss = s.parse::<f64>().unwrap_or(0.0).round() as u64;
            hh * 3600 + mm * 60 + ss
        }
        [m, s] => {
            let mm = m.parse::<u64>().unwrap_or(0);
            let ss = s.parse::<f64>().unwrap_or(0.0).round() as u64;
            mm * 60 + ss
        }
        [s] => s.parse::<f64>().unwrap_or(0.0).round() as u64,
        _ => 0,
    };
    if total_secs == 0 {
        return "0:01".to_string();
    }
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_duration_and_bytes() {
        assert_eq!(format_video_duration("0:00:14.230000"), "0:14");
        assert_eq!(format_video_duration("0:02:05.100"), "2:05");
        assert_eq!(format_video_duration("1:03:09.000"), "1:03:09");
        assert_eq!(format_bytes(33_554_432), "32.0 MB");
    }
}
