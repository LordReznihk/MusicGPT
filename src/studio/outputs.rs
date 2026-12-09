//! Outputs: every destination encodes the program feed with its own ffmpeg
//! process and reconnects on its own if the connection drops.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::studio::config::{AudioCodec, OutputConfig, OutputKind, VideoSource};
use crate::studio::engine::{NowPlaying, PcmBlock};
use crate::studio::ffmpeg::FfmpegInfo;

#[derive(Clone, Debug, Serialize, Default)]
pub struct OutputStatus {
    pub id: Uuid,
    pub name: String,
    /// stopped | connecting | live | retrying | error
    pub state: String,
    pub since_ms: u64,
    pub bytes_out: u64,
    pub retries: u32,
    pub dropped_blocks: u64,
    pub last_error: Option<String>,
    pub log: VecDeque<String>,
    /// The ffmpeg command line with passwords and stream keys hidden.
    pub command: String,
    pub url: Option<String>,
    pub last_metadata: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn enc(s: &str) -> String {
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

pub fn normalize_mount(m: &str) -> String {
    let m = m.trim();
    if m.starts_with('/') {
        m.to_string()
    } else {
        format!("/{m}")
    }
}

/// Codec arguments, container format and HTTP content type.
pub fn audio_codec(codec: &AudioCodec, bitrate_kbps: u32, for_file: bool) -> (Vec<String>, &'static str, &'static str) {
    let br = format!("{}k", bitrate_kbps.clamp(16, 512));
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match codec {
        AudioCodec::Mp3 => (v(&["-c:a", "libmp3lame", "-b:a", &br]), "mp3", "audio/mpeg"),
        AudioCodec::Aac => (v(&["-c:a", "aac", "-b:a", &br]), "adts", "audio/aac"),
        AudioCodec::Opus => (v(&["-c:a", "libopus", "-b:a", &br]), "ogg", "audio/ogg"),
        AudioCodec::Vorbis => (v(&["-c:a", "libvorbis", "-b:a", &br]), "ogg", "audio/ogg"),
        AudioCodec::Flac => (
            v(&["-c:a", "flac"]),
            if for_file { "flac" } else { "ogg" },
            "audio/ogg",
        ),
        AudioCodec::Wav => (v(&["-c:a", "pcm_s16le"]), "wav", "audio/wav"),
    }
}

pub fn codec_encoder(codec: &AudioCodec) -> &'static str {
    match codec {
        AudioCodec::Mp3 => "libmp3lame",
        AudioCodec::Aac => "aac",
        AudioCodec::Opus => "libopus",
        AudioCodec::Vorbis => "libvorbis",
        AudioCodec::Flac => "flac",
        AudioCodec::Wav => "pcm_s16le",
    }
}

fn ext_for(codec: &AudioCodec) -> &'static str {
    match codec {
        AudioCodec::Mp3 => "mp3",
        AudioCodec::Aac => "aac",
        AudioCodec::Opus => "opus",
        AudioCodec::Vorbis => "ogg",
        AudioCodec::Flac => "flac",
        AudioCodec::Wav => "wav",
    }
}

pub struct BuiltCommand {
    pub args: Vec<String>,
    /// Same args with secrets replaced, for the UI and logs.
    pub display: String,
    /// The encoded stream comes out on stdout (SHOUTcast, LAN).
    pub stdout_stream: bool,
    /// Where listeners/viewers can find this output, if local.
    pub url: Option<String>,
}

