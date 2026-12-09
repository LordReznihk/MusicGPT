//! HTTP + WebSocket API for the Studio UI, OBS and LAN listeners.

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tower_http::services::ServeDir;
use uuid::Uuid;

use crate::studio::config::{OutputKind, StudioConfig};
use crate::studio::engine::Command;
use crate::studio::outputs::normalize_mount;
use crate::studio::playout::QueueItem;
use crate::studio::{devices, ffmpeg, library, Studio};

type S = State<Arc<Studio>>;

const MASK: &str = "••••••••";

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(json!({ "error": msg.into() }))).into_response()
}

fn ok() -> Response {
    Json(json!({ "ok": true })).into_response()
}

fn mask_url(u: &str) -> String {
    let mut out = u.to_string();
    for s in crate::studio::outputs::url_secrets(u) {
        if s.len() >= 3 {
            out = out.replace(&s, MASK);
        }
    }
    out
}

/// Config as sent to the browser: passwords and stream keys are hidden so a
/// phone on the LAN never receives them.
fn masked(cfg: &StudioConfig) -> StudioConfig {
    let mut c = cfg.clone();
    for o in &mut c.outputs {
        if !o.password.is_empty() {
            o.password = MASK.into();
        }
        if !o.admin_password.is_empty() {
            o.admin_password = MASK.into();
        }
        o.url = mask_url(&o.url);
    }
    if !c.obs.password.is_empty() {
        c.obs.password = MASK.into();
    }
    c
}

/// Restores hidden secrets that the browser sent back unchanged.
fn unmask(new: &mut StudioConfig, old: &StudioConfig) {
    for o in &mut new.outputs {
        if let Some(prev) = old.outputs.iter().find(|p| p.id == o.id) {
            if o.password == MASK {
                o.password = prev.password.clone();
            }
            if o.admin_password == MASK {
                o.admin_password = prev.admin_password.clone();
            }
            if o.url.contains(MASK) && o.url == mask_url(&prev.url) {
                o.url = prev.url.clone();
            }
        } else {
            if o.password == MASK {
                o.password.clear();
            }
            if o.admin_password == MASK {
                o.admin_password.clear();
            }
        }
    }
    if new.obs.password == MASK {
        new.obs.password = old.obs.password.clone();
    }
}

pub fn studio_router(studio: Arc<Studio>) -> Router {
    let hls_dir = studio.root.join("studio").join("hls");
    let _ = std::fs::create_dir_all(&hls_dir);
    Router::new()
        .route("/api/studio/ws", get(ws))
        .route("/api/studio/state", get(state))
        .route("/api/studio/config", get(get_config).put(put_config))
        .route("/api/studio/devices", get(get_devices))
        .route("/api/studio/ffmpeg/rescan", post(ffmpeg_rescan))
        .route("/api/studio/browse", get(browse))
        .route("/api/studio/library", get(get_library))
        .route("/api/studio/library/rescan", post(library_rescan))
        .route("/api/studio/queue", post(enqueue))
        .route("/api/studio/queue/clear", post(queue_clear))
        .route("/api/studio/queue/move", post(queue_move))
        .route("/api/studio/queue/remove", post(queue_remove))
        .route("/api/studio/auto", post(set_auto))
        .route("/api/studio/next", post(next))
        .route("/api/studio/deck/:deck/:action", post(deck_action))
        .route("/api/studio/cart/:slot/fire", post(fire_cart))
        .route("/api/studio/carts/stop", post(stop_carts))
        .route("/api/studio/input/:id", post(input_quick))
        .route("/api/studio/inputs/reopen", post(reopen_inputs))
        .route("/api/studio/output/:id/start", post(output_start))
        .route("/api/studio/output/:id/stop", post(output_stop))
        .route("/api/studio/outputs/stop-all", post(outputs_stop_all))
        .route("/api/studio/obs/connect", post(obs_connect))
        .route("/api/studio/obs/disconnect", post(obs_disconnect))
        .route("/api/studio/obs/action", post(obs_action))
        .route("/api/studio/obs/setup", post(obs_setup))
        .route("/api/studio/nowplaying.json", get(np_json))
        .route("/api/studio/nowplaying.txt", get(np_txt))
        .route("/api/studio/nowplaying.xml", get(np_xml))
        .route("/api/studio/playlog.csv", get(playlog))
        .route("/studio/overlay", get(overlay))
        .route("/live/:file", get(lan_stream))
        .nest_service("/live/hls", ServeDir::new(hls_dir))
        .with_state(studio)
}

fn full_state(s: &Studio) -> serde_json::Value {
    json!({
        "snapshot": s.engine.snapshot(),
        "outputs": s.outputs.statuses(),
        "obs": s.obs.status(),
        "library_size": s.library.lock().unwrap().len(),
        "library_scanning": *s.library_scanning.lock().unwrap(),
    })
}

