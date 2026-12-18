use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn short_hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(&digest[..5])
}

fn workspace_root() -> Result<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .context("Gagal menentukan root workspace immich-rust")
}

fn cargo_target_dir(root: &Path) -> PathBuf {
    if let Ok(t) = env::var("CARGO_TARGET_DIR") {
        return PathBuf::from(t);
    }
    let cfg_path = root.join(".cargo").join("config.toml");
    if let Ok(txt) = fs::read_to_string(&cfg_path) {
        for line in txt.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("target-dir")
                && let Some((_, val)) = rest.split_once('=')
            {
                let cleaned = val.trim().trim_matches('"').trim_matches('\'');
                if !cleaned.is_empty() {
                    return PathBuf::from(cleaned);
                }
            }
        }
    }
    root.join("target")
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if ty.is_file() {
            fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

fn build_web(root: &Path) -> Result<()> {
    println!("==> Mengompilasi immich-web (Rust -> WebAssembly release)...");
    let status = Command::new("cargo")
        .current_dir(root)
        .args([
            "build",
            "--profile",
            "wasm-release",
            "-p",
            "immich-web",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .status()
        .context("Gagal menjalankan cargo build immich-web")?;
    if !status.success() {
        bail!("Kompilasi immich-web gagal");
    }

    let target_dir = cargo_target_dir(root);
    let wasm_in = target_dir
        .join("wasm32-unknown-unknown")
        .join("wasm-release")
        .join("immich_web.wasm");
    if !wasm_in.is_file() {
        bail!("File WASM tidak ditemukan di {}", wasm_in.display());
    }

    let bindgen_tmp = target_dir.join("wasm-bindgen-immich");
    if bindgen_tmp.exists() {
        fs::remove_dir_all(&bindgen_tmp)?;
    }
    fs::create_dir_all(&bindgen_tmp)?;

    println!("==> Menjalankan wasm-bindgen...");
    let wb_status = Command::new("wasm-bindgen")
        .arg(&wasm_in)
        .args([
            "--target",
            "web",
            "--no-typescript",
            "--remove-name-section",
            "--remove-producers-section",
            "--out-dir",
        ])
        .arg(&bindgen_tmp)
        .status()
        .context("Gagal menjalankan wasm-bindgen")?;
    if !wb_status.success() {
        bail!("wasm-bindgen gagal");
    }

    let raw_wasm = fs::read(bindgen_tmp.join("immich_web_bg.wasm"))?;
    let raw_js = fs::read_to_string(bindgen_tmp.join("immich_web.js"))?;
    let raw_css = fs::read(root.join("styles").join("immich.css"))?;

    let wasm_hash = short_hash(&raw_wasm);
    let wasm_file = format!("immich_web_bg.v{wasm_hash}.wasm");

    let patched_js = raw_js.replace("immich_web_bg.wasm", &wasm_file);
    let js_hash = short_hash(patched_js.as_bytes());
    let js_file = format!("immich_web.v{js_hash}.js");

    let boot_js = format!(
        "import init from './{js_file}';\ninit({{ module_or_path: '/assets/{wasm_file}' }});\n"
    );
    let boot_hash = short_hash(boot_js.as_bytes());
    let boot_file = format!("boot.v{boot_hash}.js");

    let css_hash = short_hash(&raw_css);
    let css_file = format!("immich.v{css_hash}.css");

    let dist_dir = root.join("dist");
    if dist_dir.exists() {
        fs::remove_dir_all(&dist_dir)?;
    }
    let assets_dir = dist_dir.join("assets");
    fs::create_dir_all(&assets_dir)?;

    let public_dir = root.join("public");
    if public_dir.is_dir() {
        copy_dir_recursive(&public_dir, &dist_dir)?;
    }

    fs::write(assets_dir.join(&wasm_file), &raw_wasm)?;
    fs::write(assets_dir.join(&js_file), patched_js.as_bytes())?;
    fs::write(assets_dir.join(&boot_file), boot_js.as_bytes())?;
    fs::write(assets_dir.join(&css_file), &raw_css)?;

    let index_html = format!(
        r##"<!doctype html>
<html lang="id" data-theme="dark">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
    <meta name="theme-color" content="#0b0d13" />
    <meta name="apple-mobile-web-app-capable" content="yes" />
    <meta name="apple-mobile-web-app-title" content="Immich" />
    <meta name="apple-mobile-web-app-status-bar-style" content="black-translucent" />
    <meta name="mobile-web-app-capable" content="yes" />
    <link rel="icon" type="image/svg+xml" href="/icon.svg" />
    <link rel="manifest" href="/app.webmanifest" />
    <link rel="preload" href="/assets/{wasm_file}" as="fetch" type="application/wasm" crossorigin />
    <link rel="stylesheet" href="/assets/{css_file}" />
    <title>Immich</title>
  </head>
  <body>
    <div id="root"></div>
    <noscript>Aktifkan WebAssembly untuk membuka Immich Rust.</noscript>
    <script type="module" src="/assets/{boot_file}"></script>
  </body>
</html>
"##
    );
    fs::write(dist_dir.join("index.html"), index_html.as_bytes())?;

    println!(
        "==> Bundle dist/ selesai: {} ({:.1} KB), {}, {}",
        wasm_file,
        raw_wasm.len() as f64 / 1024.0,
        css_file,
        boot_file
    );
    Ok(())
}

fn main() -> Result<()> {
    let root = workspace_root()?;
    let cmd = env::args().nth(1).unwrap_or_else(|| "build-web".into());
    match cmd.as_str() {
        "build-web" => build_web(&root),
        other => bail!("Perintah tidak dikenal: {other}"),
    }
}
