//! Players: two decks for music (crossfading automation) and a cart wall.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::studio::dsp::{SmoothGain, SAMPLE_RATE};
use crate::studio::ffmpeg::Decoder;
use crate::studio::library::Track;

/// A track waiting in the playlist.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct QueueItem {
    pub id: Uuid,
    pub track: Track,
}

impl QueueItem {
    pub fn new(track: Track) -> Self {
        Self {
            id: Uuid::new_v4(),
            track,
        }
    }
}

#[derive(Default)]
struct DeckBuffer {
    data: VecDeque<f32>,
    eof: bool,
    error: Option<String>,
}

const DECK_BUFFER_SECS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeckState {
    Empty,
    Loaded,
    Playing,
    Paused,
    Ended,
}

pub struct Deck {
    pub item: Option<QueueItem>,
    buffer: Arc<Mutex<DeckBuffer>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub state: DeckState,
    pub position_frames: u64,
    /// Envelope used for crossfades and fade-outs (separate from the fader).
    pub fade: SmoothGain,
    pub fade_target: f32,
    /// Per-frame step of the current fade.
    pub fade_step: f32,
    /// Stop when the fade reaches zero.
    pub stop_after_fade: bool,
    /// The automation already started the next track from this deck's outro.
    pub segued: bool,
    pub underruns: u64,
}

impl Default for Deck {
    fn default() -> Self {
        Self {
            item: None,
            buffer: Arc::new(Mutex::new(DeckBuffer::default())),
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
            state: DeckState::Empty,
            position_frames: 0,
            fade: SmoothGain::new(1.0),
            fade_target: 1.0,
            fade_step: 1.0,
            stop_after_fade: false,
            segued: false,
            underruns: 0,
        }
    }
}

