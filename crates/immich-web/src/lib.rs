mod api;
mod icons;
mod viewer;

use api::{
    api_get, api_json, api_upload_file, apply_theme_to_dom, day_bucket_key,
    format_indo_day_header, format_indo_datetime, get_stored_theme, media_url, set_stored_token,
};
use icons::{Icon, ImmichLogo, SvgIcon};
use immich_core::{
    AdminSignUpRequest, AlbumDetailDto, AlbumDto, ApiKeyDto, AssetDto, AssetsPageResponse,
    BulkActionRequest, CameraStatDto, CreateAlbumRequest, LoginRequest, LoginResponse,
    PlaceStatDto, SessionInfoDto, SystemTelemetryDto, UpdateProfileRequest, UserDto, format_bytes,
    format_video_duration,
};
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use viewer::LightboxViewer;
use wasm_bindgen::{JsCast, closure::Closure, prelude::wasm_bindgen};
use web_sys::{HtmlInputElement, KeyboardEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
enum NavSection {
    Photos,
    Explore,
    Albums,
    AlbumView(String),
    Favorites,
    Archive,
    Trash,
    System,
}

#[derive(Debug, Clone)]
enum ModalDialog {
    CreateAlbum { with_selected: bool },
    PickAlbum,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExplorePayload {
    #[serde(default)]
    cameras: Vec<CameraStatDto>,
    #[serde(default)]
    places: Vec<PlaceStatDto>,
    #[serde(default)]
    photos_count: usize,
    #[serde(default)]
    videos_count: usize,
    #[serde(default)]
    live_photos_count: usize,
    #[serde(default)]
    favorites_count: usize,
    #[serde(default)]
    archived_count: usize,
    #[serde(default)]
    trashed_count: usize,
}

fn trigger_file_picker() {
    if let Some(inp) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("immich-upload-picker"))
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    {
        inp.set_value("");
        inp.click();
    }
}

#[component]
fn LoginView(on_logged_in: Callback<UserDto>) -> impl IntoView {
    let name = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let err = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let needs_setup = RwSignal::new(false);

    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            if let Ok(cfg) = api_get::<serde_json::Value>("/api/server/config").await
                && cfg.get("isInitialized").and_then(|v| v.as_bool()) == Some(false)
            {
                let _ = needs_setup.try_set(true);
            }
        });
    });

    view! {
        <main class="login-screen">
            <section class="login-card" aria-label="Log masuk Immich">
                <div class="brand-lockup">
                    <ImmichLogo size=56 />
                    <div class="brand-wordmark">
                        <span>"immich"</span>
                        <span class="rust-pill">"Rust"</span>
                    </div>
                    <p>
                        {move || {
                            if needs_setup.get() {
                                "Selamat datang! Buat akun admin pertama untuk memulai."
                            } else {
                                "Masuk ke pustaka foto & video pribadi Anda"
                            }
                        }}
                    </p>
                </div>

                <form
                    class="login-form"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        let is_setup = needs_setup.get_untracked();
                        let nm = name.get_untracked().trim().to_string();
                        let em = email.get_untracked().trim().to_string();
                        let pw = password.get_untracked();
                        if em.is_empty() || pw.is_empty() {
                            err.set("Masukkan email dan kata sandi Anda.".into());
                            return;
                        }
                        if is_setup && pw.len() < 6 {
                            err.set("Kata sandi minimal 6 karakter.".into());
                            return;
                        }
                        busy.set(true);
                        err.set(String::new());
                        leptos::task::spawn_local(async move {
                            if is_setup {
                                if let Err(msg) = api_json::<_, serde_json::Value>(
                                    "POST",
                                    "/api/auth/admin-sign-up",
                                    &AdminSignUpRequest {
                                        email: em.clone(),
                                        password: pw.clone(),
                                        name: if nm.is_empty() { "Admin".into() } else { nm },
                                    },
                                )
                                .await
                                {
                                    let _ = err.try_set(msg);
                                    let _ = busy.try_set(false);
                                    return;
                                }
                                let _ = needs_setup.try_set(false);
                            }
                            match api_json::<_, LoginResponse>(
                                "POST",
                                "/api/auth/login",
                                &LoginRequest {
                                    email: em,
                                    password: pw,
                                },
                            )
                            .await
                            {
                                Ok(res) => {
                                    set_stored_token(Some(&res.access_token));
                                    if let Ok(me) = api_get::<UserDto>("/api/users/me").await {
                                        on_logged_in.run(me);
                                    } else {
                                        on_logged_in.run(UserDto {
                                            id: res.user_id,
                                            email: res.user_email,
                                            name: res.name,
                                            is_admin: res.is_admin,
                                            profile_image_path: res.profile_image_path,
                                            avatar_color: "primary".into(),
                                            quota_size_in_bytes: None,
                                            quota_usage_in_bytes: 0,
                                            should_change_password: false,
                                        });
                                    }
                                }
                                Err(msg) => {
                                    let _ = err.try_set(msg);
                                }
                            }
                            let _ = busy.try_set(false);
                        });
                    }
                >
                    {move || {
                        needs_setup.get().then(|| {
                            view! {
                                <div class="field">
                                    <label for="immich-name">"Nama Admin"</label>
                                    <input
                                        id="immich-name"
                                        type="text"
                                        autocomplete="name"
                                        placeholder="Admin"
                                        prop:value=move || name.get()
                                        on:input=move |ev| {
                                            if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                                name.set(el.value());
                                            }
                                        }
                                    />
                                </div>
                            }
                        })
                    }}
                    <div class="field">
                        <label for="immich-email">"Email"</label>
                        <input
                            id="immich-email"
                            type="email"
                            autocomplete="email"
                            placeholder="nama@domain.com"
                            prop:value=move || email.get()
                            on:input=move |ev| {
                                if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                    email.set(el.value());
                                }
                            }
                        />
                    </div>
                    <div class="field">
                        <label for="immich-pw">"Kata sandi"</label>
                        <input
                            id="immich-pw"
                            type="password"
                            autocomplete="current-password"
                            placeholder="••••••••"
                            prop:value=move || password.get()
                            on:input=move |ev| {
                                if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                    password.set(el.value());
                                }
                            }
                        />
                    </div>

                    {move || {
                        let e = err.get();
                        (!e.is_empty()).then(|| view! { <p class="error-banner" role="alert">{e}</p> })
                    }}

                    <button type="submit" class="btn-primary" disabled=move || busy.get()>
                        {move || {
                            if busy.get() {
                                "Memproses…"
                            } else if needs_setup.get() {
                                "Buat Akun Admin"
                            } else {
                                "Masuk"
                            }
                        }}
                    </button>
                </form>
            </section>
        </main>
    }
}