/// Checks that this ffmpeg can do what the output needs, so failures are explained up front.
pub fn check_support(cfg: &OutputConfig, info: &FfmpegInfo) -> Result<(), String> {
    if !info.found {
        return Err("ffmpeg was not found. Install it with `brew install ffmpeg` (or `brew install ffmpeg-full` for SRT/RIST).".into());
    }
    let needs_video = matches!(cfg.kind, OutputKind::Rtmp | OutputKind::Srt | OutputKind::Rist | OutputKind::Hls)
        && cfg.video.source != VideoSource::None;
    let audio_enc = match cfg.kind {
        OutputKind::Rtmp | OutputKind::Srt | OutputKind::Rist | OutputKind::Hls => "aac",
        OutputKind::Lan | OutputKind::Shoutcast => "libmp3lame",
        _ => codec_encoder(&cfg.codec),
    };
    if !info.has_encoder(audio_enc) {
        return Err(format!("This ffmpeg has no `{audio_enc}` encoder. Pick another codec or install ffmpeg-full."));
    }
    if needs_video && !info.has_encoder(&cfg.video.encoder) {
        return Err(format!("This ffmpeg has no `{}` video encoder.", cfg.video.encoder));
    }
    if matches!(cfg.video.source, VideoSource::Camera | VideoSource::Screen) && needs_video && !info.has_avfoundation {
        return Err("Camera and screen capture need ffmpeg's macOS AVFoundation input, which this ffmpeg lacks.".into());
    }
    let proto = match cfg.kind {
        OutputKind::Icecast => Some("icecast"),
        OutputKind::Rtmp => {
            if cfg.url.starts_with("rtmps://") {
                Some("rtmps")
            } else {
                Some("rtmp")
            }
        }
        OutputKind::Srt => Some("srt"),
        OutputKind::Rist => Some("rist"),
        _ => None,
    };
    if let Some(p) = proto {
        if !info.has_protocol(p) {
            let hint = if p == "srt" || p == "rist" {
                " Homebrew's standard ffmpeg doesn't include it. Run `brew install ffmpeg-full` and restart the studio; it's picked up automatically."
            } else {
                ""
            };
            return Err(format!("This ffmpeg can't send `{p}`.{hint}"));
        }
    }
    Ok(())
}

