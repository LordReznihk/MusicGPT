//! MusicGPT Studio: a live broadcasting workstation built around MusicGPT.
//!
//! See docs/STUDIO.md for what it does and the research behind each feature.

pub mod config;
pub mod devices;
pub mod dsp;
pub mod engine;
pub mod ffmpeg;
pub mod library;
pub mod obs;
pub mod outputs;
pub mod playout;
mod api;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing::{info, warn};

pub use api::studio_router;
use config::{OutputConfig, StudioConfig};
use engine::{Command, Engine, EngineHandle, NowPlaying};
use ffmpeg::FfmpegInfo;
use library::Track;
use obs::ObsClient;
use outputs::OutputManager;

pub struct Studio {
    pub root: PathBuf,
    pub http_port: usize,
    pub config: Mutex<StudioConfig>,
    pub engine: EngineHandle,
    pub outputs: OutputManager,
    pub obs: ObsClient,
    pub ffmpeg: Mutex<FfmpegInfo>,
    pub library: Mutex<Arc<Vec<Track>>>,
    pub library_scanning: Mutex<bool>,
}

impl Studio {
    pub async fn start(root: PathBuf, http_port: usize) -> Arc<Studio> {
        let cfg = StudioConfig::load(&root);
        let ff_cfg = cfg.ffmpeg_path.clone();
        let ff = tokio::task::spawn_blocking(move || ffmpeg::detect(&ff_cfg))
            .await
            .unwrap_or_default();
        if ff.found {
            info!("Studio: using {} ({})", ff.path, ff.version);
        } else {
            warn!("Studio: ffmpeg not found; playout and streaming need it (brew install ffmpeg)");
        }
        let engine = Engine::spawn(ff.path.clone());
        let outputs = OutputManager::new(engine.pcm.clone(), root.clone(), http_port);
        let studio = Arc::new(Studio {
            root: root.clone(),
            http_port,
            config: Mutex::new(cfg.clone()),
            engine,
            outputs,
            obs: ObsClient::default(),
            ffmpeg: Mutex::new(ff),
            library: Mutex::new(Arc::new(vec![])),
            library_scanning: Mutex::new(false),
        });
        studio.apply_all(&cfg);
        for o in cfg.outputs.iter().filter(|o| o.enabled_on_start) {
            if let Err(e) = studio.start_output(o.id) {
                warn!("Studio: output \"{}\" did not start: {e}", o.name);
            }
        }
        if cfg.obs.auto_connect {
            studio.obs.connect(cfg.obs.clone());
        }
        studio.clone().rescan_library();
        tokio::spawn(now_playing_task(studio.clone()));
        studio
    }

    fn apply_all(&self, cfg: &StudioConfig) {
        let e = &self.engine;
        e.send(Command::SetInputs(cfg.inputs.clone()));
        e.send(Command::SetMaster(cfg.master.clone(), cfg.master_fader_db));
        e.send(Command::SetDeckFaders(cfg.deck_fader_db));
        e.send(Command::SetCartFader(cfg.cart_fader_db));
        e.send(Command::SetAutomation(cfg.automation.clone()));
        e.send(Command::SetMonitor(cfg.monitor.clone()));
        e.send(Command::SetCarts(cfg.carts.clone()));
    }

    /// Applies a new configuration, touching only what changed.
    /// Returns true when the library folders changed and need a rescan.
    pub fn update_config(&self, new: StudioConfig) -> anyhow::Result<bool> {
        let old = self.config.lock().unwrap().clone();
        let e = &self.engine;
        if old.ffmpeg_path != new.ffmpeg_path {
            let ff = ffmpeg::detect(&new.ffmpeg_path);
            e.send(Command::SetFfmpeg(ff.path.clone()));
            *self.ffmpeg.lock().unwrap() = ff;
        }
        if old.inputs != new.inputs {
            e.send(Command::SetInputs(new.inputs.clone()));
        }
        if old.master != new.master || old.master_fader_db != new.master_fader_db {
            e.send(Command::SetMaster(new.master.clone(), new.master_fader_db));
        }
        if old.deck_fader_db != new.deck_fader_db {
            e.send(Command::SetDeckFaders(new.deck_fader_db));
        }
        if old.cart_fader_db != new.cart_fader_db {
            e.send(Command::SetCartFader(new.cart_fader_db));
        }
        if old.automation != new.automation {
            e.send(Command::SetAutomation(new.automation.clone()));
        }
        if old.monitor != new.monitor {
            e.send(Command::SetMonitor(new.monitor.clone()));
        }
        if old.carts != new.carts {
            e.send(Command::SetCarts(new.carts.clone()));
        }
        for o in &old.outputs {
            if !new.outputs.iter().any(|n| n.id == o.id) {
                self.outputs.forget(&o.id);
            }
        }
        let rescan = old.library_folders != new.library_folders;
        new.save(&self.root)?;
        *self.config.lock().unwrap() = new;
        Ok(rescan)
    }