#[component]
fn PhotoGridView(
    assets: RwSignal<Vec<AssetDto>>,
    selected: RwSignal<HashSet<String>>,
    selecting_mode: RwSignal<bool>,
    viewer_id: RwSignal<Option<String>>,
) -> impl IntoView {
    let grouped = Memo::new(move |_| {
        let list = assets.get();
        let mut groups: Vec<(String, Vec<AssetDto>)> = Vec::new();
        let mut last_key: Option<(i32, u32, u32)> = None;
        for a in list {
            let k = day_bucket_key(a.taken_at);
            if last_key == Some(k)
                && let Some((_, bucket)) = groups.last_mut()
            {
                bucket.push(a);
            } else {
                last_key = Some(k);
                groups.push((format_indo_day_header(a.taken_at), vec![a]));
            }
        }
        groups
    });

    view! {
        {move || {
            let sections = grouped.get();
            let is_sel_mode = selecting_mode.get() || !selected.get().is_empty();
            sections
                .into_iter()
                .map(|(day_label, items)| {
                    view! {
                        <section class="day-section">
                            <h3 class="day-title">{day_label}</h3>
                            <div
                                class="photo-grid"
                                data-selecting=if is_sel_mode { "true" } else { "false" }
                            >
                                {items
                                    .into_iter()
                                    .map(|item| {
                                        let id = item.id.clone();
                                        let id_chk = id.clone();
                                        let id_btn = id.clone();
                                        let id_sel_attr = id.clone();
                                        let id_chk_icon = id.clone();
                                        let thumb_src = media_url(&format!(
                                            "/api/assets/{id}/thumbnail?size=thumbnail"
                                        ));
                                        let is_video = item.asset_type == "VIDEO";
                                        let is_live = item.live_photo_video_id.is_some();
                                        let dur_txt = if is_video {
                                            format_video_duration(&item.duration)
                                        } else {
                                            String::new()
                                        };
                                        let is_fav = item.is_favorite;
                                        let fname_aria = item.original_file_name.clone();
                                        let fname_alt = item.original_file_name;

                                        view! {
                                            <div
                                                class="tile"
                                                data-selected=move || {
                                                    if selected.get().contains(&id_sel_attr) {
                                                        "true"
                                                    } else {
                                                        "false"
                                                    }
                                                }
                                            >
                                                <button
                                                    type="button"
                                                    class="tile-check"
                                                    aria-label="Pilih media"
                                                    on:click=move |ev| {
                                                        ev.stop_propagation();
                                                        let target = id_chk.clone();
                                                        selected.update(|s| {
                                                            if !s.remove(&target) {
                                                                s.insert(target);
                                                            }
                                                        });
                                                    }
                                                >
                                                    {move || {
                                                        selected.get().contains(&id_chk_icon).then(|| {
                                                            view! { <SvgIcon icon=Icon::Check size=14 /> }
                                                        })
                                                    }}
                                                </button>

                                                <button
                                                    type="button"
                                                    class="tile-open"
                                                    aria-label=fname_aria
                                                    on:click=move |_| {
                                                        if selecting_mode.get_untracked()
                                                            || !selected.get_untracked().is_empty()
                                                        {
                                                            let target = id_btn.clone();
                                                            selected.update(|s| {
                                                                if !s.remove(&target) {
                                                                    s.insert(target);
                                                                }
                                                            });
                                                        } else {
                                                            viewer_id.set(Some(id_btn.clone()));
                                                        }
                                                    }
                                                >
                                                    <img
                                                        src=thumb_src
                                                        alt=fname_alt
                                                        loading="lazy"
                                                        decoding="async"
                                                        draggable="false"
                                                    />
                                                </button>

                                                {if is_video {
                                                    Some(view! {
                                                        <span class="tile-badge-top">
                                                            <SvgIcon icon=Icon::Play size=11 filled=true />
                                                            {(!dur_txt.is_empty()).then_some(dur_txt)}
                                                        </span>
                                                    }.into_any())
                                                } else if is_live {
                                                    Some(view! {
                                                        <span class="tile-badge-top">
                                                            <SvgIcon icon=Icon::Live size=11 />
                                                            "LIVE"
                                                        </span>
                                                    }.into_any())
                                                } else {
                                                    None
                                                }}

                                                {is_fav.then(|| view! {
                                                    <span class="tile-fav">
                                                        <SvgIcon icon=Icon::Heart size=15 filled=true />
                                                    </span>
                                                })}
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        </section>
                    }
                })
                .collect_view()
        }}
    }
}

#[component]
fn SystemDashboardView(
    user: RwSignal<Option<UserDto>>,
    telemetry: RwSignal<SystemTelemetryDto>,
    on_toast: Callback<String>,
    on_logout: Callback<()>,
) -> impl IntoView {
    let sessions = RwSignal::new(Vec::<SessionInfoDto>::new());
    let api_keys = RwSignal::new(Vec::<ApiKeyDto>::new());
    let new_key_name = RwSignal::new(String::new());
    let created_secret = RwSignal::new(Option::<String>::None);

    let name_sig = RwSignal::new(
        user.get_untracked()
            .map(|u| u.name)
            .unwrap_or_default(),
    );
    let cur_pw = RwSignal::new(String::new());
    let new_pw = RwSignal::new(String::new());

    // Fetch telemetry, sessions, and API keys on mount
    {
        leptos::task::spawn_local(async move {
            if let Ok(t) = api_get::<SystemTelemetryDto>("/api/rust/telemetry").await {
                let _ = telemetry.try_set(t);
            }
            if let Ok(s) = api_get::<Vec<SessionInfoDto>>("/api/sessions").await {
                let _ = sessions.try_set(s);
            }
            if let Ok(k) = api_get::<Vec<ApiKeyDto>>("/api/api-keys").await {
                let _ = api_keys.try_set(k);
            }
        });
    }

    view! {
        <div class="page-header">
            <div>
                <h1>"Sistem & Penyimpanan (Full Rust)"</h1>
                <span class="page-sub">
                    "Mesin galeri foto native Rust menggantikan Docker, Node.js, Python, Postgres, dan Redis"
                </span>
            </div>
            <button
                type="button"
                class="btn-danger"
                on:click=move |_| on_logout.run(())
            >
                <SvgIcon icon=Icon::LogOut size=17 />
                "Keluar Akun"
            </button>
        </div>

        {move || {
            let tel = telemetry.get();
            let ram_pct = if tel.mem_total_bytes > 0 {
                ((tel.process_rss_bytes as f64 / tel.mem_total_bytes as f64) * 100.0).clamp(0.5, 100.0)
            } else {
                2.0
            };
            let disk_pct = if tel.disk_total_bytes > 0 {
                ((tel.disk_used_bytes as f64 / tel.disk_total_bytes as f64) * 100.0).clamp(0.5, 100.0)
            } else {
                0.0
            };

            view! {
                <div class="stats-grid">
                    <div class="stat-card">
                        <span class="stat-label">"RAM Proses Rust (VmRSS)"</span>
                        <span class="stat-value green">{format_bytes(tel.process_rss_bytes)}</span>
                        <div class="meter">
                            <i style=format!("width:{ram_pct:.1}%") />
                        </div>
                        <span class="stat-note">
                            {format!(
                                "VM Total: {} digunakan dari {}",
                                format_bytes(tel.mem_used_bytes),
                                format_bytes(tel.mem_total_bytes)
                            )}
                        </span>
                    </div>

                    <div class="stat-card">
                        <span class="stat-label">"Penyimpanan Disk Media"</span>
                        <span class="stat-value">{format_bytes(tel.disk_used_bytes)}</span>
                        <div class="meter">
                            <i style=format!("width:{disk_pct:.1}%") />
                        </div>
                        <span class="stat-note">
                            {format!(
                                "{} tersedia dari {}",
                                format_bytes(tel.disk_available_bytes),
                                format_bytes(tel.disk_total_bytes)
                            )}
                        </span>
                    </div>

                    <div class="stat-card">
                        <span class="stat-label">"Koleksi Foto & Video"</span>
                        <span class="stat-value">
                            {format!("{}", tel.photos_count + tel.videos_count)}
                        </span>
                        <span class="stat-note">
                            {format!(
                                "{} Foto · {} Video · {} Live Photo ({})",
                                tel.photos_count,
                                tel.videos_count,
                                tel.live_photos_count,
                                format_bytes(tel.media_bytes)
                            )}
                        </span>
                    </div>
                </div>
            }
        }}

        <div class="panel-card">
            <h2>"Profil Pengguna & Kata Sandi"</h2>
            <form
                class="login-form"
                style="max-width:460px"
                on:submit=move |ev| {
                    ev.prevent_default();
                    let nm = name_sig.get_untracked();
                    let cp = cur_pw.get_untracked();
                    let np = new_pw.get_untracked();
                    leptos::task::spawn_local(async move {
                        let req = UpdateProfileRequest {
                            name: Some(nm),
                            current_password: (!cp.is_empty()).then_some(cp),
                            new_password: (!np.is_empty()).then_some(np),
                        };
                        match api_json::<_, UserDto>("PUT", "/api/users/me", &req).await {
                            Ok(u) => {
                                let _ = user.try_set(Some(u));
                                let _ = cur_pw.try_set(String::new());
                                let _ = new_pw.try_set(String::new());
                                on_toast.run("Profil berhasil diperbarui".into());
                            }
                            Err(e) => on_toast.run(e),
                        }
                    });
                }
            >
                <div class="field">
                    <label>"Nama Tampilan"</label>
                    <input
                        type="text"
                        prop:value=move || name_sig.get()
                        on:input=move |ev| {
                            if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                name_sig.set(el.value());
                            }
                        }
                    />
                </div>
                <div class="field">
                    <label>"Kata Sandi Saat Ini (isi jika ingin ganti sandi)"</label>
                    <input
                        type="password"
                        autocomplete="current-password"
                        prop:value=move || cur_pw.get()
                        on:input=move |ev| {
                            if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                cur_pw.set(el.value());
                            }
                        }
                    />
                </div>
                <div class="field">
                    <label>"Kata Sandi Baru"</label>
                    <input
                        type="password"
                        autocomplete="new-password"
                        prop:value=move || new_pw.get()
                        on:input=move |ev| {
                            if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                new_pw.set(el.value());
                            }
                        }
                    />
                </div>
                <button type="submit" class="btn-primary" style="align-self:flex-start">
                    "Simpan Perubahan"
                </button>
            </form>
        </div>

        <div class="panel-card">
            <h2>"Kunci API (API Keys)"</h2>
            <form
                style="display:flex;gap:8px;max-width:460px;margin-bottom:14px"
                on:submit=move |ev| {
                    ev.prevent_default();
                    let nm = new_key_name.get_untracked();
                    leptos::task::spawn_local(async move {
                        match api_json::<_, ApiKeyDto>("POST", "/api/api-keys", &json!({ "name": nm })).await {
                            Ok(k) => {
                                let _ = created_secret.try_set(k.secret.clone());
                                let _ = new_key_name.try_set(String::new());
                                api_keys.update(|list| list.insert(0, k));
                                on_toast.run("API Key dibuat".into());
                            }
                            Err(e) => on_toast.run(e),
                        }
                    });
                }
            >
                <input
                    class="modal-input"
                    type="text"
                    placeholder="Nama kunci API (mis. iPhone Shortcut)"
                    prop:value=move || new_key_name.get()
                    on:input=move |ev| {
                        if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                            new_key_name.set(el.value());
                        }
                    }
                />
                <button type="submit" class="btn-primary">
                    <SvgIcon icon=Icon::Key size=16 />
                    "Buat"
                </button>
            </form>

            {move || created_secret.get().map(|sec| view! {
                <div class="kv-row" style="margin-bottom:12px;border:1px solid var(--accent)">
                    <span>"Salin kunci rahasia ini sekarang: " <b>{sec}</b></span>
                </div>
            })}

            <div class="kv-list">
                {move || {
                    let list = api_keys.get();
                    if list.is_empty() {
                        return view! { <span class="page-sub">"Belum ada API Key aktif."</span> }.into_any();
                    }
                    list.into_iter().map(|k| {
                        let kid = k.id.clone();
                        view! {
                            <div class="kv-row">
                                <div>
                                    <b>{k.name}</b>
                                    <div class="page-sub">{format_indo_datetime(k.created_at)}</div>
                                </div>
                                <button
                                    type="button"
                                    class="btn-danger"
                                    on:click=move |_| {
                                        let id_del = kid.clone();
                                        leptos::task::spawn_local(async move {
                                            let _: Result<serde_json::Value, _> =
                                                api_json("DELETE", &format!("/api/api-keys/{id_del}"), &json!({})).await;
                                            api_keys.update(|v| v.retain(|x| x.id != id_del));
                                        });
                                    }
                                >
                                    "Hapus"
                                </button>
                            </div>
                        }
                    }).collect_view().into_any()
                }}
            </div>
        </div>

        <div class="panel-card">
            <h2>"Sesi Perangkat Aktif"</h2>
            <div class="kv-list">
                {move || {
                    sessions.get().into_iter().map(|s| {
                        let sid = s.id.clone();
                        let label = format!(
                            "{} · {}{}",
                            if s.device_type.is_empty() { "Browser" } else { &s.device_type },
                            if s.device_os.is_empty() { "Web" } else { &s.device_os },
                            if s.current { " (Perangkat ini)" } else { "" }
                        );
                        view! {
                            <div class="kv-row">
                                <div>
                                    <b>{label}</b>
                                    <div class="page-sub">{format_indo_datetime(s.created_at)}</div>
                                </div>
                                {(!s.current).then(|| view! {
                                    <button
                                        type="button"
                                        class="btn-ghost"
                                        on:click=move |_| {
                                            let id_del = sid.clone();
                                            leptos::task::spawn_local(async move {
                                                let _: Result<serde_json::Value, _> =
                                                    api_json("DELETE", &format!("/api/sessions/{id_del}"), &json!({})).await;
                                                sessions.update(|v| v.retain(|x| x.id != id_del));
                                            });
                                        }
                                    >
                                        "Cabut"
                                    </button>
                                })}
                            </div>
                        }
                    }).collect_view()
                }}
            </div>
        </div>
    }
}

