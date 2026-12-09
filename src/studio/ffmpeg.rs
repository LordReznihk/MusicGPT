//! Locating ffmpeg, checking what it supports, and decoding/probing files.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct FfmpegInfo {
    pub path: String,
    pub ffprobe: String,
    pub version: String,
    pub found: bool,
    pub protocols: BTreeSet<String>,
    pub encoders: BTreeSet<String>,
    pub has_avfoundation: bool,
}

impl FfmpegInfo {
    pub fn has_protocol(&self, p: &str) -> bool {
        self.protocols.contains(p)
    }
    pub fn has_encoder(&self, e: &str) -> bool {
        self.encoders.contains(e)
    }
}

fn candidates(configured: &str) -> Vec<PathBuf> {
    let mut v = vec![];
    if !configured.is_empty() {
        v.push(PathBuf::from(configured));
    }
    // Homebrew's ffmpeg-full is keg-only and is the build with SRT and RIST
    // (formulae.brew.sh/formula/ffmpeg-full); prefer it when present.
    v.push(PathBuf::from("/opt/homebrew/opt/ffmpeg-full/bin/ffmpeg"));
    v.push(PathBuf::from("/usr/local/opt/ffmpeg-full/bin/ffmpeg"));
    v.push(PathBuf::from("/opt/homebrew/bin/ffmpeg"));
    v.push(PathBuf::from("/usr/local/bin/ffmpeg"));
    v.push(PathBuf::from("/usr/bin/ffmpeg"));
    if let Some(paths) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&paths) {
            v.push(p.join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" }));
        }
    }
    v
}

fn list_section(bin: &Path, flag: &str) -> String {
    Command::new(bin)
        .args(["-hide_banner", flag])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Parses `ffmpeg -protocols` output into the set of output protocol names.
pub fn parse_output_protocols(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut in_output = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Output:") {
            in_output = true;
            continue;
        }
        if t.starts_with("Input:") {
            in_output = false;
            continue;
        }
        if in_output && !t.is_empty() {
            out.insert(t.to_string());
        }
    }
    out
}

/// Parses `ffmpeg -encoders` lines like " A....D libmp3lame  ...".
pub fn parse_encoders(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut started = false;
    for line in text.lines() {
        if line.trim_start().starts_with("------") {
            started = true;
            continue;
        }
        if !started {
            continue;
        }
        let mut parts = line.split_whitespace();
        let _flags = parts.next();
        if let Some(name) = parts.next() {
            out.insert(name.to_string());
        }
    }
    out
}