pub fn build_command(cfg: &OutputConfig, data_root: &Path, http_port: usize) -> anyhow::Result<BuiltCommand> {
    let mut a: Vec<String> = vec![];
    let mut secrets: Vec<String> = vec![];
    let push = |a: &mut Vec<String>, items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));
    push(&mut a, &["-hide_banner", "-loglevel", "warning", "-nostats", "-stats_period", "1", "-progress", "pipe:2"]);
    // program feed from the mixer
    push(&mut a, &["-f", "s16le", "-ar", "48000", "-ac", "2", "-i", "pipe:0"]);

    let video_kind = matches!(cfg.kind, OutputKind::Rtmp | OutputKind::Srt | OutputKind::Rist | OutputKind::Hls);
    let has_video = video_kind && cfg.video.source != VideoSource::None;
    let v = &cfg.video;
    let (w, h, fps) = (v.width.max(160) & !1, v.height.max(90) & !1, v.fps.clamp(1, 60));

    if has_video {
        match v.source {
            VideoSource::Image => {
                if v.input.is_empty() {
                    anyhow::bail!("Choose an image file for the video.");
                }
                push(&mut a, &["-re", "-loop", "1", "-framerate", &fps.to_string(), "-i", &v.input]);
            }
            VideoSource::Camera | VideoSource::Screen => {
                let dev = if v.input.is_empty() {
                    if v.source == VideoSource::Screen { "Capture screen 0".to_string() } else { "0".to_string() }
                } else {
                    v.input.clone()
                };
                push(&mut a, &["-f", "avfoundation", "-framerate", &fps.to_string()]);
                if v.source == VideoSource::Screen {
                    push(&mut a, &["-capture_cursor", "1"]);
                }
                push(&mut a, &["-i", &format!("{dev}:none")]);
            }
            _ => {}
        }
        let fit = format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p"
        );
        let graph = match v.source {
            VideoSource::Waveform => format!(
                "[0:a]asplit=2[aout][av];[av]showwaves=s={w}x{h}:mode=cline:rate={fps}:colors=0x5ad1ff,format=yuv420p[vout]"
            ),
            VideoSource::Spectrum => format!(
                "[0:a]asplit=2[aout][av];[av]showspectrum=s={w}x{h}:mode=combined:slide=scroll:color=intensity,fps={fps},format=yuv420p[vout]"
            ),
            _ => format!("[1:v]{fit}[vout];[0:a]anull[aout]"),
        };
        push(&mut a, &["-filter_complex", &graph, "-map", "[vout]", "-map", "[aout]"]);
        let kbps = v.bitrate_kbps.clamp(300, 51_000);
        let gop = (fps * 2).to_string(); // YouTube: keyframe every 2 s
        push(&mut a, &["-c:v", &v.encoder]);
        if v.encoder == "libx264" {
            push(&mut a, &["-preset", "veryfast", "-tune", "zerolatency"]);
        }
        push(&mut a, &[
            "-b:v", &format!("{kbps}k"),
            "-maxrate", &format!("{kbps}k"),
            "-bufsize", &format!("{}k", kbps * 2),
            "-g", &gop,
            "-keyint_min", &gop,
            "-pix_fmt", "yuv420p",
        ]);
    }

    let file_ts = time::OffsetDateTime::now_utc()
        .format(&time::format_description::parse("[year]-[month]-[day]_[hour]-[minute]-[second]")?)
        .unwrap_or_default();

    let mut stdout_stream = false;
    let mut url = None;
    match cfg.kind {
        OutputKind::Icecast => {
            let (codec_args, fmt, ctype) = audio_codec(&cfg.codec, cfg.bitrate_kbps, false);
            a.extend(codec_args);
            let sr = if cfg.codec == AudioCodec::Opus { 48_000 } else { cfg.sample_rate };
            push(&mut a, &["-ar", &sr.to_string(), "-content_type", ctype]);
            if !cfg.stream_name.is_empty() {
                push(&mut a, &["-ice_name", &cfg.stream_name]);
            }
            if !cfg.description.is_empty() {
                push(&mut a, &["-ice_description", &cfg.description]);
            }
            if !cfg.genre.is_empty() {
                push(&mut a, &["-ice_genre", &cfg.genre]);
            }
            push(&mut a, &["-ice_public", if cfg.public { "1" } else { "0" }]);
            if cfg.legacy {
                push(&mut a, &["-legacy_icecast", "1"]);
            }
            if cfg.tls {
                push(&mut a, &["-tls", "1"]);
            }
            let user = if cfg.username.is_empty() { "source" } else { &cfg.username };
            let target = format!(
                "icecast://{}:{}@{}:{}{}",
                enc(user),
                enc(&cfg.password),
                cfg.host,
                cfg.port,
                normalize_mount(&cfg.mount)
            );
            secrets.push(enc(&cfg.password));
            push(&mut a, &["-f", fmt, &target]);
            url = Some(format!(
                "{}://{}:{}{}",
                if cfg.tls { "https" } else { "http" },
                cfg.host,
                cfg.port,
                normalize_mount(&cfg.mount)
            ));
        }
        OutputKind::Shoutcast | OutputKind::Lan => {
            // MP3 only: the SHOUTcast v1 source protocol carries MP3.
            let (codec_args, _, _) = audio_codec(&AudioCodec::Mp3, cfg.bitrate_kbps, false);
            a.extend(codec_args);
            push(&mut a, &["-ar", &cfg.sample_rate.to_string(), "-f", "mp3", "pipe:1"]);
            stdout_stream = true;
            if cfg.kind == OutputKind::Lan {
                url = Some(format!("http://<this-computer>:{http_port}/live{}.mp3", normalize_mount(&cfg.mount)));
            } else {
                url = Some(format!("http://{}:{}/", cfg.host, cfg.port));
            }
        }
        OutputKind::Rtmp | OutputKind::Srt | OutputKind::Rist => {
            if cfg.url.trim().is_empty() {
                anyhow::bail!("Enter the server URL (with stream key) for this output.");
            }
            let sr = if cfg.kind == OutputKind::Rtmp { "44100" } else { "48000" };
            push(&mut a, &["-c:a", "aac", "-b:a", &format!("{}k", cfg.bitrate_kbps.clamp(64, 320)), "-ar", sr]);
            let fmt = if cfg.kind == OutputKind::Rtmp { "flv" } else { "mpegts" };
            push(&mut a, &["-f", fmt, cfg.url.trim()]);
            secrets.extend(url_secrets(cfg.url.trim()));
        }
        OutputKind::Hls => {
            let dir = data_root.join("studio").join("hls").join(cfg.id.to_string());
            std::fs::create_dir_all(&dir)?;
            push(&mut a, &["-c:a", "aac", "-b:a", &format!("{}k", cfg.bitrate_kbps.clamp(64, 320)), "-ar", "48000"]);
            push(&mut a, &[
                "-f", "hls",
                "-hls_time", "4",
                "-hls_list_size", "6",
                "-hls_flags", "delete_segments+omit_endlist",
                &dir.join("index.m3u8").to_string_lossy(),
            ]);
            url = Some(format!("http://<this-computer>:{http_port}/live/hls/{}/index.m3u8", cfg.id));
        }
        OutputKind::Record => {
            let dir = if cfg.path.is_empty() {
                data_root.join("studio").join("recordings")
            } else {
                PathBuf::from(&cfg.path)
            };
            std::fs::create_dir_all(&dir)?;
            let (codec_args, fmt, _) = audio_codec(&cfg.codec, cfg.bitrate_kbps, true);
            a.extend(codec_args);
            let file = dir.join(format!("{}-{}.{}", sanitize(&cfg.name), file_ts, ext_for(&cfg.codec)));
            push(&mut a, &["-ar", "48000", "-f", fmt, &file.to_string_lossy()]);
            url = Some(file.to_string_lossy().to_string());
        }
    }

    let mut display = a
        .iter()
        .map(|s| if s.contains(' ') { format!("\"{s}\"") } else { s.clone() })
        .collect::<Vec<_>>()
        .join(" ");
    for s in secrets.iter().filter(|s| s.len() >= 3) {
        display = display.replace(s.as_str(), "••••");
    }
    Ok(BuiltCommand {
        args: a,
        display,
        stdout_stream,
        url,
    })
}

