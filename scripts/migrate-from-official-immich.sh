#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Opsional: Migrasi Metadata dari Immich Docker Resmi (immich_postgres) ke SQLite
# ==============================================================================

EXPORT_DIR="/var/lib/immich-rust/pg-export"
mkdir -p "$EXPORT_DIR"
chmod 700 /var/lib/immich-rust

if ! docker ps --format '{{.Names}}' 2>/dev/null | grep -qx 'immich_postgres'; then
  echo "Container 'immich_postgres' tidak ditemukan berjalan. Lewati migrasi."
  exit 1
fi

echo "==> Mengekspor akun, sesi, API key, album, dan metadata aset dari PostgreSQL..."
docker exec immich_postgres psql -U postgres -d immich -t -A -c '
  SELECT row_to_json(t) FROM (
    SELECT id::text AS id, email, password, name,
           COALESCE("isAdmin", true) AS "isAdmin",
           COALESCE("profileImagePath", '\'''\'') AS "profileImagePath",
           COALESCE("avatarColor"::text, '\''primary'\'') AS "avatarColor",
           "quotaSizeInBytes",
           COALESCE((EXTRACT(EPOCH FROM "createdAt") * 1000)::bigint, 1) AS "createdAtMs"
    FROM "user" WHERE "deletedAt" IS NULL
  ) t;
' > "$EXPORT_DIR/users.jsonl"

docker exec immich_postgres psql -U postgres -d immich -t -A -c '
  SELECT row_to_json(t) FROM (
    SELECT id::text AS id, token, "userId"::text AS "userId",
           COALESCE("deviceType", '\'''\'') AS "deviceType",
           COALESCE("deviceOS", '\'''\'') AS "deviceOS",
           COALESCE("appVersion", '\'''\'') AS "appVersion",
           COALESCE((EXTRACT(EPOCH FROM "createdAt") * 1000)::bigint, 1) AS "createdAtMs",
           CASE WHEN "expiresAt" IS NOT NULL THEN (EXTRACT(EPOCH FROM "expiresAt") * 1000)::bigint ELSE NULL END AS "expiresAtMs"
    FROM "session"
  ) t;
' > "$EXPORT_DIR/sessions.jsonl"

docker exec immich_postgres psql -U postgres -d immich -t -A -c '
  SELECT row_to_json(t) FROM (
    SELECT id::text AS id, name, key, "userId"::text AS "userId",
           COALESCE((EXTRACT(EPOCH FROM "createdAt") * 1000)::bigint, 1) AS "createdAtMs"
    FROM "api_key"
  ) t;
' > "$EXPORT_DIR/api_keys.jsonl"

docker exec immich_postgres psql -U postgres -d immich -t -A -c '
  SELECT row_to_json(t) FROM (
    SELECT id::text AS id, "ownerId"::text AS "ownerId", "albumName",
           COALESCE(description, '\'''\'') AS description,
           "albumThumbnailAssetId"::text AS "albumThumbnailAssetId",
           COALESCE((EXTRACT(EPOCH FROM "createdAt") * 1000)::bigint, 1) AS "createdAtMs",
           COALESCE((EXTRACT(EPOCH FROM "updatedAt") * 1000)::bigint, 1) AS "updatedAtMs"
    FROM "album" WHERE "deletedAt" IS NULL
  ) t;
' > "$EXPORT_DIR/albums.jsonl"

docker exec immich_postgres psql -U postgres -d immich -t -A -c '
  SELECT row_to_json(t) FROM (
    SELECT "albumId"::text AS "albumId", "assetId"::text AS "assetId"
    FROM "album_asset"
  ) t;
' > "$EXPORT_DIR/album_assets.jsonl" || true

docker exec immich_postgres psql -U postgres -d immich -t -A -c '
  SELECT row_to_json(t) FROM (
    SELECT
      a.id::text AS id,
      a."ownerId"::text AS "ownerId",
      a.type::text AS "assetType",
      a."originalPath" AS "originalPath",
      a."originalFileName" AS "originalFileName",
      COALESCE(
        (EXTRACT(EPOCH FROM e."dateTimeOriginal") * 1000)::bigint,
        (EXTRACT(EPOCH FROM a."fileCreatedAt") * 1000)::bigint,
        (EXTRACT(EPOCH FROM a."localDateTime") * 1000)::bigint,
        1
      ) AS "takenAtMs",
      COALESCE((EXTRACT(EPOCH FROM a."fileCreatedAt") * 1000)::bigint, 1) AS "createdAtMs",
      COALESCE(a."isFavorite", false) AS "isFavorite",
      COALESCE(a.visibility::text, '\''timeline'\'') AS visibility,
      COALESCE(a.status::text, '\''active'\'') AS status,
      CASE WHEN a."deletedAt" IS NOT NULL THEN (EXTRACT(EPOCH FROM a."deletedAt") * 1000)::bigint ELSE NULL END AS "deletedAtMs",
      a."livePhotoVideoId"::text AS "livePhotoVideoId",
      encode(a.checksum, '\''hex'\'') AS "checksumHex",
      COALESCE(a.duration, '\'''\'') AS duration,
      COALESCE(a.width, e."exifImageWidth", 0)::bigint AS width,
      COALESCE(a.height, e."exifImageHeight", 0)::bigint AS height,
      COALESCE(e."fileSizeInByte", 0)::bigint AS "fileSize",
      e.make, e.model, e."lensModel",
      e."fNumber"::float8 AS "fNumber",
      e."focalLength"::float8 AS "focalLength",
      e.iso::bigint AS iso,
      e."exposureTime",
      e.fps::float8 AS fps,
      e.orientation,
      e.latitude::float8 AS latitude,
      e.longitude::float8 AS longitude,
      e.city, e.state, e.country,
      COALESCE(e.description, '\'''\'') AS description,
      (SELECT af.path FROM asset_file af WHERE af."assetId" = a.id AND af.type = '\''thumbnail'\'' LIMIT 1) AS "thumbPath",
      (SELECT af.path FROM asset_file af WHERE af."assetId" = a.id AND af.type = '\''preview'\'' LIMIT 1) AS "previewPath",
      (SELECT af.path FROM asset_file af WHERE af."assetId" = a.id AND af.type = '\''encoded_video'\'' LIMIT 1) AS "encodedVideoPath"
    FROM asset a
    LEFT JOIN asset_exif e ON e."assetId" = a.id
  ) t;
' > "$EXPORT_DIR/assets.jsonl"

echo "==> Mengimpor metadata ke SQLite Immich Rust..."
/opt/immich-rust/immich-server import-pg "$EXPORT_DIR"
rm -rf "$EXPORT_DIR"
systemctl restart immich-rust.service
echo "==> Migrasi selesai."
