//! OBS Studio control over obs-websocket 5 (built into OBS 28+).
//!
//! Protocol: Hello (op 0) → Identify (op 1) → Identified (op 2), then
//! Request (op 6) / RequestResponse (op 7).
//! github.com/obsproject/obs-websocket/blob/release/5.0.0/docs/generated/protocol.md

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::studio::config::ObsConfig;

#[derive(Clone, Debug, Default, Serialize)]
pub struct ObsStatus {
    pub connected: bool,
    pub connecting: bool,
    pub error: Option<String>,
    pub obs_version: String,
    pub websocket_version: String,
    pub current_scene: String,
    pub scenes: Vec<String>,
    pub streaming: bool,
    pub stream_reconnecting: bool,
    pub stream_timecode: String,
    pub stream_bytes: u64,
    pub recording: bool,
    pub record_timecode: String,
    pub last_action: Option<String>,
}

/// obs-websocket authentication string:
/// base64(sha256(base64(sha256(password + salt)) + challenge))
pub fn auth_string(password: &str, salt: &str, challenge: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD;
    let secret = b64.encode(Sha256::digest(format!("{password}{salt}").as_bytes()));
    b64.encode(Sha256::digest(format!("{secret}{challenge}").as_bytes()))
}

type Pending = oneshot::Sender<Result<Value, String>>;

#[derive(Clone, Default)]
pub struct ObsClient {
    status: Arc<Mutex<ObsStatus>>,
    tx: Arc<Mutex<Option<mpsc::Sender<(String, Value, Pending)>>>>,
    cancel: Arc<Mutex<Option<CancellationToken>>>,
}

impl ObsClient {
    pub fn status(&self) -> ObsStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn disconnect(&self) {
        if let Some(c) = self.cancel.lock().unwrap().take() {
            c.cancel();
        }
        *self.tx.lock().unwrap() = None;
        let mut s = self.status.lock().unwrap();
        s.connected = false;
        s.connecting = false;
    }

    pub fn connect(&self, cfg: ObsConfig) {
        self.disconnect();
        let cancel = CancellationToken::new();
        *self.cancel.lock().unwrap() = Some(cancel.clone());
        let (tx, rx) = mpsc::channel(32);
        *self.tx.lock().unwrap() = Some(tx);
        {
            let mut s = self.status.lock().unwrap();
            *s = ObsStatus {
                connecting: true,
                ..Default::default()
            };
        }
        let status = self.status.clone();
        let this = self.clone();
        tokio::spawn(async move {
            let res = run(cfg, status.clone(), rx, cancel.clone()).await;
            // A newer connect() may own the status now; only a live session reports.
            if cancel.is_cancelled() {
                return;
            }
            {
                let mut s = status.lock().unwrap();
                s.connected = false;
                s.connecting = false;
                if let Err(e) = res {
                    s.error = Some(e);
                }
            }
            *this.tx.lock().unwrap() = None;
        });
    }