pub fn detect(configured: &str) -> FfmpegInfo {
    for c in candidates(configured) {
        if !c.is_file() {
            continue;
        }
        let version = Command::new(&c)
            .arg("-version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let Ok(version) = version else { continue };
        if !version.status.success() {
            continue;
        }
        let version = String::from_utf8_lossy(&version.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .to_string();
        let protocols = parse_output_protocols(&list_section(&c, "-protocols"));
        let encoders = parse_encoders(&list_section(&c, "-encoders"));
        let devices = list_section(&c, "-devices");
        let ffprobe = c.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
        return FfmpegInfo {
            path: c.to_string_lossy().to_string(),
            ffprobe: if ffprobe.is_file() {
                ffprobe.to_string_lossy().to_string()
            } else {
                String::new()
            },
            version,
            found: true,
            protocols,
            encoders,
            has_avfoundation: devices.contains("avfoundation"),
        };
    }
    FfmpegInfo::default()
}

/// A running ffmpeg process decoding a file to interleaved f32 stereo at 48 kHz.
pub struct Decoder {
    child: Child,
    stdout: std::process::ChildStdout,
}

impl Decoder {
    pub fn open(ffmpeg: &str, path: &Path, start_secs: f64) -> anyhow::Result<Self> {
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if start_secs > 0.0 {
            cmd.args(["-ss", &format!("{start_secs:.3}")]);
        }
        cmd.arg("-i")
            .arg(path)
            .args(["-vn", "-f", "f32le", "-ac", "2", "-ar", "48000", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn()?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow::anyhow!("no stdout"))?;
        Ok(Self { child, stdout })
    }

    /// Reads up to `max_samples` samples. Returns an empty vec at the end of the file.
    pub fn read_samples(&mut self, max_samples: usize) -> std::io::Result<Vec<f32>> {
        let mut bytes = vec![0u8; max_samples * 4];
        let mut filled = 0;
        while filled < bytes.len() {
            let n = self.stdout.read(&mut bytes[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
            if filled % 8 == 0 && filled >= 8 * 512 {
                break;
            }
        }
        let usable = filled - filled % 4;
        Ok(bytes[..usable]
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect())
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Decodes a whole (short) file into memory. Used for cart wall jingles.
pub fn decode_all(ffmpeg: &str, path: &Path, max_secs: f64) -> anyhow::Result<Vec<f32>> {
    let mut d = Decoder::open(ffmpeg, path, 0.0)?;
    let max = (max_secs * 48_000.0 * 2.0) as usize;
    let mut out = Vec::new();
    loop {
        let chunk = d.read_samples(48_000)?;
        if chunk.is_empty() {
            break;
        }
        out.extend_from_slice(&chunk);
        if out.len() >= max {
            out.truncate(max);
            break;
        }
    }
    if out.len() % 2 == 1 {
        out.pop();
    }
    Ok(out)
}

#[derive(Clone, Debug, Default, Serialize, serde::Deserialize, PartialEq)]
pub struct TrackTags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: String,
    pub duration_secs: f64,
}

/// Reads tags and duration with ffprobe.
pub fn probe(ffprobe: &str, path: &Path) -> anyhow::Result<TrackTags> {
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_entries",
            "format=duration:format_tags",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    Ok(tags_from_probe_json(&v))
}

pub fn tags_from_probe_json(v: &serde_json::Value) -> TrackTags {
    let format = &v["format"];
    let tags = &format["tags"];
    let get = |keys: &[&str]| -> String {
        if let Some(map) = tags.as_object() {
            for (k, val) in map {
                if keys.iter().any(|want| k.eq_ignore_ascii_case(want)) {
                    if let Some(s) = val.as_str() {
                        return s.trim().to_string();
                    }
                }
            }
        }
        String::new()
    };
    TrackTags {
        title: get(&["title"]),
        artist: get(&["artist", "album_artist"]),
        album: get(&["album"]),
        genre: get(&["genre"]),
        year: get(&["date", "year"]),
        duration_secs: format["duration"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0),
    }
}

/// Lists AVFoundation capture devices (macOS) by parsing ffmpeg's log output.
pub fn list_avfoundation_devices(ffmpeg: &str) -> (Vec<String>, Vec<String>) {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output();
    let Ok(out) = out else {
        return (vec![], vec![]);
    };
    parse_avfoundation_list(&String::from_utf8_lossy(&out.stderr))
}

pub fn parse_avfoundation_list(text: &str) -> (Vec<String>, Vec<String>) {
    let mut video = vec![];
    let mut audio = vec![];
    let mut section = 0;
    for line in text.lines() {
        if line.contains("video devices:") {
            section = 1;
            continue;
        }
        if line.contains("audio devices:") {
            section = 2;
            continue;
        }
        // "[AVFoundation indev @ 0x...] [0] FaceTime HD Camera"
        if let Some(idx) = line.rfind("] [") {
            let rest = &line[idx + 3..];
            if let Some(close) = rest.find(']') {
                let name = rest[close + 1..].trim().to_string();
                match section {
                    1 => video.push(name),
                    2 => audio.push(name),
                    _ => {}
                }
            }
        }
    }
    (video, audio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_protocols() {
        let text = "Supported file protocols:\nInput:\n  file\n  srt\nOutput:\n  file\n  icecast\n  rtmp\n  rtmps\n";
        let p = parse_output_protocols(text);
        assert!(p.contains("icecast"));
        assert!(p.contains("rtmps"));
        assert!(!p.contains("srt"));
    }

    #[test]
    fn parses_encoders() {
        let text = "Encoders:\n V..... = Video\n ------\n V....D libx264              libx264 H.264\n A....D libmp3lame           MP3\n";
        let e = parse_encoders(text);
        assert!(e.contains("libx264"));
        assert!(e.contains("libmp3lame"));
    }

    #[test]
    fn parses_avfoundation() {
        let text = "[AVFoundation indev @ 0x1] AVFoundation video devices:\n[AVFoundation indev @ 0x1] [0] FaceTime HD Camera\n[AVFoundation indev @ 0x1] [1] Capture screen 0\n[AVFoundation indev @ 0x1] AVFoundation audio devices:\n[AVFoundation indev @ 0x1] [0] G10 MIXER\n";
        let (v, a) = parse_avfoundation_list(text);
        assert_eq!(v, vec!["FaceTime HD Camera", "Capture screen 0"]);
        assert_eq!(a, vec!["G10 MIXER"]);
    }

    #[test]
    fn parses_probe_json() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"format":{"duration":"181.5","tags":{"TITLE":"Song","ARTIST":"Band"}}}"#,
        )
        .unwrap();
        let t = tags_from_probe_json(&v);
        assert_eq!(t.title, "Song");
        assert_eq!(t.artist, "Band");
        assert_eq!(t.duration_secs, 181.5);
    }
}