impl Deck {
    pub fn load(&mut self, ffmpeg: &str, item: QueueItem) {
        self.unload();
        let buffer = Arc::new(Mutex::new(DeckBuffer::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let path = PathBuf::from(&item.track.path);
        let ffmpeg = ffmpeg.to_string();
        let b = buffer.clone();
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("deck-decoder".into())
            .spawn(move || decode_loop(&ffmpeg, path, b, s))
            .ok();
        self.item = Some(item);
        self.buffer = buffer;
        self.stop = stop;
        self.thread = thread;
        self.state = DeckState::Loaded;
        self.position_frames = 0;
        self.fade = SmoothGain::new(1.0);
        self.fade_target = 1.0;
        self.stop_after_fade = false;
        self.segued = false;
    }

    pub fn unload(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            // the decoder thread exits within one read; don't block the mixer on it
            std::thread::spawn(move || {
                let _ = t.join();
            });
        }
        self.item = None;
        self.state = DeckState::Empty;
        self.position_frames = 0;
    }

    pub fn play(&mut self) {
        if matches!(self.state, DeckState::Loaded | DeckState::Paused) {
            self.state = DeckState::Playing;
        }
    }

    pub fn pause(&mut self) {
        if self.state == DeckState::Playing {
            self.state = DeckState::Paused;
        }
    }

    pub fn fade_out(&mut self, secs: f32) {
        let frames = (secs.max(0.05) * SAMPLE_RATE as f32).max(1.0);
        self.fade_target = 0.0;
        self.fade_step = self.fade.current.max(0.001) / frames;
        self.stop_after_fade = true;
    }

    pub fn fade_in_from_zero(&mut self, secs: f32) {
        let frames = (secs.max(0.05) * SAMPLE_RATE as f32).max(1.0);
        self.fade = SmoothGain::new(0.0);
        self.fade_target = 1.0;
        self.fade_step = 1.0 / frames;
    }

    pub fn duration_secs(&self) -> f64 {
        self.item.as_ref().map(|i| i.track.duration_secs).unwrap_or(0.0)
    }

    pub fn position_secs(&self) -> f64 {
        self.position_frames as f64 / SAMPLE_RATE as f64
    }

    /// Seconds left, if the duration is known.
    pub fn remaining_secs(&self) -> Option<f64> {
        let d = self.duration_secs();
        if d > 0.0 {
            Some((d - self.position_secs()).max(0.0))
        } else {
            None
        }
    }

    pub fn error(&self) -> Option<String> {
        self.buffer.lock().ok().and_then(|b| b.error.clone())
    }

    /// Mixes `frames` frames into `out` (adds), applying the fade envelope and `gain`.
    pub fn mix_into(&mut self, out: &mut [f32], gain: f32, scratch: &mut Vec<f32>) {
        if self.state != DeckState::Playing {
            return;
        }
        let frames = out.len() / 2;
        scratch.clear();
        let mut eof = false;
        if let Ok(mut b) = self.buffer.lock() {
            let n = (frames * 2).min(b.data.len());
            scratch.extend(b.data.drain(..n));
            eof = b.eof && b.data.is_empty();
        }
        let got = scratch.len() / 2;
        if got < frames {
            if eof {
                // finished
            } else {
                self.underruns += 1;
            }
            scratch.resize(frames * 2, 0.0);
        }
        self.fade.apply(scratch, self.fade_target, self.fade_step);
        for (o, s) in out.iter_mut().zip(scratch.iter()) {
            *o += s * gain;
        }
        self.position_frames += got as u64;
        if self.stop_after_fade && self.fade.current <= 0.0005 {
            self.state = DeckState::Ended;
            self.stop.store(true, Ordering::SeqCst);
        } else if eof && got < frames {
            self.state = DeckState::Ended;
        }
    }
}

impl Drop for Deck {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn decode_loop(ffmpeg: &str, path: PathBuf, buffer: Arc<Mutex<DeckBuffer>>, stop: Arc<AtomicBool>) {
    let mut decoder = match Decoder::open(ffmpeg, &path, 0.0) {
        Ok(d) => d,
        Err(e) => {
            if let Ok(mut b) = buffer.lock() {
                b.error = Some(format!("Could not start ffmpeg: {e}"));
                b.eof = true;
            }
            return;
        }
    };
    let cap = SAMPLE_RATE as usize * 2 * DECK_BUFFER_SECS;
    let mut total = 0usize;
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let len = buffer.lock().map(|b| b.data.len()).unwrap_or(cap);
        if len >= cap {
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        }
        match decoder.read_samples(SAMPLE_RATE as usize / 5) {
            Ok(chunk) if chunk.is_empty() => {
                if let Ok(mut b) = buffer.lock() {
                    b.eof = true;
                    if total == 0 {
                        b.error = Some(format!("No audio could be decoded from {}", path.display()));
                    }
                }
                return;
            }
            Ok(chunk) => {
                total += chunk.len();
                if let Ok(mut b) = buffer.lock() {
                    b.data.extend(chunk);
                }
            }
            Err(e) => {
                if let Ok(mut b) = buffer.lock() {
                    b.error = Some(format!("Decode error: {e}"));
                    b.eof = true;
                }
                return;
            }
        }
    }
}

/// A cart (jingle/ID/sweeper) playing from memory.
pub struct CartVoice {
    pub slot: usize,
    pub data: Arc<Vec<f32>>,
    pub pos: usize,
    pub gain: f32,
}

impl CartVoice {
    pub fn mix_into(&mut self, out: &mut [f32], gain: f32) -> bool {
        let n = out.len().min(self.data.len().saturating_sub(self.pos));
        let g = gain * self.gain;
        for i in 0..n {
            out[i] += self.data[self.pos + i] * g;
        }
        self.pos += n;
        self.pos < self.data.len()
    }

    pub fn remaining_secs(&self) -> f64 {
        (self.data.len().saturating_sub(self.pos)) as f64 / 2.0 / SAMPLE_RATE as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cart_voice_mixes_and_finishes() {
        let mut v = CartVoice {
            slot: 0,
            data: Arc::new(vec![0.5; 10]),
            pos: 0,
            gain: 1.0,
        };
        let mut out = vec![0.0; 8];
        assert!(v.mix_into(&mut out, 1.0));
        assert_eq!(out, vec![0.5; 8]);
        let mut out = vec![0.0; 8];
        assert!(!v.mix_into(&mut out, 1.0));
        assert_eq!(&out[..2], &[0.5, 0.5]);
        assert_eq!(&out[2..], &[0.0; 6]);
    }

    #[test]
    fn deck_fade_out_ends_deck() {
        let mut d = Deck::default();
        d.state = DeckState::Playing;
        {
            let mut b = d.buffer.lock().unwrap();
            b.data.extend(std::iter::repeat(0.5).take(48_000 * 2));
        }
        d.fade_out(0.1);
        let mut scratch = vec![];
        for _ in 0..20 {
            let mut out = vec![0.0; 960];
            d.mix_into(&mut out, 1.0, &mut scratch);
        }
        assert_eq!(d.state, DeckState::Ended);
    }
}