    pub async fn request(&self, kind: &str, data: Value) -> Result<Value, String> {
        let tx = self
            .tx
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "Not connected to OBS".to_string())?;
        let (otx, orx) = oneshot::channel();
        tx.send((kind.to_string(), data, otx))
            .await
            .map_err(|_| "Not connected to OBS".to_string())?;
        let res = tokio::time::timeout(Duration::from_secs(10), orx)
            .await
            .map_err(|_| format!("OBS did not answer {kind}"))?
            .map_err(|_| "OBS connection closed".to_string())?;
        let mut s = self.status.lock().unwrap();
        s.last_action = Some(match &res {
            Ok(_) => format!("{kind}: ok"),
            Err(e) => format!("{kind}: {e}"),
        });
        res
    }

    pub async fn set_text(&self, input_name: &str, text: &str) -> Result<Value, String> {
        self.request(
            "SetInputSettings",
            json!({ "inputName": input_name, "inputSettings": { "text": text }, "overlay": true }),
        )
        .await
    }

    /// Adds the studio's program audio (as a network media source) and the
    /// now-playing overlay (as a browser source) to the current OBS scene.
    pub async fn add_studio_sources(&self, audio_url: &str, overlay_url: &str) -> Result<Vec<String>, String> {
        let kinds = self.request("GetInputKindList", json!({ "unversioned": true })).await?;
        let kinds: Vec<String> = kinds["inputKinds"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let scene = self.request("GetCurrentProgramScene", json!({})).await?;
        let scene = scene["currentProgramSceneName"].as_str().unwrap_or_default().to_string();
        let mut done = vec![];
        if kinds.iter().any(|k| k == "ffmpeg_source") {
            self.request(
                "CreateInput",
                json!({
                    "sceneName": scene,
                    "inputName": "MusicGPT Studio Audio",
                    "inputKind": "ffmpeg_source",
                    "inputSettings": {
                        "is_local_file": false,
                        "input": audio_url,
                        "restart_on_activate": false,
                        "buffering_mb": 1,
                        "reconnect_delay_sec": 2
                    },
                    "sceneItemEnabled": true
                }),
            )
            .await?;
            done.push(format!("Added media source \"MusicGPT Studio Audio\" ({audio_url}) to scene \"{scene}\""));
        } else {
            done.push("OBS has no Media Source (ffmpeg_source) input kind; audio source not added".into());
        }
        if kinds.iter().any(|k| k == "browser_source") {
            self.request(
                "CreateInput",
                json!({
                    "sceneName": scene,
                    "inputName": "MusicGPT Now Playing",
                    "inputKind": "browser_source",
                    "inputSettings": { "url": overlay_url, "width": 1280, "height": 200 },
                    "sceneItemEnabled": true
                }),
            )
            .await?;
            done.push(format!("Added browser source \"MusicGPT Now Playing\" ({overlay_url})"));
        } else {
            done.push("OBS has no Browser Source input kind; overlay not added".into());
        }
        Ok(done)
    }
}

