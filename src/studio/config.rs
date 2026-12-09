//! Persistent studio configuration, stored as JSON in the data folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::studio::dsp::{ChannelProcessing, MasterProcessing};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelMode {
    /// Device channels 1+2 as left/right.
    Stereo,
    /// Device channel 1 to both sides.
    MonoLeft,
    /// Device channel 2 to both sides.
    MonoRight,
    /// Channels 1 and 2 summed to mono.
    MonoSum,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum DuckMode {
    /// Never duck the music for this channel.
    Off,
    /// Duck the music whenever this channel is switched on (SPL-style mic button).
    WhileOn,
    /// Duck only while the channel has signal above the threshold (voice activated).
    VoiceActivated,
}

/// A live input: a sound device such as the G10 mixer or a USB mic receiver.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct InputChannelConfig {
    pub id: Uuid,
    pub name: String,
    /// Device name as reported by the OS ("G10 MIXER", ...). Empty = not assigned.
    pub device: String,
    pub mode: ChannelMode,
    pub gain_db: f32,
    pub fader_db: f32,
    pub on: bool,
    pub duck: DuckMode,
    pub processing: ChannelProcessing,
    /// Send to the cue/headphone bus.
    pub cue: bool,
}

impl Default for InputChannelConfig {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: "Mic".into(),
            device: String::new(),
            mode: ChannelMode::Stereo,
            gain_db: 0.0,
            fader_db: 0.0,
            on: false,
            duck: DuckMode::WhileOn,
            processing: ChannelProcessing::voice_preset(),
            cue: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AutomationConfig {
    pub crossfade_secs: f32,
    /// When the playlist runs out, pick random tracks from the library.
    pub random_top_up: bool,
    /// Re-queue tracks after they play.
    pub loop_playlist: bool,
    /// Duck depth for music while a mic is live.
    pub duck_db: f32,
    /// Threshold for voice-activated ducking.
    pub duck_threshold_db: f32,
    /// Alarm after this many seconds of silence on the program bus (0 = off).
    pub silence_alarm_secs: f32,
    pub silence_threshold_db: f32,
    /// Start the next track automatically when silence is detected.
    pub silence_skip: bool,
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            crossfade_secs: 4.0,
            random_top_up: false,
            loop_playlist: false,
            duck_db: -12.0,
            duck_threshold_db: -38.0,
            silence_alarm_secs: 15.0,
            silence_threshold_db: -50.0,
            silence_skip: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MonitorConfig {
    /// Output device for headphones/speakers. Empty = off.
    pub device: String,
    pub level_db: f32,
    /// "program" or "cue".
    pub source: String,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            device: String::new(),
            level_db: -6.0,
            source: "program".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum OutputKind {
    /// Icecast 2 source (HTTP PUT, SOURCE fallback with `legacy`).
    Icecast,
    /// SHOUTcast v1 source protocol (also accepted by DNAS 2.x as stream #1).
    Shoutcast,
    /// RTMP or RTMPS (YouTube, Twitch, Facebook, restreamers). Needs video.
    Rtmp,
    /// SRT caller/listener, MPEG-TS payload.
    Srt,
    /// RIST, MPEG-TS payload.
    Rist,
    /// HLS on this computer's web server for LAN viewers.
    Hls,
    /// MP3 stream served by this app at /live/<mount>.mp3 for LAN listeners and OBS.
    Lan,
    /// Record program to a file.
    Record,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    Mp3,
    Aac,
    Opus,
    Vorbis,
    Flac,
    Wav,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum VideoSource {
    /// Audio-only output.
    None,
    /// Waveform visual drawn from the program audio.
    Waveform,
    /// Spectrum visual drawn from the program audio.
    Spectrum,
    /// A still image (logo/artwork) looped.
    Image,
    /// A camera (macOS AVFoundation device name or index).
    Camera,
    /// A screen capture (macOS AVFoundation "Capture screen N").
    Screen,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VideoConfig {
    pub source: VideoSource,
    /// Image path, or AVFoundation device name/index for camera/screen.
    pub input: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    /// "libx264" or "h264_videotoolbox" (Apple hardware encoder).
    pub encoder: String,
}

impl Default for VideoConfig {
    fn default() -> Self {
        Self {
            source: VideoSource::None,
            input: String::new(),
            width: 1280,
            height: 720,
            fps: 30,
            // YouTube recommends 8 Mbps for 720p30 H.264 (support.google.com/youtube/answer/2853702)
            bitrate_kbps: 6000,
            encoder: "libx264".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct OutputConfig {
    pub id: Uuid,
    pub name: String,
    pub kind: OutputKind,
    pub enabled_on_start: bool,
    // server
    pub host: String,
    pub port: u16,
    pub mount: String,
    pub username: String,
    pub password: String,
    pub tls: bool,
    /// Icecast < 2.4 (SOURCE method).
    pub legacy: bool,
    /// Admin credentials for metadata updates (optional; falls back to source login).
    pub admin_user: String,
    pub admin_password: String,
    /// SHOUTcast DNAS 2 stream id.
    pub sid: u32,
    /// Full URL for RTMP/SRT/RIST, e.g. rtmps://a.rtmp.youtube.com/live2/KEY
    pub url: String,
    // stream info
    pub stream_name: String,
    pub description: String,
    pub genre: String,
    pub website: String,
    pub public: bool,
    // encoding
    pub codec: AudioCodec,
    pub bitrate_kbps: u32,
    pub sample_rate: u32,
    pub video: VideoConfig,
    /// Record: folder (default: data folder/studio/recordings).
    pub path: String,
    /// Push now-playing titles to the server.
    pub send_metadata: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: "New output".into(),
            kind: OutputKind::Icecast,
            enabled_on_start: false,
            host: "localhost".into(),
            port: 8000,
            mount: "/live".into(),
            username: "source".into(),
            password: String::new(),
            tls: false,
            legacy: false,
            admin_user: String::new(),
            admin_password: String::new(),
            sid: 1,
            url: String::new(),
            stream_name: "MusicGPT Radio".into(),
            description: String::new(),
            genre: String::new(),
            website: String::new(),
            public: false,
            codec: AudioCodec::Mp3,
            bitrate_kbps: 128,
            sample_rate: 44_100,
            video: VideoConfig::default(),
            path: String::new(),
            send_metadata: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ObsConfig {
    pub host: String,
    pub port: u16,
    pub password: String,
    pub auto_connect: bool,
    /// Name of an OBS text source to receive "Artist - Title".
    pub now_playing_source: String,
}

impl Default for ObsConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 4455,
            password: String::new(),
            auto_connect: false,
            now_playing_source: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct CartSlot {
    pub label: String,
    pub path: String,
    pub gain_db: f32,
    /// Hotkey shown in the UI (e.g. "F1").
    pub hotkey: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StudioConfig {
    pub station_name: String,
    /// Path to ffmpeg; empty = auto-detect (prefers Homebrew ffmpeg-full).
    pub ffmpeg_path: String,
    pub library_folders: Vec<String>,
    pub inputs: Vec<InputChannelConfig>,
    pub master: MasterProcessing,
    pub master_fader_db: f32,
    pub deck_fader_db: [f32; 2],
    pub cart_fader_db: f32,
    pub automation: AutomationConfig,
    pub monitor: MonitorConfig,
    pub outputs: Vec<OutputConfig>,
    pub obs: ObsConfig,
    pub carts: Vec<CartSlot>,
    pub loudness_target_lufs: f32,
}

impl Default for StudioConfig {
    fn default() -> Self {
        let carts = (1..=16)
            .map(|i| CartSlot {
                label: String::new(),
                path: String::new(),
                gain_db: 0.0,
                hotkey: if i <= 12 { format!("F{i}") } else { String::new() },
            })
            .collect();
        Self {
            station_name: "MusicGPT Radio".into(),
            ffmpeg_path: String::new(),
            library_folders: vec![],
            inputs: vec![],
            master: MasterProcessing::default(),
            master_fader_db: 0.0,
            deck_fader_db: [0.0, 0.0],
            cart_fader_db: 0.0,
            automation: AutomationConfig::default(),
            monitor: MonitorConfig::default(),
            outputs: vec![],
            obs: ObsConfig::default(),
            carts,
            // AES TD1008: -16 LUFS for music radio streams.
            loudness_target_lufs: -16.0,
        }
    }
}

impl StudioConfig {
    pub fn path(root: &Path) -> PathBuf {
        root.join("studio").join("config.json")
    }

    pub fn load(root: &Path) -> Self {
        let path = Self::path(root);
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<StudioConfig>(&bytes) {
                Ok(cfg) => cfg,
                Err(err) => {
                    tracing::error!("Studio config at {path:?} is invalid ({err}); keeping a backup and starting fresh");
                    let _ = std::fs::copy(&path, path.with_extension("json.bad"));
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, root: &Path) -> anyhow::Result<()> {
        let path = Self::path(root);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, &path)?;
        #[cfg(unix)]
        {
            // the file holds stream passwords: owner read/write only
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!("studio-cfg-{}", Uuid::new_v4()));
        let mut cfg = StudioConfig::default();
        cfg.inputs.push(InputChannelConfig {
            name: "G10".into(),
            device: "G10 MIXER".into(),
            ..Default::default()
        });
        cfg.save(&dir)?;
        let loaded = StudioConfig::load(&dir);
        assert_eq!(cfg, loaded);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn partial_config_fills_defaults() {
        let cfg: StudioConfig = serde_json::from_str(r#"{"station_name":"X"}"#).unwrap();
        assert_eq!(cfg.station_name, "X");
        assert_eq!(cfg.carts.len(), 16);
    }
}