/// Stream keys and passphrases inside a URL, to hide them in the UI.
pub(crate) fn url_secrets(url: &str) -> Vec<String> {
    let mut out = vec![];
    if let Ok(u) = url::Url::parse(url) {
        if let Some(p) = u.password() {
            out.push(p.to_string());
        }
        for (k, v) in u.query_pairs() {
            if ["passphrase", "streamid", "secret", "key"].contains(&k.as_ref()) {
                out.push(v.to_string());
            }
        }
        if u.scheme().starts_with("rtmp") {
            // the last path segment of an RTMP URL is the stream key
            if let Some(seg) = u.path_segments().and_then(|s| s.last()) {
                if !seg.is_empty() {
                    out.push(seg.to_string());
                }
            }
        }
    }
    out
}

fn sanitize(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() { "recording".into() } else { s }
}

/// Shared registry of LAN streams served at /live/<mount>.mp3.
#[derive(Clone, Default)]
pub struct LanHub {
    streams: Arc<Mutex<HashMap<String, broadcast::Sender<Bytes>>>>,
}

impl LanHub {
    pub fn sender(&self, mount: &str) -> broadcast::Sender<Bytes> {
        let mut m = self.streams.lock().unwrap();
        m.entry(mount.to_string())
            .or_insert_with(|| broadcast::channel(256).0)
            .clone()
    }

    pub fn subscribe(&self, mount: &str) -> Option<broadcast::Receiver<Bytes>> {
        self.streams.lock().unwrap().get(mount).map(|s| s.subscribe())
    }

    pub fn listeners(&self, mount: &str) -> usize {
        self.streams
            .lock()
            .unwrap()
            .get(mount)
            .map(|s| s.receiver_count())
            .unwrap_or(0)
    }

    pub fn remove(&self, mount: &str) {
        self.streams.lock().unwrap().remove(mount);
    }
}

struct Running {
    cancel: CancellationToken,
    status: Arc<Mutex<OutputStatus>>,
    cfg: OutputConfig,
}

#[derive(Clone)]
pub struct OutputManager {
    running: Arc<Mutex<HashMap<Uuid, Running>>>,
    stopped: Arc<Mutex<HashMap<Uuid, OutputStatus>>>,
    pcm: broadcast::Sender<PcmBlock>,
    data_root: PathBuf,
    http_port: usize,
    pub lan: LanHub,
    http: reqwest::Client,
}