async fn run(
    cfg: ObsConfig,
    status: Arc<Mutex<ObsStatus>>,
    mut rx: mpsc::Receiver<(String, Value, Pending)>,
    cancel: CancellationToken,
) -> Result<(), String> {
    let url = format!("ws://{}:{}", cfg.host, cfg.port);
    let (ws, _) = tokio::time::timeout(Duration::from_secs(5), tokio_tungstenite::connect_async(&url))
        .await
        .map_err(|_| format!("Timed out connecting to OBS at {url}. Is OBS running with the WebSocket server enabled (Tools → WebSocket Server Settings)?"))?
        .map_err(|e| format!("Could not connect to OBS at {url}: {e}. Enable it in OBS: Tools → WebSocket Server Settings."))?;
    let (mut sink, mut stream) = ws.split();

    // Hello
    let hello = next_json(&mut stream).await?;
    if hello["op"] != 0 {
        return Err("Unexpected first message from OBS".into());
    }
    let mut identify = json!({ "rpcVersion": 1 });
    if let Some(auth) = hello["d"].get("authentication") {
        let salt = auth["salt"].as_str().unwrap_or_default();
        let challenge = auth["challenge"].as_str().unwrap_or_default();
        if cfg.password.is_empty() {
            return Err("OBS requires a password. Copy it from OBS: Tools → WebSocket Server Settings → Show Connect Info.".into());
        }
        identify["authentication"] = json!(auth_string(&cfg.password, salt, challenge));
    }
    sink.send(Message::Text(json!({ "op": 1, "d": identify }).to_string()))
        .await
        .map_err(|e| e.to_string())?;
    let identified = next_json(&mut stream).await.map_err(|e| {
        if e.contains("4009") || e.to_lowercase().contains("authentication") {
            "OBS rejected the password".to_string()
        } else {
            e
        }
    })?;
    if identified["op"] != 2 {
        return Err(format!("OBS did not accept the connection: {identified}"));
    }
    {
        let mut s = status.lock().unwrap();
        s.connected = true;
        s.connecting = false;
        s.error = None;
    }

    let mut pending: HashMap<String, (String, Pending)> = HashMap::new();
    let mut internal: HashMap<String, String> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let mut n: u64 = 0;

    let send_req = |kind: &str, data: Value| -> (String, Message) {
        let id = Uuid::new_v4().to_string();
        let msg = json!({ "op": 6, "d": { "requestType": kind, "requestId": id, "requestData": data } });
        (id, Message::Text(msg.to_string()))
    };

    // version once
    {
        let (id, m) = send_req("GetVersion", json!({}));
        internal.insert(id, "GetVersion".into());
        sink.send(m).await.map_err(|e| e.to_string())?;
    }

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = sink.close().await;
                return Ok(());
            }
            _ = tick.tick() => {
                let mut kinds = vec!["GetStreamStatus", "GetRecordStatus", "GetCurrentProgramScene"];
                if n % 5 == 0 { kinds.push("GetSceneList"); }
                n += 1;
                for k in kinds {
                    let (id, m) = send_req(k, json!({}));
                    internal.insert(id, k.to_string());
                    sink.send(m).await.map_err(|e| e.to_string())?;
                }
            }
            req = rx.recv() => {
                let Some((kind, data, reply)) = req else { return Ok(()) };
                let (id, m) = send_req(&kind, data);
                pending.insert(id, (kind, reply));
                sink.send(m).await.map_err(|e| e.to_string())?;
            }
            msg = stream.next() => {
                let Some(msg) = msg else { return Err("OBS closed the connection".into()) };
                let msg = msg.map_err(|e| e.to_string())?;
                let text = match msg {
                    Message::Text(t) => t,
                    Message::Close(f) => return Err(format!("OBS closed the connection{}", f.map(|f| format!(": {}", f.reason)).unwrap_or_default())),
                    _ => continue,
                };
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                if v["op"] != 7 { continue; }
                let d = &v["d"];
                let id = d["requestId"].as_str().unwrap_or_default().to_string();
                let ok = d["requestStatus"]["result"].as_bool().unwrap_or(false);
                let data = d.get("responseData").cloned().unwrap_or(Value::Null);
                if let Some((_, reply)) = pending.remove(&id) {
                    let _ = reply.send(if ok {
                        Ok(data)
                    } else {
                        Err(d["requestStatus"]["comment"].as_str().unwrap_or("request failed").to_string())
                    });
                } else if let Some(kind) = internal.remove(&id) {
                    if !ok { continue; }
                    let mut s = status.lock().unwrap();
                    match kind.as_str() {
                        "GetVersion" => {
                            s.obs_version = data["obsVersion"].as_str().unwrap_or_default().into();
                            s.websocket_version = data["obsWebSocketVersion"].as_str().unwrap_or_default().into();
                        }
                        "GetStreamStatus" => {
                            s.streaming = data["outputActive"].as_bool().unwrap_or(false);
                            s.stream_reconnecting = data["outputReconnecting"].as_bool().unwrap_or(false);
                            s.stream_timecode = data["outputTimecode"].as_str().unwrap_or_default().into();
                            s.stream_bytes = data["outputBytes"].as_u64().unwrap_or(0);
                        }
                        "GetRecordStatus" => {
                            s.recording = data["outputActive"].as_bool().unwrap_or(false);
                            s.record_timecode = data["outputTimecode"].as_str().unwrap_or_default().into();
                        }
                        "GetCurrentProgramScene" => {
                            s.current_scene = data["currentProgramSceneName"].as_str().unwrap_or_default().into();
                        }
                        "GetSceneList" => {
                            let mut scenes: Vec<(i64, String)> = data["scenes"].as_array().map(|a| a.iter().filter_map(|sc| {
                                Some((sc["sceneIndex"].as_i64().unwrap_or(0), sc["sceneName"].as_str()?.to_string()))
                            }).collect()).unwrap_or_default();
                            // OBS lists scenes bottom-up; show them top-down like the OBS UI
                            scenes.sort_by(|a, b| b.0.cmp(&a.0));
                            s.scenes = scenes.into_iter().map(|x| x.1).collect();
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

async fn next_json<S>(stream: &mut S) -> Result<Value, String>
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .map_err(|_| "OBS did not respond".to_string())?
            .ok_or_else(|| "OBS closed the connection".to_string())?
            .map_err(|e| e.to_string())?;
        match msg {
            Message::Text(t) => return serde_json::from_str(&t).map_err(|e| e.to_string()),
            Message::Close(f) => {
                return Err(format!(
                    "OBS closed the connection{}",
                    f.map(|f| format!(" (code {}): {}", u16::from(f.code), f.reason)).unwrap_or_default()
                ))
            }
            _ => continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_matches_reference_algorithm() {
        // Expected value computed independently with Python's hashlib/base64:
        // base64(sha256(base64(sha256(password + salt)) + challenge))
        let s = auth_string(
            "supersecretpassword",
            "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
            "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=",
        );
        assert_eq!(s, "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=");
    }
}
