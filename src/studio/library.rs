//! Music library: tracks from your folders plus the clips MusicGPT generated.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::studio::ffmpeg::{self, TrackTags};

pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "aac", "flac", "wav", "ogg", "oga", "opus", "aif", "aiff", "wma", "mp2",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Track {
    /// Absolute path; also the track's identity.
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: String,
    pub duration_secs: f64,
    /// "folder" or "musicgpt".
    pub source: String,
}

impl Track {
    pub fn display(&self) -> String {
        match (self.artist.is_empty(), self.title.is_empty()) {
            (false, false) => format!("{} - {}", self.artist, self.title),
            (true, false) => self.title.clone(),
            _ => Path::new(&self.path)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| self.path.clone()),
        }
    }

    fn from_tags(path: &Path, tags: TrackTags, source: &str) -> Self {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        Self {
            path: path.to_string_lossy().to_string(),
            title: if tags.title.is_empty() { stem } else { tags.title },
            artist: tags.artist,
            album: tags.album,
            genre: tags.genre,
            year: tags.year,
            duration_secs: tags.duration_secs,
            source: source.into(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    /// path -> (mtime secs, size, track)
    entries: HashMap<String, (u64, u64, Track)>,
}

fn file_key(path: &Path) -> Option<(u64, u64)> {
    let md = std::fs::metadata(path).ok()?;
    let mtime = md.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some((mtime, md.len()))
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .map(|e| AUDIO_EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk(&p, out, depth + 1);
        } else if is_audio(&p) {
            out.push(p);
        }
    }
}

/// Maps generated clip paths to the prompt that made them, from the chat history.
fn musicgpt_prompts(root: &Path) -> HashMap<String, String> {
    let mut prompts_by_id: HashMap<String, String> = HashMap::new();
    let mut relpath_by_id: HashMap<String, String> = HashMap::new();
    let Ok(chats) = std::fs::read_dir(root.join("chats")) else {
        return HashMap::new();
    };
    for chat in chats.flatten() {
        let Ok(files) = std::fs::read_dir(chat.path()) else { continue };
        for f in files.flatten() {
            let Ok(bytes) = std::fs::read(f.path()) else { continue };
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else { continue };
            if let Some(u) = v.get("User") {
                if let (Some(id), Some(text)) = (u["id"].as_str(), u["text"].as_str()) {
                    prompts_by_id.insert(id.to_string(), text.to_string());
                }
            } else if let Some(a) = v.get("Ai") {
                if let (Some(id), Some(rel)) = (a["id"].as_str(), a["relpath"].as_str()) {
                    if !rel.is_empty() {
                        relpath_by_id.insert(id.to_string(), rel.to_string());
                    }
                }
            }
        }
    }
    relpath_by_id
        .into_iter()
        .filter_map(|(id, rel)| {
            let abs = root.join(&rel).to_string_lossy().to_string();
            prompts_by_id.get(&id).map(|p| (abs, p.clone()))
        })
        .collect()
}

/// Scans the configured folders and the MusicGPT clips folder.
/// Probing uses ffprobe and is cached by file mtime and size.
pub fn scan(root: &Path, folders: &[String], ffprobe: &str) -> Vec<Track> {
    let cache_path = root.join("studio").join("library-cache.json");
    let mut cache: Cache = std::fs::read(&cache_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut new_cache = Cache::default();
    let mut tracks = vec![];

    let mut probe_one = |p: &Path, source: &str| -> Option<Track> {
        let key = file_key(p)?;
        let ps = p.to_string_lossy().to_string();
        if let Some((m, s, t)) = cache.entries.remove(&ps) {
            if (m, s) == key {
                new_cache.entries.insert(ps, (m, s, t.clone()));
                return Some(t);
            }
        }
        let tags = if ffprobe.is_empty() {
            TrackTags::default()
        } else {
            ffmpeg::probe(ffprobe, p).unwrap_or_default()
        };
        let t = Track::from_tags(p, tags, source);
        new_cache.entries.insert(ps, (key.0, key.1, t.clone()));
        Some(t)
    };

    for folder in folders {
        let mut files = vec![];
        walk(Path::new(folder), &mut files, 0);
        for f in files {
            if let Some(t) = probe_one(&f, "folder") {
                tracks.push(t);
            }
        }
    }

    let prompts = musicgpt_prompts(root);
    let mut generated = vec![];
    walk(&root.join("audios"), &mut generated, 0);
    for f in generated {
        if let Some(mut t) = probe_one(&f, "musicgpt") {
            if let Some(prompt) = prompts.get(&t.path) {
                t.title = prompt.clone();
            }
            t.artist = "MusicGPT".into();
            tracks.push(t);
        }
    }

    if let Some(dir) = cache_path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec(&new_cache) {
        let _ = std::fs::write(&cache_path, bytes);
    }
    tracks.sort_by(|a, b| a.display().to_lowercase().cmp(&b.display().to_lowercase()));
    tracks
}

/// Simple case-insensitive search across the visible fields.
pub fn search<'a>(tracks: &'a [Track], q: &str, limit: usize) -> Vec<&'a Track> {
    let q = q.trim().to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    tracks
        .iter()
        .filter(|t| {
            if words.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {} {} {} {} {}",
                t.title, t.artist, t.album, t.genre, t.year, t.path
            )
            .to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(title: &str, artist: &str) -> Track {
        Track {
            path: format!("/m/{title}.mp3"),
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            genre: "house".into(),
            year: String::new(),
            duration_secs: 1.0,
            source: "folder".into(),
        }
    }

    #[test]
    fn search_matches_all_words() {
        let tracks = vec![t("Night Drive", "Neon"), t("Morning", "Neon"), t("Drive", "Other")];
        let r = search(&tracks, "neon drive", 10);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].title, "Night Drive");
        assert_eq!(search(&tracks, "", 2).len(), 2);
    }

    #[test]
    fn display_falls_back_to_filename() {
        let mut x = t("", "");
        x.path = "/music/cool_song.mp3".into();
        assert_eq!(x.display(), "cool_song");
    }
}