impl OutputManager {
    pub fn new(pcm: broadcast::Sender<PcmBlock>, data_root: PathBuf, http_port: usize) -> Self {
        Self {
            running: Default::default(),
            stopped: Default::default(),
            pcm,
            data_root,
            http_port,
            lan: LanHub::default(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn is_running(&self, id: &Uuid) -> bool {
        self.running.lock().unwrap().contains_key(id)
    }

    pub fn statuses(&self) -> Vec<OutputStatus> {
        let mut v: Vec<OutputStatus> = self
            .running
            .lock()
            .unwrap()
            .values()
            .map(|r| r.status.lock().unwrap().clone())
            .collect();
        v.extend(self.stopped.lock().unwrap().values().cloned());
        v
    }

    pub fn start(&self, cfg: OutputConfig, ffmpeg: &FfmpegInfo) -> Result<(), String> {
        if self.is_running(&cfg.id) {
            return Ok(());
        }
        check_support(&cfg, ffmpeg)?;
        let built = build_command(&cfg, &self.data_root, self.http_port).map_err(|e| e.to_string())?;
        let status = Arc::new(Mutex::new(OutputStatus {
            id: cfg.id,
            name: cfg.name.clone(),
            state: "connecting".into(),
            since_ms: now_ms(),
            command: format!("{} {}", ffmpeg.path, built.display),
            url: built.url.clone(),
            ..Default::default()
        }));
        let cancel = CancellationToken::new();
        self.stopped.lock().unwrap().remove(&cfg.id);
        self.running.lock().unwrap().insert(
            cfg.id,
            Running {
                cancel: cancel.clone(),
                status: status.clone(),
                cfg: cfg.clone(),
            },
        );
        let this = self.clone();
        let ffmpeg_path = ffmpeg.path.clone();
        tokio::spawn(async move {
            this.supervise(cfg, ffmpeg_path, status, cancel).await;
        });
        Ok(())
    }

    pub fn stop(&self, id: &Uuid) {
        if let Some(r) = self.running.lock().unwrap().remove(id) {
            r.cancel.cancel();
            let mut s = r.status.lock().unwrap().clone();
            s.state = "stopped".into();
            s.since_ms = now_ms();
            if r.cfg.kind == OutputKind::Lan {
                self.lan.remove(&normalize_mount(&r.cfg.mount));
            }
            self.stopped.lock().unwrap().insert(*id, s);
        }
    }

    pub fn stop_all(&self) {
        let ids: Vec<Uuid> = self.running.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.stop(&id);
        }
    }

    pub fn forget(&self, id: &Uuid) {
        self.stop(id);
        self.stopped.lock().unwrap().remove(id);
    }

    async fn supervise(&self, cfg: OutputConfig, ffmpeg: String, status: Arc<Mutex<OutputStatus>>, cancel: CancellationToken) {
        let mut backoff = 2u64;
        loop {
            // rebuild each time so recordings get a fresh file name
            let built = match build_command(&cfg, &self.data_root, self.http_port) {
                Ok(b) => b,
                Err(e) => {
                    let mut s = status.lock().unwrap();
                    s.state = "error".into();
                    s.last_error = Some(e.to_string());
                    return;
                }
            };
            {
                let mut s = status.lock().unwrap();
                s.state = "connecting".into();
                s.since_ms = now_ms();
                s.url = built.url.clone();
            }
            let started = std::time::Instant::now();
            let result = self.run_once(&cfg, &ffmpeg, &built, &status, &cancel).await;
            if cancel.is_cancelled() {
                return;
            }
            if started.elapsed() > Duration::from_secs(60) {
                backoff = 2;
            }
            {
                let mut s = status.lock().unwrap();
                s.retries += 1;
                s.state = "retrying".into();
                s.since_ms = now_ms();
                if let Err(e) = result {
                    s.last_error = Some(e.to_string());
                }
                push_log(&mut s, format!("Disconnected. Reconnecting in {backoff} s."));
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
            }
            backoff = (backoff * 2).min(30);
        }
    }

    async fn run_once(
        &self,
        cfg: &OutputConfig,
        ffmpeg: &str,
        built: &BuiltCommand,
        status: &Arc<Mutex<OutputStatus>>,
        cancel: &CancellationToken,
    ) -> anyhow::Result<()> {
        // For SHOUTcast, connect and log in before encoding so password errors are clear.
        let mut sc_socket = None;
        if cfg.kind == OutputKind::Shoutcast {
            sc_socket = Some(shoutcast_handshake(cfg).await?);
            push_log(&mut status.lock().unwrap(), "SHOUTcast server accepted the password.".into());
        }

        let mut child = Command::new(ffmpeg)
            .args(&built.args)
            .stdin(Stdio::piped())
            .stdout(if built.stdout_stream { Stdio::piped() } else { Stdio::null() })
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin"))?;
        let stderr = child.stderr.take().ok_or_else(|| anyhow::anyhow!("no stderr"))?;
        let stdout = child.stdout.take();

        // stderr: progress lines and warnings
        let st = status.clone();
        let err_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            let mut last_err: Option<String> = None;
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(v) = line.strip_prefix("total_size=") {
                    if let Ok(n) = v.trim().parse::<u64>() {
                        let mut s = st.lock().unwrap();
                        if n > 0 && s.state != "live" {
                            s.state = "live".into();
                            s.since_ms = now_ms();
                        }
                        s.bytes_out = s.bytes_out.max(n);
                    }
                    continue;
                }
                if line.contains('=') && !line.contains(' ') {
                    continue; // other -progress keys
                }
                let mut s = st.lock().unwrap();
                push_log(&mut s, line.clone());
                last_err = Some(line);
            }
            last_err
        });

