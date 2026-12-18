use crate::api::{api_get, api_json, format_indo_datetime, media_url};
use crate::icons::{Icon, SvgIcon};
use immich_core::{AssetDto, BulkActionRequest, UpdateAssetRequest, format_bytes};
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::HtmlTextAreaElement;

#[component]
pub fn LightboxViewer(
    assets: RwSignal<Vec<AssetDto>>,
    viewer_id: RwSignal<Option<String>>,
    on_toast: Callback<String>,
    on_refresh: Callback<()>,
) -> impl IntoView {
    let show_info = RwSignal::new(false);
    let playing_live = RwSignal::new(false);
    let detail = RwSignal::new(Option::<AssetDto>::None);
    let desc_draft = RwSignal::new(String::new());
    let saving_desc = RwSignal::new(false);

    // Fetch full EXIF detail whenever viewer_id changes
    Effect::new(move |_| {
        let Some(aid) = viewer_id.try_get().flatten() else {
            let _ = detail.try_set(None);
            let _ = playing_live.try_set(false);
            return;
        };
        let _ = playing_live.try_set(false);
        leptos::task::spawn_local(async move {
            if let Ok(full) = api_get::<AssetDto>(&format!("/api/assets/{aid}")).await
                && viewer_id.try_get_untracked().flatten().as_deref() == Some(aid.as_str())
            {
                let d = full
                    .exif_info
                    .as_ref()
                    .map(|e| e.description.clone())
                    .unwrap_or_default();
                let _ = desc_draft.try_set(d);
                let _ = detail.try_set(Some(full));
            }
        });
    });

    let touch_start_x = RwSignal::new(0.0f64);
    let touch_start_y = RwSignal::new(0.0f64);

    view! {
        {move || {
            let Some(cur_id) = viewer_id.get() else {
                return view! { <span style="display:none" /> }.into_any();
            };
            let list = assets.get();
            let cur_idx_opt = list.iter().position(|a| a.id == cur_id);
            let Some(base_asset) = cur_idx_opt.and_then(|i| list.get(i)).cloned().or_else(|| detail.get()) else {
                return view! { <span style="display:none" /> }.into_any();
            };
            let full_opt = detail.get().filter(|d| d.id == base_asset.id);
            let item = full_opt.unwrap_or(base_asset);

            let prev_id = cur_idx_opt
                .filter(|&i| i > 0)
                .and_then(|i| list.get(i - 1))
                .map(|a| a.id.clone());
            let next_id = cur_idx_opt
                .and_then(|i| list.get(i + 1))
                .map(|a| a.id.clone());

            let prev_swipe = prev_id.clone();
            let next_swipe = next_id.clone();

            let aid = item.id.clone();
            let aid_fav = aid.clone();
            let aid_arch = aid.clone();
            let aid_trash = aid.clone();
            let aid_desc = aid.clone();
            let is_fav = item.is_favorite;
            let is_arch = item.is_archived;
            let is_trashed = item.is_trashed;
            let is_video = item.asset_type == "VIDEO";
            let live_vid_id = item.live_photo_video_id.clone();
            let orig_url = media_url(&format!("/api/assets/{aid}/original"));
            let preview_url = media_url(&format!("/api/assets/{aid}/thumbnail?size=preview"));
            let video_url = media_url(&format!("/api/assets/{aid}/video/playback"));
            let next_after_remove = next_id.clone().or_else(|| prev_id.clone());

            view! {
                <div class="lightbox" role="dialog" aria-modal="true">
                    <header class="lb-topbar">
                        <button
                            type="button"
                            class="lb-btn"
                            aria-label="Tutup pratinjau"
                            on:click=move |_| viewer_id.set(None)
                        >
                            <SvgIcon icon=Icon::Close size=20 />
                        </button>

                        <div class="lb-title">
                            <b>{item.original_file_name.clone()}</b>
                            <small>{format_indo_datetime(item.taken_at)}</small>
                        </div>

                        {live_vid_id.clone().map(|_| {
                            view! {
                                <button
                                    type="button"
                                    class="lb-live-pill"
                                    data-playing=move || if playing_live.get() { "true" } else { "false" }
                                    on:click=move |_| playing_live.update(|p| *p = !*p)
                                >
                                    <SvgIcon icon=Icon::Live size=15 />
                                    "LIVE"
                                </button>
                            }
                        })}

                        {(!is_trashed).then(|| {
                            view! {
                                <button
                                    type="button"
                                    class="lb-btn"
                                    data-active=if is_fav { "true" } else { "false" }
                                    aria-label="Favorit"
                                    on:click=move |_| {
                                        let next_fav = !is_fav;
                                        let id_req = aid_fav.clone();
                                        assets.update(|v| {
                                            if let Some(x) = v.iter_mut().find(|a| a.id == id_req) {
                                                x.is_favorite = next_fav;
                                            }
                                        });
                                        detail.update(|d| {
                                            if let Some(x) = d.as_mut().filter(|a| a.id == id_req) {
                                                x.is_favorite = next_fav;
                                            }
                                        });
                                        leptos::task::spawn_local(async move {
                                            let _: Result<AssetDto, _> = api_json(
                                                "PUT",
                                                &format!("/api/assets/{id_req}"),
                                                &UpdateAssetRequest {
                                                    is_favorite: Some(next_fav),
                                                    ..Default::default()
                                                },
                                            )
                                            .await;
                                        });
                                    }
                                >
                                    <SvgIcon icon=Icon::Heart size=19 filled=is_fav />
                                </button>
                            }
                        })}

                        <a
                            class="lb-btn"
                            href=orig_url
                            download=item.original_file_name.clone()
                            aria-label="Unduh berkas asli"
                            title="Unduh berkas asli"
                        >
                            <SvgIcon icon=Icon::Download size=19 />
                        </a>

                        {(!is_trashed).then(|| {
                            let nxt = next_after_remove.clone();
                            view! {
                                <button
                                    type="button"
                                    class="lb-btn"
                                    data-active=if is_arch { "true" } else { "false" }
                                    aria-label="Arsipkan"
                                    title={if is_arch { "Keluarkan dari Arsip" } else { "Arsipkan" }}
                                    on:click=move |_| {
                                        let next_arch = !is_arch;
                                        let id_req = aid_arch.clone();
                                        let nxt_id = nxt.clone();
                                        leptos::task::spawn_local(async move {
                                            if api_json::<_, AssetDto>(
                                                "PUT",
                                                &format!("/api/assets/{id_req}"),
                                                &UpdateAssetRequest {
                                                    is_archived: Some(next_arch),
                                                    ..Default::default()
                                                },
                                            )
                                            .await
                                            .is_ok()
                                            {
                                                let _ = viewer_id.try_set(nxt_id);
                                                on_toast.run(if next_arch {
                                                    "Dipindahkan ke Arsip".into()
                                                } else {
                                                    "Dikembalikan ke Galeri".into()
                                                });
                                                on_refresh.run(());
                                            }
                                        });
                                    }
                                >
                                    <SvgIcon icon=Icon::Archive size=19 />
                                </button>
                            }
                        })}

                        <button
                            type="button"
                            class="lb-btn"
                            aria-label={if is_trashed { "Pulihkan" } else { "Pindahkan ke Sampah" }}
                            title={if is_trashed { "Pulihkan" } else { "Pindahkan ke Sampah" }}
                            on:click=move |_| {
                                let id_req = aid_trash.clone();
                                let nxt_id = next_after_remove.clone();
                                leptos::task::spawn_local(async move {
                                    let req = if is_trashed {
                                        BulkActionRequest {
                                            ids: vec![id_req],
                                            restore: Some(true),
                                            ..Default::default()
                                        }
                                    } else {
                                        BulkActionRequest {
                                            ids: vec![id_req],
                                            trash: Some(true),
                                            ..Default::default()
                                        }
                                    };
                                    if api_json::<_, serde_json::Value>("POST", "/api/assets/bulk", &req)
                                        .await
                                        .is_ok()
                                    {
                                        let _ = viewer_id.try_set(nxt_id);
                                        on_toast.run(if is_trashed {
                                            "Aset dipulihkan".into()
                                        } else {
                                            "Dipindahkan ke Sampah".into()
                                        });
                                        on_refresh.run(());
                                    }
                                });
                            }
                        >
                            <SvgIcon icon={if is_trashed { Icon::Upload } else { Icon::Trash }} size=19 />
                        </button>

                        <button
                            type="button"
                            class="lb-btn"
                            data-active=move || if show_info.get() { "true" } else { "false" }
                            aria-label="Informasi EXIF"
                            on:click=move |_| show_info.update(|b| *b = !*b)
                        >
                            <SvgIcon icon=Icon::Info size=19 />
                        </button>
                    </header>

                    <div
                        class="lb-stage"
                        on:touchstart=move |ev: web_sys::TouchEvent| {
                            if let Some(t) = ev.touches().get(0) {
                                touch_start_x.set(f64::from(t.client_x()));
                                touch_start_y.set(f64::from(t.client_y()));
                            }
                        }
                        on:touchend=move |ev: web_sys::TouchEvent| {
                            if let Some(t) = ev.changed_touches().get(0) {
                                let dx = f64::from(t.client_x()) - touch_start_x.get_untracked();
                                let dy = f64::from(t.client_y()) - touch_start_y.get_untracked();
                                if dx.abs() > 54.0 && dx.abs() > dy.abs() * 1.4 {
                                    if dx < 0.0
                                        && let Some(ref nid) = next_swipe
                                    {
                                        viewer_id.set(Some(nid.clone()));
                                    } else if dx > 0.0
                                        && let Some(ref pid) = prev_swipe
                                    {
                                        viewer_id.set(Some(pid.clone()));
                                    }
                                }
                            }
                        }
                    >
                        {prev_id.map(|pid| {
                            view! {
                                <button
                                    type="button"
                                    class="lb-nav prev"
                                    aria-label="Sebelumnya"
                                    on:click=move |_| viewer_id.set(Some(pid.clone()))
                                >
                                    <SvgIcon icon=Icon::ChevronLeft size=24 />
                                </button>
                            }
                        })}

                        {move || {
                            if is_video {
                                let v_src = video_url.clone();
                                let p_src = preview_url.clone();
                                view! {
                                    <video
                                        src=v_src
                                        poster=p_src
                                        controls=true
                                        autoplay=true
                                        playsinline=true
                                    />
                                }
                                .into_any()
                            } else if playing_live.get()
                                && let Some(ref lvid) = live_vid_id
                            {
                                let lv_src = media_url(&format!("/api/assets/{lvid}/video/playback"));
                                view! {
                                    <video
                                        src=lv_src
                                        autoplay=true
                                        playsinline=true
                                        on:ended=move |_| playing_live.set(false)
                                    />
                                }
                                .into_any()
                            } else {
                                let p_src = preview_url.clone();
                                view! {
                                    <img src=p_src alt="Pratinjau foto" draggable="false" />
                                }
                                .into_any()
                            }
                        }}

                        {next_id.map(|nid| {
                            view! {
                                <button
                                    type="button"
                                    class="lb-nav next"
                                    aria-label="Berikutnya"
                                    on:click=move |_| viewer_id.set(Some(nid.clone()))
                                >
                                    <SvgIcon icon=Icon::ChevronRight size=24 />
                                </button>
                            }
                        })}
                    </div>

                    {move || show_info.get().then(|| {
                        let ex = item.exif_info.clone().unwrap_or_default();
                        let res_label = if item.width > 0 && item.height > 0 {
                            let mp = ((item.width * item.height) as f64) / 1_000_000.0;
                            format!("{} × {} ({mp:.1} MP)", item.width, item.height)
                        } else {
                            "Tidak diketahui".to_string()
                        };
                        let cam_str = item.camera_model.clone();
                        let lens_line = {
                            let mut parts = Vec::new();
                            if let Some(ref l) = ex.lens_model {
                                parts.push(l.clone());
                            }
                            if let Some(f) = ex.f_number {
                                parts.push(format!("ƒ/{f}"));
                            }
                            if let Some(ref exp) = ex.exposure_time {
                                parts.push(format!("{exp}s"));
                            }
                            if let Some(fl) = ex.focal_length {
                                parts.push(format!("{fl}mm"));
                            }
                            if let Some(iso) = ex.iso {
                                parts.push(format!("ISO {iso}"));
                            }
                            parts.join(" · ")
                        };
                        let loc_str = [ex.city.clone(), ex.state.clone(), ex.country.clone()]
                            .into_iter()
                            .flatten()
                            .filter(|s| !s.trim().is_empty())
                            .collect::<Vec<_>>()
                            .join(", ");
                        let gps_opt = ex.latitude.zip(ex.longitude);
                        let id_save = aid_desc.clone();

                        view! {
                            <aside class="lb-drawer">
                                <div style="display:flex;align-items:center;justify-content:space-between">
                                    <h3>"Detail Media"</h3>
                                    <button
                                        type="button"
                                        class="lb-btn"
                                        style="width:32px;height:32px"
                                        on:click=move |_| show_info.set(false)
                                    >
                                        <SvgIcon icon=Icon::Close size=16 />
                                    </button>
                                </div>

                                <div class="field">
                                    <label>"Keterangan"</label>
                                    <textarea
                                        rows="2"
                                        placeholder="Tambahkan keterangan foto…"
                                        prop:value=move || desc_draft.get()
                                        on:input=move |ev| {
                                            if let Some(el) = ev.target().and_then(|t| t.dyn_into::<HtmlTextAreaElement>().ok()) {
                                                desc_draft.set(el.value());
                                            }
                                        }
                                    />
                                    <button
                                        type="button"
                                        class="btn-ghost"
                                        style="align-self:flex-end"
                                        disabled=move || saving_desc.get()
                                        on:click=move |_| {
                                            saving_desc.set(true);
                                            let id_r = id_save.clone();
                                            let txt = desc_draft.get_untracked();
                                            leptos::task::spawn_local(async move {
                                                if let Ok(updated) = api_json::<_, AssetDto>(
                                                    "PUT",
                                                    &format!("/api/assets/{id_r}"),
                                                    &UpdateAssetRequest {
                                                        description: Some(txt),
                                                        ..Default::default()
                                                    },
                                                )
                                                .await
                                                {
                                                    let _ = detail.try_set(Some(updated));
                                                    on_toast.run("Keterangan disimpan".into());
                                                }
                                                let _ = saving_desc.try_set(false);
                                            });
                                        }
                                    >
                                        "Simpan"
                                    </button>
                                </div>

                                <div class="exif-item">
                                    <small>"Tanggal Diambil"</small>
                                    <span>{format_indo_datetime(item.taken_at)}</span>
                                </div>

                                <div class="exif-item">
                                    <small>"Berkas & Ukuran"</small>
                                    <span>
                                        {format!(
                                            "{} · {}",
                                            item.original_file_name,
                                            format_bytes(item.file_size.max(0) as u64)
                                        )}
                                    </span>
                                </div>

                                <div class="exif-item">
                                    <small>"Resolusi"</small>
                                    <span>{res_label}</span>
                                </div>

                                {cam_str.map(|cm| view! {
                                    <div class="exif-item">
                                        <small>"Kamera"</small>
                                        <span>{cm}</span>
                                        {(!lens_line.is_empty()).then(|| view! { <small>{lens_line}</small> })}
                                    </div>
                                })}

                                {(!loc_str.is_empty() || gps_opt.is_some()).then(|| {
                                    view! {
                                        <div class="exif-item">
                                            <small>"Lokasi"</small>
                                            {(!loc_str.is_empty()).then(|| view! { <span>{loc_str}</span> })}
                                            {gps_opt.map(|(lat, lon)| {
                                                let map_href = format!("https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lon:.6}#map=15/{lat:.6}/{lon:.6}");
                                                view! {
                                                    <a href=map_href target="_blank" rel="noopener">
                                                        {format!("{lat:.5}, {lon:.5} ↗")}
                                                    </a>
                                                }
                                            })}
                                        </div>
                                    }
                                })}
                            </aside>
                        }
                    })}
                </div>
            }
            .into_any()
        }}
    }
}