    pub fn output_config(&self, id: uuid::Uuid) -> Option<OutputConfig> {
        self.config
            .lock()
            .unwrap()
            .outputs
            .iter()
            .find(|o| o.id == id)
            .cloned()
    }

    pub fn start_output(&self, id: uuid::Uuid) -> Result<(), String> {
        let cfg = self.output_config(id).ok_or("No such output")?;
        let ff = self.ffmpeg.lock().unwrap().clone();
        self.outputs.start(cfg, &ff)
    }

    pub fn rescan_library(self: Arc<Self>) {
        {
            let mut s = self.library_scanning.lock().unwrap();
            if *s {
                return;
            }
            *s = true;
        }
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let folders = this.config.lock().unwrap().library_folders.clone();
            let ffprobe = this.ffmpeg.lock().unwrap().ffprobe.clone();
            let tracks = Arc::new(library::scan(&this.root, &folders, &ffprobe));
            info!("Studio: library has {} tracks", tracks.len());
            this.engine.send(Command::SetLibrary(tracks.clone()));
            *this.library.lock().unwrap() = tracks;
            *this.library_scanning.lock().unwrap() = false;
        });
    }

    pub fn find_track(&self, path: &str) -> Track {
        if let Some(t) = self.library.lock().unwrap().iter().find(|t| t.path == path) {
            return t.clone();
        }
        // not in the library (e.g. a file picked directly): probe it now
        let ffprobe = self.ffmpeg.lock().unwrap().ffprobe.clone();
        let tags = if ffprobe.is_empty() {
            Default::default()
        } else {
            ffmpeg::probe(&ffprobe, Path::new(path)).unwrap_or_default()
        };
        let stem = Path::new(path)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        Track {
            path: path.to_string(),
            title: if tags.title.is_empty() { stem } else { tags.title },
            artist: tags.artist,
            album: tags.album,
            genre: tags.genre,
            year: tags.year,
            duration_secs: tags.duration_secs,
            source: "file".into(),
        }
    }

    pub fn playlog_path(&self) -> PathBuf {
        let now = time::OffsetDateTime::now_utc();
        self.root
            .join("studio")
            .join("playlogs")
            .join(format!("playlog-{:04}-{:02}.csv", now.year(), now.month() as u8))
    }
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Reacts to each new track: play log, stream metadata, OBS text source.
async fn now_playing_task(studio: Arc<Studio>) {
    let mut rx = studio.engine.now_playing.clone();
    while rx.changed().await.is_ok() {
        let np: NowPlaying = rx.borrow().clone();
        if np.path.is_empty() {
            continue;
        }
        // play log (UTC timestamps), for royalty reporting
        let path = studio.playlog_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let new_file = !path.exists();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            if new_file {
                let _ = writeln!(f, "played_at_utc,artist,title,album,duration_secs,source,path");
            }
            let ts = time::OffsetDateTime::from_unix_timestamp(np.started_at as i64)
                .ok()
                .and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok())
                .unwrap_or_default();
            let _ = writeln!(
                f,
                "{},{},{},{},{:.1},{},{}",
                ts,
                csv_field(&np.artist),
                csv_field(&np.title),
                csv_field(&np.album),
                np.duration_secs,
                csv_field(&np.source),
                csv_field(&np.path)
            );
        }
        studio.outputs.push_metadata(&np).await;
        let source = studio.config.lock().unwrap().obs.now_playing_source.clone();
        if !source.is_empty() && studio.obs.status().connected {
            let _ = studio.obs.set_text(&source, &np.display).await;
        }
    }
}