        // stdout: SHOUTcast socket or LAN listeners
        let out_task = if let Some(mut stdout) = stdout {
            let st = status.clone();
            let lan = if cfg.kind == OutputKind::Lan {
                Some(self.lan.sender(&normalize_mount(&cfg.mount)))
            } else {
                None
            };
            let mut sock = sc_socket.take();
            Some(tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                loop {
                    let n = match stdout.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    if let Some(s) = sock.as_mut() {
                        if let Err(e) = s.write_all(&buf[..n]).await {
                            push_log(&mut st.lock().unwrap(), format!("SHOUTcast connection lost: {e}"));
                            break;
                        }
                    }
                    if let Some(tx) = &lan {
                        let _ = tx.send(Bytes::copy_from_slice(&buf[..n]));
                    }
                    let mut s = st.lock().unwrap();
                    s.bytes_out += n as u64;
                    if s.state != "live" {
                        s.state = "live".into();
                        s.since_ms = now_ms();
                    }
                }
            }))
        } else {
            None
        };

        // stdin: program audio from the mixer, in real time
        let mut rx = self.pcm.subscribe();
        let mut bytes = Vec::with_capacity(4096);
        let res: anyhow::Result<()> = loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = child.start_kill();
                    break Ok(());
                }
                ex = child.wait() => {
                    break Err(anyhow::anyhow!("ffmpeg exited ({})", ex.map(|e| e.to_string()).unwrap_or_default()));
                }
                msg = rx.recv() => {
                    match msg {
                        Ok(block) => {
                            bytes.clear();
                            for s in block.iter() {
                                bytes.extend_from_slice(&s.to_le_bytes());
                            }
                            if let Err(e) = stdin.write_all(&bytes).await {
                                break Err(anyhow::anyhow!("encoder stopped accepting audio: {e}"));
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            status.lock().unwrap().dropped_blocks += n;
                        }
                        Err(broadcast::error::RecvError::Closed) => break Ok(()),
                    }
                }
            }
        };
        drop(stdin);
        let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        let _ = child.start_kill();
        if let Some(t) = out_task {
            t.abort();
        }
        let last = tokio::time::timeout(Duration::from_secs(1), err_task)
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten();
        match res {
            Err(e) => Err(anyhow::anyhow!("{e}{}", last.map(|l| format!(": {l}")).unwrap_or_default())),
            ok => ok,
        }
    }

    /// Sends the new title to every live output that carries metadata.
    pub async fn push_metadata(&self, np: &NowPlaying) {
        if np.display.is_empty() {
            return;
        }
        let targets: Vec<(OutputConfig, Arc<Mutex<OutputStatus>>)> = self
            .running
            .lock()
            .unwrap()
            .values()
            .filter(|r| r.cfg.send_metadata)
            .map(|r| (r.cfg.clone(), r.status.clone()))
            .collect();
        for (cfg, status) in targets {
            let res = match cfg.kind {
                // Out-of-band updates only work for MP3/AAC; Ogg carries metadata in-stream.
                OutputKind::Icecast if matches!(cfg.codec, AudioCodec::Mp3 | AudioCodec::Aac) => {
                    let (user, pass) = if cfg.admin_user.is_empty() {
                        (if cfg.username.is_empty() { "source".to_string() } else { cfg.username.clone() }, cfg.password.clone())
                    } else {
                        (cfg.admin_user.clone(), cfg.admin_password.clone())
                    };
                    let url = format!(
                        "{}://{}:{}/admin/metadata?mount={}&mode=updinfo&song={}",
                        if cfg.tls { "https" } else { "http" },
                        cfg.host,
                        cfg.port,
                        enc(&normalize_mount(&cfg.mount)),
                        enc(&np.display)
                    );
                    self.http.get(url).basic_auth(user, Some(pass)).send().await.map(|r| r.status())
                }
                OutputKind::Shoutcast => {
                    let pass = if cfg.admin_password.is_empty() { cfg.password.clone() } else { cfg.admin_password.clone() };
                    let url = format!(
                        "http://{}:{}/admin.cgi?sid={}&mode=updinfo&song={}&pass={}",
                        cfg.host,
                        cfg.port,
                        cfg.sid.max(1),
                        enc(&np.display),
                        enc(&pass)
                    );
                    self.http.get(url).basic_auth("admin", Some(pass)).send().await.map(|r| r.status())
                }
                _ => continue,
            };
            let mut s = status.lock().unwrap();
            match res {
                Ok(code) if code.is_success() => s.last_metadata = Some(np.display.clone()),
                Ok(code) => push_log(&mut s, format!("Metadata update refused by server: HTTP {code}")),
                Err(e) => push_log(&mut s, format!("Metadata update failed: {e}")),
            }
        }
    }
}