#[component]
fn App() -> impl IntoView {
    let auth_checking = RwSignal::new(true);
    let user = RwSignal::new(Option::<UserDto>::None);
    let theme = RwSignal::new(get_stored_theme());
    apply_theme_to_dom(&theme.get_untracked());

    let section = RwSignal::new(NavSection::Photos);
    let media_filter = RwSignal::new(String::from("all")); // "all" | "photos" | "videos" | "live"
    let camera_filter = RwSignal::new(String::new());
    let city_filter = RwSignal::new(String::new());
    let search_query = RwSignal::new(String::new());

    let assets = RwSignal::new(Vec::<AssetDto>::new());
    let total_assets = RwSignal::new(0usize);
    let has_more = RwSignal::new(false);
    let next_offset = RwSignal::new(0usize);
    let loading_assets = RwSignal::new(false);

    let albums = RwSignal::new(Vec::<AlbumDto>::new());
    let active_album = RwSignal::new(Option::<AlbumDto>::None);
    let explore = RwSignal::new(ExplorePayload::default());
    let telemetry = RwSignal::new(SystemTelemetryDto::default());

    let selected = RwSignal::new(HashSet::<String>::new());
    let selecting_mode = RwSignal::new(false);
    let viewer_id = RwSignal::new(Option::<String>::None);
    let modal = RwSignal::new(Option::<ModalDialog>::None);

    let upload_progress = RwSignal::new(Option::<(usize, usize)>::None);
    let toast_msg = RwSignal::new(String::new());
    let toast_seq = RwSignal::new(0u64);
    let refresh_tick = RwSignal::new(0u64);

    let show_toast = Callback::new(move |msg: String| {
        let seq = toast_seq.get_untracked().wrapping_add(1);
        toast_seq.set(seq);
        toast_msg.set(msg);
        leptos::task::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(2600).await;
            if toast_seq.try_get_untracked() == Some(seq) {
                let _ = toast_msg.try_set(String::new());
            }
        });
    });

    // Global keyboard navigation for Lightbox (`ArrowLeft`, `ArrowRight`, `Escape`)
    if let Some(win) = web_sys::window() {
        let on_key = Closure::wrap(Box::new(move |ev: KeyboardEvent| {
            let Some(cur) = viewer_id.try_get_untracked().flatten() else {
                return;
            };
            match ev.key().as_str() {
                "Escape" => {
                    let _ = viewer_id.try_set(None);
                }
                "ArrowRight" => {
                    let list = assets.try_get_untracked().unwrap_or_default();
                    if let Some(pos) = list.iter().position(|a| a.id == cur)
                        && let Some(nxt) = list.get(pos + 1)
                    {
                        let _ = viewer_id.try_set(Some(nxt.id.clone()));
                    }
                }
                "ArrowLeft" => {
                    let list = assets.try_get_untracked().unwrap_or_default();
                    if let Some(pos) = list.iter().position(|a| a.id == cur)
                        && pos > 0
                        && let Some(prv) = list.get(pos - 1)
                    {
                        let _ = viewer_id.try_set(Some(prv.id.clone()));
                    }
                }
                _ => {}
            }
        }) as Box<dyn FnMut(KeyboardEvent)>);
        let _ = win.add_event_listener_with_callback("keydown", on_key.as_ref().unchecked_ref());
        on_key.forget();
    }

    // Initial session check
    {
        leptos::task::spawn_local(async move {
            if let Ok(me) = api_get::<UserDto>("/api/users/me").await {
                let _ = user.try_set(Some(me));
            }
            let _ = auth_checking.try_set(false);
        });
    }

    // Reactive loader whenever user, section, filter, search, or refresh_tick changes
    Effect::new(move |_| {
        let Some(_me) = user.get() else {
            return;
        };
        let sec = section.get();
        let mf = media_filter.get();
        let cam = camera_filter.get();
        let cit = city_filter.get();
        let q = search_query.get();
        let _ = refresh_tick.get();

        let _ = selected.try_set(HashSet::new());
        let _ = selecting_mode.try_set(false);

        leptos::task::spawn_local(async move {
            if let Ok(t) = api_get::<SystemTelemetryDto>("/api/rust/telemetry").await {
                let _ = telemetry.try_set(t);
            }

            match sec {
                NavSection::Albums => {
                    if let Ok(list) = api_get::<Vec<AlbumDto>>("/api/albums").await {
                        let _ = albums.try_set(list);
                    }
                }
                NavSection::Explore => {
                    if let Ok(ex) = api_get::<ExplorePayload>("/api/explore").await {
                        let _ = explore.try_set(ex);
                    }
                }
                NavSection::AlbumView(album_id) => {
                    let _ = loading_assets.try_set(true);
                    if let Ok(det) =
                        api_get::<AlbumDetailDto>(&format!("/api/albums/{album_id}")).await
                    {
                        let len = det.assets.len();
                        let _ = active_album.try_set(Some(det.album));
                        let _ = assets.try_set(det.assets);
                        let _ = total_assets.try_set(len);
                        let _ = has_more.try_set(false);
                    }
                    let _ = loading_assets.try_set(false);
                }
                NavSection::System => {}
                other_sec => {
                    let view_param = match other_sec {
                        NavSection::Favorites => "favorites",
                        NavSection::Archive => "archive",
                        NavSection::Trash => "trash",
                        _ => match mf.as_str() {
                            "photos" => "photos",
                            "videos" => "videos",
                            "live" => "live",
                            _ => "timeline",
                        },
                    };
                    let enc_q: String =
                        url::form_urlencoded::byte_serialize(q.trim().as_bytes()).collect();
                    let enc_cam: String =
                        url::form_urlencoded::byte_serialize(cam.trim().as_bytes()).collect();
                    let enc_cit: String =
                        url::form_urlencoded::byte_serialize(cit.trim().as_bytes()).collect();
                    let url_str = format!(
                        "/api/assets?view={view_param}&limit=240&offset=0&q={enc_q}&camera={enc_cam}&city={enc_cit}"
                    );
                    let _ = loading_assets.try_set(true);
                    if let Ok(page) = api_get::<AssetsPageResponse>(&url_str).await {
                        let _ = assets.try_set(page.items);
                        let _ = total_assets.try_set(page.total);
                        let _ = has_more.try_set(page.has_more);
                        let _ = next_offset.try_set(page.next_offset);
                    }
                    let _ = loading_assets.try_set(false);
                }
            }
        });
    });

    let load_more = move |_| {
        if loading_assets.get_untracked() || !has_more.get_untracked() {
            return;
        }
        let sec = section.get_untracked();
        let mf = media_filter.get_untracked();
        let view_param = match sec {
            NavSection::Favorites => "favorites",
            NavSection::Archive => "archive",
            NavSection::Trash => "trash",
            _ => match mf.as_str() {
                "photos" => "photos",
                "videos" => "videos",
                "live" => "live",
                _ => "timeline",
            },
        };
        let q = search_query.get_untracked();
        let cam = camera_filter.get_untracked();
        let cit = city_filter.get_untracked();
        let off = next_offset.get_untracked();
        let enc_q: String = url::form_urlencoded::byte_serialize(q.trim().as_bytes()).collect();
        let enc_cam: String = url::form_urlencoded::byte_serialize(cam.trim().as_bytes()).collect();
        let enc_cit: String = url::form_urlencoded::byte_serialize(cit.trim().as_bytes()).collect();
        let url_str = format!(
            "/api/assets?view={view_param}&limit=240&offset={off}&q={enc_q}&camera={enc_cam}&city={enc_cit}"
        );
        loading_assets.set(true);
        leptos::task::spawn_local(async move {
            if let Ok(page) = api_get::<AssetsPageResponse>(&url_str).await {
                assets.update(|cur| cur.extend(page.items));
                let _ = total_assets.try_set(page.total);
                let _ = has_more.try_set(page.has_more);
                let _ = next_offset.try_set(page.next_offset);
            }
            let _ = loading_assets.try_set(false);
        });
    };

    let do_refresh = Callback::new(move |_: ()| {
        refresh_tick.update(|n| *n = n.wrapping_add(1));
    });

    let do_logout = Callback::new(move |_: ()| {
        leptos::task::spawn_local(async move {
            let _: Result<serde_json::Value, _> = api_json("POST", "/api/auth/logout", &json!({})).await;
            set_stored_token(None);
            let _ = user.try_set(None);
        });
    });

    let go_section = move |next_sec: NavSection| {
        camera_filter.set(String::new());
        city_filter.set(String::new());
        if next_sec != NavSection::Photos {
            media_filter.set("all".into());
        }
        section.set(next_sec);
    };

    view! {
        {move || {
            if auth_checking.get() {
                return view! {
                    <main class="login-screen">
                        <div class="brand-lockup">
                            <ImmichLogo size=54 />
                            <p>"Memuat Immich Rust…"</p>
                        </div>
                    </main>
                }
                .into_any();
            }

            let Some(me) = user.get() else {
                return view! {
                    <LoginView on_logged_in=Callback::new(move |u| user.set(Some(u))) />
                }
                .into_any();
            };

            let avatar_initial = me
                .name
                .chars()
                .next()
                .unwrap_or('U')
                .to_uppercase()
                .to_string();
            let has_avatar = !me.profile_image_path.is_empty();
            let avatar_src = media_url(&format!("/api/users/profile-image/{}", me.id));

            view! {
                <div class="app-shell">
                    <aside class="sidebar" aria-label="Navigasi utama">
                        <div class="side-brand">
                            <ImmichLogo size=32 />
                            <span>"immich"</span>
                            <span class="rust-pill">"Rust"</span>
                        </div>

                        <button
                            type="button"
                            class="nav-btn"
                            data-active=move || if section.get() == NavSection::Photos { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Photos)
                        >
                            <SvgIcon icon=Icon::Image size=20 />
                            <span>"Foto"</span>
                        </button>
                        <button
                            type="button"
                            class="nav-btn"
                            data-active=move || if section.get() == NavSection::Explore { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Explore)
                        >
                            <SvgIcon icon=Icon::Compass size=20 />
                            <span>"Jelajahi"</span>
                        </button>
                        <button
                            type="button"
                            class="nav-btn"
                            data-active=move || if matches!(section.get(), NavSection::Albums | NavSection::AlbumView(_)) { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Albums)
                        >
                            <SvgIcon icon=Icon::FolderHeart size=20 />
                            <span>"Album"</span>
                        </button>
                        <button
                            type="button"
                            class="nav-btn"
                            data-active=move || if section.get() == NavSection::Favorites { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Favorites)
                        >
                            <SvgIcon icon=Icon::Heart size=20 />
                            <span>"Favorit"</span>
                        </button>
                        <button
                            type="button"
                            class="nav-btn"
                            data-active=move || if section.get() == NavSection::Archive { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Archive)
                        >
                            <SvgIcon icon=Icon::Archive size=20 />
                            <span>"Arsip"</span>
                        </button>
                        <button
                            type="button"
                            class="nav-btn"
                            data-active=move || if section.get() == NavSection::Trash { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Trash)
                        >
                            <SvgIcon icon=Icon::Trash size=20 />
                            <span>"Sampah"</span>
                        </button>
                        <button
                            type="button"
                            class="nav-btn"
                            data-active=move || if section.get() == NavSection::System { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::System)
                        >
                            <SvgIcon icon=Icon::Cpu size=20 />
                            <span>"Sistem & RAM"</span>
                        </button>

                        <div class="nav-spacer" />

                        {move || {
                            let tel = telemetry.get();
                            let disk_pct = if tel.disk_total_bytes > 0 {
                                ((tel.disk_used_bytes as f64 / tel.disk_total_bytes as f64) * 100.0).clamp(1.0, 100.0)
                            } else {
                                5.0
                            };
                            view! {
                                <div class="side-ram-card">
                                    <div class="side-ram-top">
                                        <span>"RAM Rust"</span>
                                        <span>{format_bytes(tel.process_rss_bytes)}</span>
                                    </div>
                                    <div class="meter">
                                        <i style=format!("width:{disk_pct:.1}%") />
                                    </div>
                                    <div class="side-ram-sub">
                                        {format!(
                                            "Disk: {} / {}",
                                            format_bytes(tel.disk_used_bytes),
                                            format_bytes(tel.disk_total_bytes)
                                        )}
                                    </div>
                                </div>
                            }
                        }}
                    </aside>

                    <div class="workspace">
                        <header class="topbar">
                            <button
                                type="button"
                                class="mobile-logo"
                                aria-label="Beranda Foto"
                                on:click=move |_| go_section(NavSection::Photos)
                            >
                                <ImmichLogo size=30 />
                            </button>

                            <div class="search-pill">
                                <SvgIcon icon=Icon::Search size=18 />
                                <input
                                    type="search"
                                    aria-label="Cari foto atau video"
                                    placeholder="Cari berkas, iPhone 11, tempat…"
                                    prop:value=move || search_query.get()
                                    on:input=move |ev| {
                                        if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                            let val = el.value();
                                            if !val.trim().is_empty()
                                                && matches!(section.get_untracked(), NavSection::Explore | NavSection::Albums | NavSection::System)
                                            {
                                                section.set(NavSection::Photos);
                                            }
                                            search_query.set(val);
                                        }
                                    }
                                />
                                {move || (!search_query.get().is_empty()).then(|| view! {
                                    <button
                                        type="button"
                                        aria-label="Bersihkan pencarian"
                                        on:click=move |_| search_query.set(String::new())
                                    >
                                        <SvgIcon icon=Icon::Close size=16 />
                                    </button>
                                })}
                            </div>

                            <div class="top-actions">
                                <button
                                    type="button"
                                    class="btn-primary"
                                    on:click=move |_| trigger_file_picker()
                                >
                                    <SvgIcon icon=Icon::Upload size=17 />
                                    <span>"Unggah"</span>
                                </button>

                                <button
                                    type="button"
                                    class="icon-btn"
                                    aria-label="Ubah tema terang/gelap"
                                    on:click=move |_| {
                                        let next = if theme.get_untracked() == "dark" {
                                            "light"
                                        } else {
                                            "dark"
                                        };
                                        theme.set(next.to_string());
                                        apply_theme_to_dom(next);
                                    }
                                >
                                    {move || if theme.get() == "dark" {
                                        view! { <SvgIcon icon=Icon::Sun size=18 /> }.into_any()
                                    } else {
                                        view! { <SvgIcon icon=Icon::Moon size=18 /> }.into_any()
                                    }}
                                </button>

                                <button
                                    type="button"
                                    class="user-pill"
                                    title=format!("{} ({})", me.name, me.email)
                                    on:click=move |_| go_section(NavSection::System)
                                >
                                    {if has_avatar {
                                        view! { <img src=avatar_src alt=me.name.clone() /> }.into_any()
                                    } else {
                                        view! { <span>{avatar_initial}</span> }.into_any()
                                    }}
                                </button>
                            </div>
                        </header>

                        {move || upload_progress.get().map(|(done, total)| {
                            let pct = ((done as f64 / total.max(1) as f64) * 100.0).clamp(4.0, 100.0);
                            view! {
                                <div class="upload-banner">
                                    <strong>{format!("Mengunggah {done}/{total} media…")}</strong>
                                    <div class="meter">
                                        <i style=format!("width:{pct:.1}%") />
                                    </div>
                                </div>
                            }
                        })}

                        {move || {
                            let sel_set = selected.get();
                            let count = sel_set.len();
                            (count > 0 || selecting_mode.get()).then(|| {
                                let in_trash = section.get() == NavSection::Trash;
                                let in_arch = section.get() == NavSection::Archive;
                                view! {
                                    <div class="selection-bar">
                                        <button
                                            type="button"
                                            class="btn-ghost"
                                            on:click=move |_| {
                                                selected.set(HashSet::new());
                                                selecting_mode.set(false);
                                            }
                                        >
                                            <SvgIcon icon=Icon::Close size=16 />
                                            "Batal"
                                        </button>
                                        <span class="selection-count">{format!("{count} dipilih")}</span>
                                        <button
                                            type="button"
                                            class="btn-ghost"
                                            on:click=move |_| {
                                                let all_ids: HashSet<String> =
                                                    assets.get_untracked().into_iter().map(|a| a.id).collect();
                                                selected.set(all_ids);
                                            }
                                        >
                                            "Pilih semua"
                                        </button>

                                        {if in_trash {
                                            view! {
                                                <>
                                                    <button
                                                        type="button"
                                                        class="btn-ghost"
                                                        disabled=count == 0
                                                        on:click=move |_| {
                                                            let ids: Vec<String> = selected.get_untracked().into_iter().collect();
                                                            leptos::task::spawn_local(async move {
                                                                if api_json::<_, serde_json::Value>(
                                                                    "POST",
                                                                    "/api/assets/bulk",
                                                                    &BulkActionRequest {
                                                                        ids,
                                                                        restore: Some(true),
                                                                        ..Default::default()
                                                                    },
                                                                ).await.is_ok() {
                                                                    show_toast.run("Media dipulihkan".into());
                                                                    do_refresh.run(());
                                                                }
                                                            });
                                                        }
                                                    >
                                                        "Pulihkan"
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="btn-danger"
                                                        disabled=count == 0
                                                        on:click=move |_| {
                                                            let ids: Vec<String> = selected.get_untracked().into_iter().collect();
                                                            leptos::task::spawn_local(async move {
                                                                if api_json::<_, serde_json::Value>(
                                                                    "POST",
                                                                    "/api/assets/bulk",
                                                                    &BulkActionRequest {
                                                                        ids,
                                                                        force_delete: Some(true),
                                                                        ..Default::default()
                                                                    },
                                                                ).await.is_ok() {
                                                                    show_toast.run("Dihapus permanen".into());
                                                                    do_refresh.run(());
                                                                }
                                                            });
                                                        }
                                                    >
                                                        "Hapus Permanen"
                                                    </button>
                                                </>
                                            }.into_any()
                                        } else {
                                            view! {
                                                <>
                                                    <button
                                                        type="button"
                                                        class="btn-ghost"
                                                        disabled=count == 0
                                                        on:click=move |_| {
                                                            let ids: Vec<String> = selected.get_untracked().into_iter().collect();
                                                            leptos::task::spawn_local(async move {
                                                                if api_json::<_, serde_json::Value>(
                                                                    "POST",
                                                                    "/api/assets/bulk",
                                                                    &BulkActionRequest {
                                                                        ids,
                                                                        is_favorite: Some(true),
                                                                        ..Default::default()
                                                                    },
                                                                ).await.is_ok() {
                                                                    show_toast.run("Ditambahkan ke Favorit".into());
                                                                    do_refresh.run(());
                                                                }
                                                            });
                                                        }
                                                    >
                                                        <SvgIcon icon=Icon::Heart size=16 />
                                                        "Favorit"
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="btn-ghost"
                                                        disabled=count == 0
                                                        on:click=move |_| {
                                                            leptos::task::spawn_local(async move {
                                                                if let Ok(list) = api_get::<Vec<AlbumDto>>("/api/albums").await {
                                                                    let _ = albums.try_set(list);
                                                                }
                                                                let _ = modal.try_set(Some(ModalDialog::PickAlbum));
                                                            });
                                                        }
                                                    >
                                                        <SvgIcon icon=Icon::Plus size=16 />
                                                        "Album"
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="btn-ghost"
                                                        disabled=count == 0
                                                        on:click=move |_| {
                                                            let ids: Vec<String> = selected.get_untracked().into_iter().collect();
                                                            let next_arch = !in_arch;
                                                            leptos::task::spawn_local(async move {
                                                                if api_json::<_, serde_json::Value>(
                                                                    "POST",
                                                                    "/api/assets/bulk",
                                                                    &BulkActionRequest {
                                                                        ids,
                                                                        is_archived: Some(next_arch),
                                                                        ..Default::default()
                                                                    },
                                                                ).await.is_ok() {
                                                                    show_toast.run(if next_arch { "Diarsipkan".into() } else { "Dikembalikan".into() });
                                                                    do_refresh.run(());
                                                                }
                                                            });
                                                        }
                                                    >
                                                        <SvgIcon icon=Icon::Archive size=16 />
                                                        {if in_arch { "Keluarkan" } else { "Arsip" }}
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="btn-danger"
                                                        disabled=count == 0
                                                        on:click=move |_| {
                                                            let ids: Vec<String> = selected.get_untracked().into_iter().collect();
                                                            leptos::task::spawn_local(async move {
                                                                if api_json::<_, serde_json::Value>(
                                                                    "POST",
                                                                    "/api/assets/bulk",
                                                                    &BulkActionRequest {
                                                                        ids,
                                                                        trash: Some(true),
                                                                        ..Default::default()
                                                                    },
                                                                ).await.is_ok() {
                                                                    show_toast.run("Dipindahkan ke Sampah".into());
                                                                    do_refresh.run(());
                                                                }
                                                            });
                                                        }
                                                    >
                                                        <SvgIcon icon=Icon::Trash size=16 />
                                                        "Sampah"
                                                    </button>
                                                </>
                                            }.into_any()
                                        }}
                                    </div>
                                }
                            })
                        }}

                        <main class="content-area">
                            {move || match section.get() {
                                NavSection::System => view! {
                                    <SystemDashboardView
                                        user=user
                                        telemetry=telemetry
                                        on_toast=show_toast
                                        on_logout=do_logout
                                    />
                                }
                                .into_any(),

                                NavSection::Explore => {
                                    let ex = explore.get();
                                    view! {
                                        <div class="page-header">
                                            <div>
                                                <h1>"Jelajahi Pustaka"</h1>
                                                <span class="page-sub">
                                                    "Filter cepat berdasarkan jenis media, perangkat kamera, dan lokasi pengambilan"
                                                </span>
                                            </div>
                                        </div>

                                        <div class="stats-grid">
                                            <button
                                                type="button"
                                                class="stat-card"
                                                style="text-align:left"
                                                on:click=move |_| {
                                                    media_filter.set("photos".into());
                                                    section.set(NavSection::Photos);
                                                }
                                            >
                                                <span class="stat-label">"Foto"</span>
                                                <span class="stat-value">{ex.photos_count.to_string()}</span>
                                                <span class="stat-note">"Lihat semua foto di lini masa →"</span>
                                            </button>
                                            <button
                                                type="button"
                                                class="stat-card"
                                                style="text-align:left"
                                                on:click=move |_| {
                                                    media_filter.set("videos".into());
                                                    section.set(NavSection::Photos);
                                                }
                                            >
                                                <span class="stat-label">"Video"</span>
                                                <span class="stat-value">{ex.videos_count.to_string()}</span>
                                                <span class="stat-note">"Streaming HTTP Range instan →"</span>
                                            </button>
                                            <button
                                                type="button"
                                                class="stat-card"
                                                style="text-align:left"
                                                on:click=move |_| {
                                                    media_filter.set("live".into());
                                                    section.set(NavSection::Photos);
                                                }
                                            >
                                                <span class="stat-label">"iPhone Live Photos"</span>
                                                <span class="stat-value">{ex.live_photos_count.to_string()}</span>
                                                <span class="stat-note">"Foto hidup dengan klip video →"</span>
                                            </button>
                                            <button
                                                type="button"
                                                class="stat-card"
                                                style="text-align:left"
                                                on:click=move |_| go_section(NavSection::Archive)
                                            >
                                                <span class="stat-label">"Arsip & Sampah"</span>
                                                <span class="stat-value">
                                                    {format!("{} / {}", ex.archived_count, ex.trashed_count)}
                                                </span>
                                                <span class="stat-note">"Kelola arsip tersembunyi →"</span>
                                            </button>
                                        </div>

                                        {(!ex.cameras.is_empty()).then(|| {
                                            let cams = ex.cameras.clone();
                                            view! {
                                                <div class="panel-card">
                                                    <h2>"Perangkat & Kamera"</h2>
                                                    <div class="kv-list">
                                                        {cams.into_iter().map(|c| {
                                                            let lbl = c.label.clone();
                                                            let lbl_click = c.label;
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="kv-row"
                                                                    on:click=move |_| {
                                                                        camera_filter.set(lbl_click.clone());
                                                                        media_filter.set("all".into());
                                                                        section.set(NavSection::Photos);
                                                                    }
                                                                >
                                                                    <span style="display:flex;align-items:center;gap:10px">
                                                                        <SvgIcon icon=Icon::Camera size=18 />
                                                                        <b>{lbl}</b>
                                                                    </span>
                                                                    <span class="page-sub">{format!("{} item →", c.count)}</span>
                                                                </button>
                                                            }
                                                        }).collect_view()}
                                                    </div>
                                                </div>
                                            }
                                        })}

                                        {(!ex.places.is_empty()).then(|| {
                                            let pls = ex.places;
                                            view! {
                                                <div class="panel-card">
                                                    <h2>"Tempat & Kota"</h2>
                                                    <div class="cards-grid">
                                                        {pls.into_iter().map(|p| {
                                                            let city_c = p.city.clone();
                                                            let cover = media_url(&format!(
                                                                "/api/assets/{}/thumbnail?size=thumbnail",
                                                                p.cover_asset_id
                                                            ));
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="album-card"
                                                                    on:click=move |_| {
                                                                        city_filter.set(city_c.clone());
                                                                        media_filter.set("all".into());
                                                                        section.set(NavSection::Photos);
                                                                    }
                                                                >
                                                                    <div class="album-cover">
                                                                        <img src=cover alt=p.city.clone() loading="lazy" />
                                                                    </div>
                                                                    <div class="album-meta">
                                                                        <b>{p.city}</b>
                                                                        <small>
                                                                            {if p.country.is_empty() {
                                                                                format!("{} media", p.count)
                                                                            } else {
                                                                                format!("{} · {} media", p.country, p.count)
                                                                            }}
                                                                        </small>
                                                                    </div>
                                                                </button>
                                                            }
                                                        }).collect_view()}
                                                    </div>
                                                </div>
                                            }
                                        })}
                                    }
                                    .into_any()
                                }

                                NavSection::Albums => {
                                    let list = albums.get();
                                    view! {
                                        <div class="page-header">
                                            <div>
                                                <h1>"Album"</h1>
                                                <span class="page-sub">{format!("{} album tersimpan", list.len())}</span>
                                            </div>
                                            <button
                                                type="button"
                                                class="btn-primary"
                                                on:click=move |_| {
                                                    modal.set(Some(ModalDialog::CreateAlbum {
                                                        with_selected: false,
                                                    }));
                                                }
                                            >
                                                <SvgIcon icon=Icon::Plus size=17 />
                                                "Buat Album"
                                            </button>
                                        </div>

                                        {if list.is_empty() {
                                            view! {
                                                <div class="empty-state">
                                                    <SvgIcon icon=Icon::FolderHeart size=42 />
                                                    <strong>"Belum ada album"</strong>
                                                    <span>"Kelompokkan momen favorit Anda ke dalam album."</span>
                                                </div>
                                            }
                                            .into_any()
                                        } else {
                                            view! {
                                                <div class="cards-grid">
                                                    {list.into_iter().map(|al| {
                                                        let aid = al.id.clone();
                                                        let thumb = al.album_thumbnail_asset_id.map(|tid| {
                                                            media_url(&format!("/api/assets/{tid}/thumbnail?size=thumbnail"))
                                                        });
                                                        view! {
                                                            <button
                                                                type="button"
                                                                class="album-card"
                                                                on:click=move |_| section.set(NavSection::AlbumView(aid.clone()))
                                                            >
                                                                <div class="album-cover">
                                                                    {match thumb {
                                                                        Some(src) => view! { <img src=src alt=al.album_name.clone() loading="lazy" /> }.into_any(),
                                                                        None => view! { <SvgIcon icon=Icon::FolderHeart size=36 /> }.into_any(),
                                                                    }}
                                                                </div>
                                                                <div class="album-meta">
                                                                    <b>{al.album_name}</b>
                                                                    <small>{format!("{} item", al.asset_count)}</small>
                                                                </div>
                                                            </button>
                                                        }
                                                    }).collect_view()}
                                                </div>
                                            }
                                            .into_any()
                                        }}
                                    }
                                    .into_any()
                                }

                                sec_other => {
                                    let is_trash = sec_other == NavSection::Trash;
                                    let is_album_detail = matches!(sec_other, NavSection::AlbumView(_));
                                    let album_info = active_album.get();
                                    let title = match &sec_other {
                                        NavSection::Favorites => "Favorit".to_string(),
                                        NavSection::Archive => "Arsip".to_string(),
                                        NavSection::Trash => "Sampah".to_string(),
                                        NavSection::AlbumView(_) => album_info
                                            .as_ref()
                                            .map(|a| a.album_name.clone())
                                            .unwrap_or_else(|| "Album".into()),
                                        _ => "Foto".to_string(),
                                    };
                                    let tot = total_assets.get();
                                    let cam_f = camera_filter.get();
                                    let cit_f = city_filter.get();

                                    view! {
                                        <div class="page-header">
                                            <div style="display:flex;align-items:center;gap:10px">
                                                {is_album_detail.then(|| view! {
                                                    <button
                                                        type="button"
                                                        class="icon-btn"
                                                        aria-label="Kembali ke Album"
                                                        on:click=move |_| section.set(NavSection::Albums)
                                                    >
                                                        <SvgIcon icon=Icon::ChevronLeft size=20 />
                                                    </button>
                                                })}
                                                <div>
                                                    <h1>{title}</h1>
                                                    <span class="page-sub">{format!("{tot} media")}</span>
                                                </div>
                                            </div>

                                            <div style="display:flex;gap:8px;align-items:center">
                                                <button
                                                    type="button"
                                                    class="btn-ghost"
                                                    on:click=move |_| selecting_mode.update(|b| *b = !*b)
                                                >
                                                    <SvgIcon icon=Icon::Check size=16 />
                                                    "Pilih"
                                                </button>

                                                {(is_trash && tot > 0).then(|| view! {
                                                    <button
                                                        type="button"
                                                        class="btn-danger"
                                                        on:click=move |_| {
                                                            leptos::task::spawn_local(async move {
                                                                if api_json::<_, serde_json::Value>("POST", "/api/trash/empty", &json!({})).await.is_ok() {
                                                                    show_toast.run("Sampah dikosongkan".into());
                                                                    do_refresh.run(());
                                                                }
                                                            });
                                                        }
                                                    >
                                                        <SvgIcon icon=Icon::Trash size=16 />
                                                        "Kosongkan Sampah"
                                                    </button>
                                                })}

                                                {if let NavSection::AlbumView(al_id) = sec_other.clone() {
                                                    Some(view! {
                                                        <button
                                                            type="button"
                                                            class="btn-danger"
                                                            on:click=move |_| {
                                                                let id_del = al_id.clone();
                                                                leptos::task::spawn_local(async move {
                                                                    let _: Result<serde_json::Value, _> =
                                                                        api_json("DELETE", &format!("/api/albums/{id_del}"), &json!({})).await;
                                                                    show_toast.run("Album dihapus".into());
                                                                    section.set(NavSection::Albums);
                                                                });
                                                            }
                                                        >
                                                            "Hapus Album"
                                                        </button>
                                                    })
                                                } else {
                                                    None
                                                }}
                                            </div>
                                        </div>

                                        {(sec_other == NavSection::Photos).then(|| {
                                            let cur_mf = media_filter.get();
                                            view! {
                                                <div class="filter-chips">
                                                    {[
                                                        ("all", "Semua"),
                                                        ("photos", "Foto"),
                                                        ("videos", "Video"),
                                                        ("live", "Live Photo"),
                                                    ]
                                                    .into_iter()
                                                    .map(|(k, lbl)| {
                                                        let active = cur_mf == k;
                                                        let k_owned = k.to_string();
                                                        view! {
                                                            <button
                                                                type="button"
                                                                class="chip"
                                                                data-active=if active { "true" } else { "false" }
                                                                on:click=move |_| media_filter.set(k_owned.clone())
                                                            >
                                                                {lbl}
                                                            </button>
                                                        }
                                                    })
                                                    .collect_view()}

                                                    {(!cam_f.is_empty()).then(|| view! {
                                                        <button
                                                            type="button"
                                                            class="chip"
                                                            data-active="true"
                                                            on:click=move |_| camera_filter.set(String::new())
                                                        >
                                                            {format!("Kamera: {cam_f} ✕")}
                                                        </button>
                                                    })}

                                                    {(!cit_f.is_empty()).then(|| view! {
                                                        <button
                                                            type="button"
                                                            class="chip"
                                                            data-active="true"
                                                            on:click=move |_| city_filter.set(String::new())
                                                        >
                                                            {format!("Kota: {cit_f} ✕")}
                                                        </button>
                                                    })}
                                                </div>
                                            }
                                        })}

                                        {move || {
                                            if assets.get().is_empty() && !loading_assets.get() {
                                                view! {
                                                    <div class="empty-state">
                                                        <SvgIcon icon=Icon::Image size=44 />
                                                        <strong>"Tidak ada media di tampilan ini"</strong>
                                                        <span>"Unggah foto atau video baru menggunakan tombol Unggah di atas."</span>
                                                    </div>
                                                }
                                                .into_any()
                                            } else {
                                                view! {
                                                    <>
                                                        <PhotoGridView
                                                            assets=assets
                                                            selected=selected
                                                            selecting_mode=selecting_mode
                                                            viewer_id=viewer_id
                                                        />
                                                        {move || has_more.get().then(|| view! {
                                                            <div class="load-more-wrap">
                                                                <button
                                                                    type="button"
                                                                    class="btn-ghost"
                                                                    disabled=move || loading_assets.get()
                                                                    on:click=load_more
                                                                >
                                                                    {move || if loading_assets.get() {
                                                                        "Memuat…"
                                                                    } else {
                                                                        "Tampilkan lebih banyak"
                                                                    }}
                                                                </button>
                                                            </div>
                                                        })}
                                                    </>
                                                }
                                                .into_any()
                                            }
                                        }}
                                    }
                                    .into_any()
                                }
                            }}
                        </main>
                    </div>

                    <nav class="mobile-tabs" aria-label="Menu bawah">
                        <button
                            type="button"
                            data-active=move || if section.get() == NavSection::Photos { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Photos)
                        >
                            <SvgIcon icon=Icon::Image size=21 />
                            <span>"Foto"</span>
                        </button>
                        <button
                            type="button"
                            data-active=move || if section.get() == NavSection::Explore { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Explore)
                        >
                            <SvgIcon icon=Icon::Compass size=21 />
                            <span>"Jelajahi"</span>
                        </button>
                        <button
                            type="button"
                            data-active=move || if matches!(section.get(), NavSection::Albums | NavSection::AlbumView(_)) { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Albums)
                        >
                            <SvgIcon icon=Icon::FolderHeart size=21 />
                            <span>"Album"</span>
                        </button>
                        <button
                            type="button"
                            data-active=move || if section.get() == NavSection::Favorites { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::Favorites)
                        >
                            <SvgIcon icon=Icon::Heart size=21 />
                            <span>"Favorit"</span>
                        </button>
                        <button
                            type="button"
                            data-active=move || if section.get() == NavSection::System { "true" } else { "false" }
                            on:click=move |_| go_section(NavSection::System)
                        >
                            <SvgIcon icon=Icon::Cpu size=21 />
                            <span>"Sistem"</span>
                        </button>
                    </nav>
                </div>

                <input
                    id="immich-upload-picker"
                    class="sr-only"
                    tabindex="-1"
                    type="file"
                    multiple=true
                    accept="image/*,video/*,.heic,.heif,.mov,.mp4"
                    on:change=move |ev| {
                        let Some(inp) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else {
                            return;
                        };
                        let Some(files) = inp.files() else { return };
                        let len = files.length() as usize;
                        if len == 0 {
                            return;
                        }
                        let mut vec_files = Vec::with_capacity(len);
                        for i in 0..files.length() {
                            if let Some(f) = files.get(i) {
                                vec_files.push(f);
                            }
                        }
                        inp.set_value("");
                        upload_progress.set(Some((0, vec_files.len())));
                        leptos::task::spawn_local(async move {
                            let total = vec_files.len();
                            let mut created = 0usize;
                            let mut dup = 0usize;
                            for (idx, file) in vec_files.into_iter().enumerate() {
                                let _ = upload_progress.try_set(Some((idx + 1, total)));
                                match api_upload_file(&file).await {
                                    Ok(res) => {
                                        if res.status == "duplicate" {
                                            dup += 1;
                                        } else {
                                            created += 1;
                                        }
                                    }
                                    Err(e) => show_toast.run(e),
                                }
                            }
                            let _ = upload_progress.try_set(None);
                            if dup > 0 {
                                show_toast.run(format!("{created} diunggah · {dup} duplikat dilewati"));
                            } else {
                                show_toast.run(format!("{created} media berhasil diunggah"));
                            }
                            do_refresh.run(());
                        });
                    }
                />

                <LightboxViewer
                    assets=assets
                    viewer_id=viewer_id
                    on_toast=show_toast
                    on_refresh=do_refresh
                />

                {move || modal.get().map(|m| match m {
                    ModalDialog::CreateAlbum { with_selected } => {
                        let album_name = RwSignal::new(String::new());
                        let album_desc = RwSignal::new(String::new());
                        view! {
                            <div class="modal-backdrop" on:click=move |_| modal.set(None)>
                                <form
                                    class="modal-card"
                                    on:click=move |ev| ev.stop_propagation()
                                    on:submit=move |ev| {
                                        ev.prevent_default();
                                        let nm = album_name.get_untracked().trim().to_string();
                                        if nm.is_empty() {
                                            return;
                                        }
                                        let desc = album_desc.get_untracked();
                                        let ids: Vec<String> = if with_selected {
                                            selected.get_untracked().into_iter().collect()
                                        } else {
                                            vec![]
                                        };
                                        leptos::task::spawn_local(async move {
                                            match api_json::<_, AlbumDto>(
                                                "POST",
                                                "/api/albums",
                                                &CreateAlbumRequest {
                                                    album_name: nm,
                                                    description: desc,
                                                    asset_ids: ids,
                                                },
                                            )
                                            .await
                                            {
                                                Ok(created) => {
                                                    let _ = modal.try_set(None);
                                                    let _ = selected.try_set(HashSet::new());
                                                    show_toast.run("Album berhasil dibuat".into());
                                                    let _ = section.try_set(NavSection::AlbumView(created.id));
                                                }
                                                Err(e) => show_toast.run(e),
                                            }
                                        });
                                    }
                                >
                                    <h3>"Buat Album Baru"</h3>
                                    <input
                                        class="modal-input"
                                        type="text"
                                        placeholder="Judul album"
                                        prop:value=move || album_name.get()
                                        on:input=move |ev| {
                                            if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                                album_name.set(el.value());
                                            }
                                        }
                                    />
                                    <input
                                        class="modal-input"
                                        type="text"
                                        placeholder="Deskripsi (opsional)"
                                        prop:value=move || album_desc.get()
                                        on:input=move |ev| {
                                            if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) {
                                                album_desc.set(el.value());
                                            }
                                        }
                                    />
                                    <div class="modal-actions">
                                        <button type="button" class="btn-ghost" on:click=move |_| modal.set(None)>
                                            "Batal"
                                        </button>
                                        <button type="submit" class="btn-primary">"Simpan"</button>
                                    </div>
                                </form>
                            </div>
                        }
                        .into_any()
                    }
                    ModalDialog::PickAlbum => {
                        let list = albums.get();
                        view! {
                            <div class="modal-backdrop" on:click=move |_| modal.set(None)>
                                <div class="modal-card" on:click=move |ev| ev.stop_propagation()>
                                    <h3>"Tambahkan ke Album"</h3>
                                    <button
                                        type="button"
                                        class="btn-primary"
                                        on:click=move |_| {
                                            modal.set(Some(ModalDialog::CreateAlbum {
                                                with_selected: true,
                                            }));
                                        }
                                    >
                                        <SvgIcon icon=Icon::Plus size=16 />
                                        "Buat Album Baru dengan Pilihan Ini"
                                    </button>
                                    <div class="kv-list" style="max-height:260px;overflow-y:auto">
                                        {list.into_iter().map(|al| {
                                            let aid = al.id.clone();
                                            view! {
                                                <button
                                                    type="button"
                                                    class="kv-row"
                                                    on:click=move |_| {
                                                        let target_al = aid.clone();
                                                        let ids: Vec<String> = selected.get_untracked().into_iter().collect();
                                                        leptos::task::spawn_local(async move {
                                                            if api_json::<_, serde_json::Value>(
                                                                "PUT",
                                                                &format!("/api/albums/{target_al}/assets"),
                                                                &json!({ "ids": ids }),
                                                            )
                                                            .await
                                                            .is_ok()
                                                            {
                                                                let _ = modal.try_set(None);
                                                                let _ = selected.try_set(HashSet::new());
                                                                show_toast.run("Ditambahkan ke album".into());
                                                            }
                                                        });
                                                    }
                                                >
                                                    <b>{al.album_name}</b>
                                                    <span class="page-sub">{format!("{} item", al.asset_count)}</span>
                                                </button>
                                            }
                                        }).collect_view()}
                                    </div>
                                    <div class="modal-actions">
                                        <button type="button" class="btn-ghost" on:click=move |_| modal.set(None)>
                                            "Tutup"
                                        </button>
                                    </div>
                                </div>
                            </div>
                        }
                        .into_any()
                    }
                })}
            }
            .into_any()
        }}

        <div
            class="toast"
            role="status"
            data-show=move || if toast_msg.get().is_empty() { "false" } else { "true" }
        >
            {move || toast_msg.get()}
        </div>
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    std::panic::set_hook(Box::new(|info| {
        web_sys::console::error_1(&wasm_bindgen::JsValue::from_str(&format!(
            "[immich-web panic] {info}"
        )));
    }));
    if let Some(doc) = web_sys::window().and_then(|w| w.document())
        && let Some(root) = doc.get_element_by_id("root")
    {
        leptos::mount::mount_to(root.unchecked_into(), App).forget();
    }
}