async fn state(State(s): S) -> Response {
    Json(full_state(&s)).into_response()
}

async fn ws(State(s): S, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| ws_loop(s, socket))
}

async fn ws_loop(s: Arc<Studio>, mut socket: WebSocket) {
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let msg = full_state(&s).to_string();
                if socket.send(Message::Text(msg)).await.is_err() {
                    return;
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                    _ => {}
                }
            }
        }
    }
}

async fn get_config(State(s): S) -> Response {
    let cfg = s.config.lock().unwrap().clone();
    let ff = s.ffmpeg.lock().unwrap().clone();
    Json(json!({ "config": masked(&cfg), "ffmpeg": ff, "http_port": s.http_port })).into_response()
}

async fn put_config(State(s): S, Json(mut new): Json<StudioConfig>) -> Response {
    let old = s.config.lock().unwrap().clone();
    unmask(&mut new, &old);
    match s.update_config(new) {
        Ok(rescan) => {
            if rescan {
                s.clone().rescan_library();
            }
            let cfg = s.config.lock().unwrap().clone();
            Json(json!({ "config": masked(&cfg) })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_devices(State(s): S) -> Response {
    let ff = s.ffmpeg.lock().unwrap().clone();
    let res = tokio::task::spawn_blocking(move || {
        let audio = devices::list_devices();
        let (video, _) = if ff.has_avfoundation {
            ffmpeg::list_avfoundation_devices(&ff.path)
        } else {
            (vec![], vec![])
        };
        json!({ "audio": audio, "video": video })
    })
    .await
    .unwrap_or_else(|_| json!({ "audio": [], "video": [] }));
    Json(res).into_response()
}

async fn ffmpeg_rescan(State(s): S) -> Response {
    let path = s.config.lock().unwrap().ffmpeg_path.clone();
    let ff = tokio::task::spawn_blocking(move || ffmpeg::detect(&path))
        .await
        .unwrap_or_default();
    s.engine.send(Command::SetFfmpeg(ff.path.clone()));
    *s.ffmpeg.lock().unwrap() = ff.clone();
    Json(ff).into_response()
}

#[derive(Deserialize)]
struct BrowseQuery {
    path: Option<String>,
}

async fn browse(Query(q): Query<BrowseQuery>) -> Response {
    let base = q
        .path
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| directories::UserDirs::new().map(|d| d.home_dir().to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("/"));
    let Ok(rd) = std::fs::read_dir(&base) else {
        return err(StatusCode::NOT_FOUND, format!("Can't open {}", base.display()));
    };
    let mut entries = vec![];
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let p = e.path();
        let is_dir = p.is_dir();
        let ext = p
            .extension()
            .map(|x| x.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let kind = if is_dir {
            "dir"
        } else if library::AUDIO_EXTENSIONS.contains(&ext.as_str()) {
            "audio"
        } else if ["png", "jpg", "jpeg", "gif", "bmp", "webp"].contains(&ext.as_str()) {
            "image"
        } else {
            "other"
        };
        entries.push(json!({ "name": name, "path": p.to_string_lossy(), "kind": kind }));
    }
    entries.sort_by(|a, b| {
        let ad = a["kind"] == "dir";
        let bd = b["kind"] == "dir";
        bd.cmp(&ad).then_with(|| {
            a["name"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase()
                .cmp(&b["name"].as_str().unwrap_or_default().to_lowercase())
        })
    });
    Json(json!({
        "path": base.to_string_lossy(),
        "parent": base.parent().map(|p| p.to_string_lossy().to_string()),
        "entries": entries,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct LibraryQuery {
    q: Option<String>,
    limit: Option<usize>,
}

async fn get_library(State(s): S, Query(q): Query<LibraryQuery>) -> Response {
    let lib = s.library.lock().unwrap().clone();
    let found: Vec<_> = library::search(&lib, q.q.as_deref().unwrap_or(""), q.limit.unwrap_or(300).min(5000))
        .into_iter()
        .cloned()
        .collect();
    Json(json!({ "total": lib.len(), "tracks": found })).into_response()
}

async fn library_rescan(State(s): S) -> Response {
    s.clone().rescan_library();
    ok()
}

#[derive(Deserialize)]
struct EnqueueBody {
    paths: Vec<String>,
    #[serde(default)]
    front: bool,
}

async fn enqueue(State(s): S, Json(b): Json<EnqueueBody>) -> Response {
    let s2 = s.clone();
    let items = tokio::task::spawn_blocking(move || {
        b.paths
            .iter()
            .map(|p| QueueItem::new(s2.find_track(p)))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    s.engine.send(Command::Enqueue(items, b.front));
    ok()
}

async fn queue_clear(State(s): S) -> Response {
    s.engine.send(Command::QueueClear);
    ok()
}

#[derive(Deserialize)]
struct MoveBody {
    id: Uuid,
    to: usize,
}

async fn queue_move(State(s): S, Json(b): Json<MoveBody>) -> Response {
    s.engine.send(Command::QueueMove(b.id, b.to));
    ok()
}

#[derive(Deserialize)]
struct IdBody {
    id: Uuid,
}

async fn queue_remove(State(s): S, Json(b): Json<IdBody>) -> Response {
    s.engine.send(Command::QueueRemove(b.id));
    ok()
}

#[derive(Deserialize)]
struct OnBody {
    on: bool,
}

async fn set_auto(State(s): S, Json(b): Json<OnBody>) -> Response {
    s.engine.send(Command::SetAuto(b.on));
    ok()
}

async fn next(State(s): S) -> Response {
    s.engine.send(Command::Next);
    ok()
}

#[derive(Deserialize, Default)]
struct DeckBody {
    path: Option<String>,
}

async fn deck_action(
    State(s): S,
    UrlPath((deck, action)): UrlPath<(usize, String)>,
    body: Option<Json<DeckBody>>,
) -> Response {
    if deck > 1 {
        return err(StatusCode::BAD_REQUEST, "deck must be 0 or 1");
    }
    match action.as_str() {
        "load" => {
            let Some(path) = body.and_then(|b| b.0.path) else {
                return err(StatusCode::BAD_REQUEST, "path required");
            };
            let s2 = s.clone();
            let track = tokio::task::spawn_blocking(move || s2.find_track(&path)).await;
            match track {
                Ok(t) => s.engine.send(Command::DeckLoad(deck, QueueItem::new(t))),
                Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            }
        }
        "play" => s.engine.send(Command::DeckPlay(deck)),
        "pause" => s.engine.send(Command::DeckPause(deck)),
        "stop" => s.engine.send(Command::DeckStop(deck)),
        "fadeout" => s.engine.send(Command::DeckFadeOut(deck)),
        _ => return err(StatusCode::NOT_FOUND, "unknown action"),
    }
    ok()
}

async fn fire_cart(State(s): S, UrlPath(slot): UrlPath<usize>) -> Response {
    s.engine.send(Command::FireCart(slot));
    ok()
}

async fn stop_carts(State(s): S) -> Response {
    s.engine.send(Command::StopCarts);
    ok()
}

#[derive(Deserialize)]
struct InputQuick {
    on: Option<bool>,
    fader_db: Option<f32>,
    cue: Option<bool>,
}

/// Fast path for mic on/off and fader moves (also used by keyboard shortcuts).
async fn input_quick(State(s): S, UrlPath(id): UrlPath<Uuid>, Json(b): Json<InputQuick>) -> Response {
    let mut cfg = s.config.lock().unwrap().clone();
    let Some(ch) = cfg.inputs.iter_mut().find(|c| c.id == id) else {
        return err(StatusCode::NOT_FOUND, "no such input");
    };
    if let Some(on) = b.on {
        ch.on = on;
    }
    if let Some(f) = b.fader_db {
        ch.fader_db = f.clamp(-96.0, 12.0);
    }
    if let Some(c) = b.cue {
        ch.cue = c;
    }
    match s.update_config(cfg) {
        Ok(_) => ok(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn reopen_inputs(State(s): S) -> Response {
    s.engine.send(Command::ReopenInputs);
    ok()
}

async fn output_start(State(s): S, UrlPath(id): UrlPath<Uuid>) -> Response {
    match s.start_output(id) {
        Ok(()) => ok(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn output_stop(State(s): S, UrlPath(id): UrlPath<Uuid>) -> Response {
    s.outputs.stop(&id);
    ok()
}

async fn outputs_stop_all(State(s): S) -> Response {
    s.outputs.stop_all();
    ok()
}

async fn obs_connect(State(s): S) -> Response {
    let cfg = s.config.lock().unwrap().obs.clone();
    s.obs.connect(cfg);
    ok()
}

async fn obs_disconnect(State(s): S) -> Response {
    s.obs.disconnect();
    ok()
}

#[derive(Deserialize)]
struct ObsAction {
    action: String,
    scene: Option<String>,
}

async fn obs_action(State(s): S, Json(b): Json<ObsAction>) -> Response {
    let (kind, data) = match b.action.as_str() {
        "start_stream" => ("StartStream", json!({})),
        "stop_stream" => ("StopStream", json!({})),
        "start_record" => ("StartRecord", json!({})),
        "stop_record" => ("StopRecord", json!({})),
        "set_scene" => match b.scene {
            Some(sc) => ("SetCurrentProgramScene", json!({ "sceneName": sc })),
            None => return err(StatusCode::BAD_REQUEST, "scene required"),
        },
        _ => return err(StatusCode::BAD_REQUEST, "unknown action"),
    };
    match s.obs.request(kind, data).await {
        Ok(v) => Json(json!({ "ok": true, "response": v })).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

/// Adds the program audio and overlay to OBS. Needs a running LAN output.
async fn obs_setup(State(s): S) -> Response {
    let cfg = s.config.lock().unwrap().clone();
    let lan = cfg
        .outputs
        .iter()
        .find(|o| o.kind == OutputKind::Lan && s.outputs.is_running(&o.id));
    let Some(lan) = lan else {
        return err(
            StatusCode::BAD_REQUEST,
            "Start a \"LAN stream\" output first: OBS pulls the studio's audio from it.",
        );
    };
    let host = if cfg.obs.host == "127.0.0.1" || cfg.obs.host == "localhost" {
        "127.0.0.1".to_string()
    } else {
        hostname::get()
            .ok()
            .and_then(|h| h.into_string().ok())
            .unwrap_or_else(|| "127.0.0.1".into())
    };
    let audio = format!("http://{host}:{}/live{}.mp3", s.http_port, normalize_mount(&lan.mount));
    let overlay = format!("http://{host}:{}/studio/overlay", s.http_port);
    match s.obs.add_studio_sources(&audio, &overlay).await {
        Ok(done) => Json(json!({ "ok": true, "done": done })).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

async fn np_json(State(s): S) -> Response {
    let snap = s.engine.snapshot();
    let queue: Vec<_> = snap
        .queue
        .iter()
        .take(5)
        .map(|q| json!({ "title": q.track.title, "artist": q.track.artist, "duration_secs": q.track.duration_secs }))
        .collect();
    let mut r = Json(json!({
        "station": s.config.lock().unwrap().station_name,
        "now_playing": snap.now_playing,
        "on_air": snap.on_air,
        "next": queue,
    }))
    .into_response();
    r.headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".parse().unwrap());
    r
}

async fn np_txt(State(s): S) -> Response {
    let np = s.engine.snapshot().now_playing;
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], np.display).into_response()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn np_xml(State(s): S) -> Response {
    let np = s.engine.snapshot().now_playing;
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<nowplaying>\n  <artist>{}</artist>\n  <title>{}</title>\n  <album>{}</album>\n  <duration>{:.0}</duration>\n  <started>{}</started>\n</nowplaying>\n",
        xml_escape(&np.artist),
        xml_escape(&np.title),
        xml_escape(&np.album),
        np.duration_secs,
        np.started_at
    );
    ([(header::CONTENT_TYPE, "application/xml; charset=utf-8")], body).into_response()
}

async fn playlog(State(s): S) -> Response {
    let path = s.playlog_path();
    match tokio::fs::read(&path).await {
        Ok(b) => (
            [
                (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!(
                        "attachment; filename=\"{}\"",
                        Path::new(&path).file_name().unwrap_or_default().to_string_lossy()
                    ),
                ),
            ],
            b,
        )
            .into_response(),
        Err(_) => err(StatusCode::NOT_FOUND, "Nothing has been logged this month yet"),
    }
}

async fn overlay() -> Html<&'static str> {
    Html(include_str!("overlay.html"))
}

/// LAN listeners and OBS media sources: /live/<mount>.mp3
async fn lan_stream(State(s): S, UrlPath(file): UrlPath<String>) -> Response {
    let mount = normalize_mount(file.trim_end_matches(".mp3"));
    let Some(mut rx) = s.outputs.lan.subscribe(&mount) else {
        return err(
            StatusCode::NOT_FOUND,
            format!("No LAN stream is running on {mount}. Start a LAN output in the Studio."),
        );
    };
    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(b) => yield Ok::<_, Infallible>(b),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    };
    Response::builder()
        .header(header::CONTENT_TYPE, "audio/mpeg")
        .header(header::CACHE_CONTROL, "no-cache, no-store")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(Body::from_stream(stream))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::config::OutputConfig;

    #[test]
    fn secrets_are_masked_and_restored() {
        let mut cfg = StudioConfig::default();
        cfg.outputs.push(OutputConfig {
            password: "hunter2".into(),
            url: "rtmps://a.rtmp.youtube.com/live2/secret-key-123".into(),
            ..Default::default()
        });
        cfg.obs.password = "obspw".into();
        let m = masked(&cfg);
        let txt = serde_json::to_string(&m).unwrap();
        assert!(!txt.contains("hunter2"));
        assert!(!txt.contains("secret-key-123"));
        assert!(!txt.contains("obspw"));
        let mut back = m.clone();
        unmask(&mut back, &cfg);
        assert_eq!(back, cfg);
    }
}