fn push_log(s: &mut OutputStatus, line: String) {
    let ts = time::OffsetDateTime::now_utc();
    let line = format!("{:02}:{:02}:{:02} {line}", ts.hour(), ts.minute(), ts.second());
    s.log.push_back(line);
    while s.log.len() > 40 {
        s.log.pop_front();
    }
}

/// SHOUTcast v1 source login: connect to portbase+1, send the password line,
/// expect "OK2", then send the icy-* stream headers and a blank line.
/// (DNAS docs: sc-mirror.shoutca.st/docs/DNAS_Server_Source_Support.html;
/// handshake: opennet.ru/base/sys/radio_protocols.txt.html)
async fn shoutcast_handshake(cfg: &OutputConfig) -> anyhow::Result<tokio::net::TcpStream> {
    let port = cfg.port.checked_add(1).ok_or_else(|| anyhow::anyhow!("invalid port"))?;
    let mut sock = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect((cfg.host.as_str(), port)),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Timed out connecting to {}:{port}", cfg.host))??;
    // DNAS 2.4.7+: "password:#sid" selects the stream for v1 sources.
    let password = if cfg.sid > 1 {
        format!("{}:#{}", cfg.password, cfg.sid)
    } else {
        cfg.password.clone()
    };
    sock.write_all(format!("{password}\r\n").as_bytes()).await?;
    let mut reply = Vec::new();
    let mut byte = [0u8; 1];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !reply.ends_with(b"\r\n\r\n") && !reply.ends_with(b"\n\n") && reply.len() < 1024 {
        // Once the first line is in, extra lines (icy-caps) are optional: wait briefly.
        let first_line_done = reply.contains(&b'\n');
        let read = if first_line_done {
            match tokio::time::timeout(Duration::from_millis(700), sock.read(&mut byte)).await {
                Ok(r) => r?,
                Err(_) => break,
            }
        } else {
            tokio::time::timeout_at(deadline, sock.read(&mut byte))
                .await
                .map_err(|_| anyhow::anyhow!("The server didn't answer the login"))??
        };
        if read == 0 {
            break;
        }
        reply.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&reply);
    if !text.trim_start().to_uppercase().starts_with("OK") {
        anyhow::bail!(
            "SHOUTcast server rejected the login (reply: {:?}). Check the password and that port {port} (portbase+1) is reachable.",
            text.trim()
        );
    }
    let headers = format!(
        "icy-name:{}\r\nicy-genre:{}\r\nicy-pub:{}\r\nicy-br:{}\r\nicy-url:{}\r\n\r\n",
        cfg.stream_name.replace(['\r', '\n'], " "),
        cfg.genre.replace(['\r', '\n'], " "),
        if cfg.public { 1 } else { 0 },
        cfg.bitrate_kbps,
        cfg.website.replace(['\r', '\n'], " "),
    );
    sock.write_all(headers.as_bytes()).await?;
    Ok(sock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::config::VideoConfig;

    fn info_all() -> FfmpegInfo {
        let mut i = FfmpegInfo {
            found: true,
            path: "ffmpeg".into(),
            ..Default::default()
        };
        for p in ["icecast", "rtmp", "rtmps"] {
            i.protocols.insert(p.into());
        }
        for e in ["libmp3lame", "aac", "libx264", "libopus", "flac", "pcm_s16le"] {
            i.encoders.insert(e.into());
        }
        i
    }

    #[test]
    fn icecast_command_encodes_credentials_and_hides_them() {
        let cfg = OutputConfig {
            kind: OutputKind::Icecast,
            host: "radio.example.com".into(),
            port: 8000,
            mount: "live".into(),
            password: "p@ss word".into(),
            stream_name: "My Station".into(),
            ..Default::default()
        };
        let b = build_command(&cfg, Path::new("/tmp"), 8642).unwrap();
        let target = b.args.last().unwrap();
        assert_eq!(target, "icecast://source:p%40ss%20word@radio.example.com:8000/live");
        assert!(b.args.windows(2).any(|w| w[0] == "-content_type" && w[1] == "audio/mpeg"));
        assert!(!b.display.contains("p%40ss%20word"));
        assert!(b.display.contains("••••"));
    }

    #[test]
    fn rtmp_command_follows_youtube_recommendations() {
        let cfg = OutputConfig {
            kind: OutputKind::Rtmp,
            url: "rtmps://a.rtmp.youtube.com/live2/abcd-efgh-1234".into(),
            video: VideoConfig {
                source: VideoSource::Waveform,
                fps: 30,
                ..Default::default()
            },
            ..Default::default()
        };
        let b = build_command(&cfg, Path::new("/tmp"), 8642).unwrap();
        let s = b.args.join(" ");
        assert!(s.contains("-g 60"), "{s}");
        assert!(s.contains("-c:a aac"));
        assert!(s.contains("-ar 44100"));
        assert!(s.contains("-f flv rtmps://"));
        assert!(!b.display.contains("abcd-efgh-1234"));
    }

    #[test]
    fn srt_needs_protocol_support() {
        let cfg = OutputConfig {
            kind: OutputKind::Srt,
            url: "srt://1.2.3.4:9000?mode=caller".into(),
            ..Default::default()
        };
        let err = check_support(&cfg, &info_all()).unwrap_err();
        assert!(err.contains("ffmpeg-full"));
        let mut info = info_all();
        info.protocols.insert("srt".into());
        assert!(check_support(&cfg, &info).is_ok());
    }

    #[test]
    fn lan_and_shoutcast_stream_mp3_on_stdout() {
        for kind in [OutputKind::Lan, OutputKind::Shoutcast] {
            let cfg = OutputConfig {
                kind,
                ..Default::default()
            };
            let b = build_command(&cfg, Path::new("/tmp"), 8642).unwrap();
            assert!(b.stdout_stream);
            assert_eq!(b.args.last().unwrap(), "pipe:1");
        }
    }

    #[test]
    fn opus_forces_48k() {
        let cfg = OutputConfig {
            kind: OutputKind::Icecast,
            codec: AudioCodec::Opus,
            sample_rate: 44_100,
            ..Default::default()
        };
        let b = build_command(&cfg, Path::new("/tmp"), 8642).unwrap();
        assert!(b.args.windows(2).any(|w| w[0] == "-ar" && w[1] == "48000"));
        assert!(b.args.windows(2).any(|w| w[0] == "-content_type" && w[1] == "audio/ogg"));
    }

    #[tokio::test]
    async fn shoutcast_handshake_against_fake_server() -> anyhow::Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 64];
            let n = s.read(&mut buf).await.unwrap();
            let pw = String::from_utf8_lossy(&buf[..n]).to_string();
            s.write_all(b"OK2\r\nicy-caps:11\r\n\r\n").await.unwrap();
            let mut hdr = vec![0u8; 512];
            let n = s.read(&mut hdr).await.unwrap();
            (pw, String::from_utf8_lossy(&hdr[..n]).to_string())
        });
        let cfg = OutputConfig {
            kind: OutputKind::Shoutcast,
            host: "127.0.0.1".into(),
            port: port - 1,
            password: "hackme".into(),
            stream_name: "Test FM".into(),
            ..Default::default()
        };
        let _sock = shoutcast_handshake(&cfg).await?;
        let (pw, hdr) = server.await?;
        assert_eq!(pw, "hackme\r\n");
        assert!(hdr.starts_with("icy-name:Test FM\r\n"));
        assert!(hdr.ends_with("\r\n\r\n"));
        Ok(())
    }
}
