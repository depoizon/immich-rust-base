use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{File, FormData, Headers, Request, RequestCredentials, RequestInit, Response};

const TOKEN_STORAGE_KEY: &str = "immich_rust_token";
const THEME_STORAGE_KEY: &str = "immich_rust_theme";

pub fn get_stored_token() -> Option<String> {
    let storage = web_sys::window()?.local_storage().ok()??;
    storage
        .get_item(TOKEN_STORAGE_KEY)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
}

pub fn set_stored_token(tok: Option<&str>) {
    let Some(win) = web_sys::window() else { return };
    let Ok(Some(storage)) = win.local_storage() else {
        return;
    };
    match tok {
        Some(t) if !t.is_empty() => {
            let _ = storage.set_item(TOKEN_STORAGE_KEY, t);
        }
        _ => {
            let _ = storage.remove_item(TOKEN_STORAGE_KEY);
        }
    }
}

pub fn get_stored_theme() -> String {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(THEME_STORAGE_KEY).ok().flatten())
        .filter(|s| s == "light" || s == "dark")
        .unwrap_or_else(|| "dark".to_string())
}

pub fn apply_theme_to_dom(theme: &str) {
    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
        if let Some(root) = doc.document_element() {
            let _ = root.set_attribute("data-theme", theme);
        }
        if let Some(win) = web_sys::window()
            && let Ok(Some(storage)) = win.local_storage()
        {
            let _ = storage.set_item(THEME_STORAGE_KEY, theme);
        }
    }
}

pub fn media_url(base_path: &str) -> String {
    if let Some(tok) = get_stored_token() {
        let enc: String = url::form_urlencoded::byte_serialize(tok.as_bytes()).collect();
        if base_path.contains('?') {
            format!("{base_path}&token={enc}")
        } else {
            format!("{base_path}?token={enc}")
        }
    } else {
        base_path.to_string()
    }
}

async fn send_req(path: &str, method: &str, json_body: Option<String>, form: Option<&FormData>) -> Result<(u16, String), String> {
    let win = web_sys::window().ok_or_else(|| "Window tidak tersedia".to_string())?;
    let opts = RequestInit::new();
    opts.set_method(method);
    opts.set_credentials(RequestCredentials::Include);

    let headers = Headers::new().map_err(|_| "Gagal membuat header".to_string())?;
    if let Some(tok) = get_stored_token() {
        let _ = headers.set("Authorization", &format!("Bearer {tok}"));
    }
    if let Some(body_s) = json_body {
        let _ = headers.set("Content-Type", "application/json");
        opts.set_body(&JsValue::from_str(&body_s));
    } else if let Some(fd) = form {
        opts.set_body(fd.as_ref());
    }
    opts.set_headers(headers.as_ref());

    let req = Request::new_with_str_and_init(path, &opts)
        .map_err(|_| "Gagal membuat HTTP request".to_string())?;
    let resp_val = JsFuture::from(win.fetch_with_request(&req))
        .await
        .map_err(|_| "Gagal menghubungi server.".to_string())?;
    let resp: Response = resp_val
        .dyn_into()
        .map_err(|_| "Respons HTTP tidak valid.".to_string())?;
    let status = resp.status();
    let txt_prom = resp
        .text()
        .map_err(|_| "Gagal membaca isi respons.".to_string())?;
    let txt = JsFuture::from(txt_prom)
        .await
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    Ok((status, txt))
}

fn parse_err_msg(status: u16, txt: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(txt)
        && let Some(m) = v.get("message").or_else(|| v.get("error")).and_then(Value::as_str)
    {
        return m.to_string();
    }
    format!("Permintaan gagal (HTTP {status})")
}

pub async fn api_get<T: DeserializeOwned>(path: &str) -> Result<T, (u16, String)> {
    let (status, txt) = send_req(path, "GET", None, None)
        .await
        .map_err(|e| (0u16, e))?;
    if status >= 400 {
        return Err((status, parse_err_msg(status, &txt)));
    }
    serde_json::from_str::<T>(&txt).map_err(|e| (status, format!("Data JSON tidak valid: {e}")))
}

pub async fn api_json<B: Serialize, T: DeserializeOwned>(
    method: &str,
    path: &str,
    body: &B,
) -> Result<T, String> {
    let raw = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let (status, txt) = send_req(path, method, Some(raw), None).await?;
    if status >= 400 {
        return Err(parse_err_msg(status, &txt));
    }
    if txt.trim().is_empty() {
        serde_json::from_str::<T>("null").map_err(|e| e.to_string())
    } else {
        serde_json::from_str::<T>(&txt).map_err(|e| format!("Respons JSON tidak valid: {e}"))
    }
}

pub async fn api_upload_file(file: &File) -> Result<immich_core::UploadAssetResponse, String> {
    let fd = FormData::new().map_err(|_| "Gagal menyiapkan FormData".to_string())?;
    fd.append_with_blob_and_filename("assetData", file, &file.name())
        .map_err(|_| "Gagal melampirkan berkas".to_string())?;
    let last_mod = file.last_modified();
    if last_mod.is_finite() && last_mod > 0.0 {
        let _ = fd.append_with_str("fileCreatedAt", &format!("{}", last_mod as i64));
    }
    let (status, txt) = send_req("/api/assets", "POST", None, Some(&fd)).await?;
    if status >= 400 {
        return Err(parse_err_msg(status, &txt));
    }
    serde_json::from_str(&txt).map_err(|e| format!("Respons unggah tidak valid: {e}"))
}

pub fn format_indo_day_header(ms: i64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    let now = js_sys::Date::new_0();

    let y = d.get_full_year() as i32;
    let m = d.get_month() as usize;
    let day = d.get_date() as i32;

    if y == now.get_full_year() as i32
        && m == now.get_month() as usize
        && day == now.get_date() as i32
    {
        return "Hari ini".to_string();
    }

    let yest = js_sys::Date::new(&JsValue::from_f64(now.get_time() - 86_400_000.0));
    if y == yest.get_full_year() as i32
        && m == yest.get_month() as usize
        && day == yest.get_date() as i32
    {
        return "Kemarin".to_string();
    }

    const DAYS: [&str; 7] = ["Min", "Sen", "Sel", "Rab", "Kam", "Jum", "Sab"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
    ];
    let dow = DAYS.get(d.get_day() as usize).copied().unwrap_or("");
    let mon = MONTHS.get(m).copied().unwrap_or("");
    format!("{dow}, {day} {mon} {y}")
}

pub fn format_indo_datetime(ms: i64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
    ];
    let day = d.get_date();
    let mon = MONTHS.get(d.get_month() as usize).copied().unwrap_or("");
    let y = d.get_full_year();
    let hh = d.get_hours();
    let mm = d.get_minutes();
    format!("{day} {mon} {y} · {hh:02}:{mm:02}")
}

pub fn day_bucket_key(ms: i64) -> (i32, u32, u32) {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    (d.get_full_year() as i32, d.get_month(), d.get_date())
}
