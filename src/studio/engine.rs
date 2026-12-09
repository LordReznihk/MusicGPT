//! The real-time mixer: live inputs, decks, carts, processing, metering and the
//! program feed that every output encodes.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::Rng;
use serde::Serialize;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

use crate::studio::config::{
    AutomationConfig, CartSlot, DuckMode, InputChannelConfig, MonitorConfig,
};
use crate::studio::devices::{self, InputStream, OutputStream, TapReader};
use crate::studio::dsp::{
    db_to_gain, ChannelStrip, LoudnessMeter, MasterChain, MasterProcessing, Meter, MeterReading,
    SmoothGain, SAMPLE_RATE,
};
use crate::studio::ffmpeg;
use crate::studio::library::Track;
use crate::studio::playout::{CartVoice, Deck, DeckState, QueueItem};

pub const BLOCK_FRAMES: usize = 480; // 10 ms

/// Program audio handed to outputs: interleaved stereo s16 at 48 kHz.
pub type PcmBlock = Arc<Vec<i16>>;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub path: String,
    pub duration_secs: f64,
    /// Unix seconds when the track started.
    pub started_at: u64,
    /// "Artist - Title" as sent to stream servers.
    pub display: String,
    pub source: String,
}

pub enum Command {
    SetInputs(Vec<InputChannelConfig>),
    ReopenInputs,
    SetMaster(MasterProcessing, f32),
    SetDeckFaders([f32; 2]),
    SetCartFader(f32),
    SetAutomation(AutomationConfig),
    SetMonitor(MonitorConfig),
    SetFfmpeg(String),
    SetLibrary(Arc<Vec<Track>>),
    DeckLoad(usize, QueueItem),
    DeckPlay(usize),
    DeckPause(usize),
    DeckStop(usize),
    DeckFadeOut(usize),
    Enqueue(Vec<QueueItem>, bool),
    QueueRemove(Uuid),
    QueueMove(Uuid, usize),
    QueueClear,
    Next,
    SetAuto(bool),
    SetCarts(Vec<CartSlot>),
    CartReady(usize, String, Result<Arc<Vec<f32>>, String>),
    FireCart(usize),
    StopCarts,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct InputSnapshot {
    pub id: Uuid,
    pub name: String,
    pub device: String,
    pub on: bool,
    pub open: bool,
    pub error: Option<String>,
    pub meter: MeterReading,
    pub device_rate: u32,
    pub underruns: u64,
    pub overruns: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DeckSnapshot {
    pub state: DeckState,
    pub item: Option<QueueItem>,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub error: Option<String>,
    pub meter: MeterReading,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CartSnapshot {
    pub slot: usize,
    pub label: String,
    pub hotkey: String,
    pub loaded: bool,
    pub loading: bool,
    pub playing: bool,
    pub remaining_secs: f64,
    pub length_secs: f64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub time_ms: u64,
    pub running: bool,
    pub inputs: Vec<InputSnapshot>,
    pub decks: Vec<DeckSnapshot>,
    pub carts: Vec<CartSnapshot>,
    pub queue: Vec<QueueItem>,
    pub auto: bool,
    pub master: MeterReading,
    pub master_gain_reduction_db: f32,
    pub lufs_momentary: f32,
    pub lufs_short_term: f32,
    pub ducking: bool,
    pub on_air: bool,
    pub silence_secs: f32,
    pub silence_alarm: bool,
    pub monitor_device: String,
    pub monitor_error: Option<String>,
    pub now_playing: NowPlaying,
    pub late_blocks: u64,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            time_ms: 0,
            running: false,
            inputs: vec![],
            decks: vec![],
            carts: vec![],
            queue: vec![],
            auto: false,
            master: MeterReading::default(),
            master_gain_reduction_db: 0.0,
            lufs_momentary: -120.0,
            lufs_short_term: -120.0,
            ducking: false,
            on_air: false,
            silence_secs: 0.0,
            silence_alarm: false,
            monitor_device: String::new(),
            monitor_error: None,
            now_playing: NowPlaying::default(),
            late_blocks: 0,
        }
    }
}

#[derive(Clone)]
pub struct EngineHandle {
    pub cmd: Sender<Command>,
    pub snapshot: Arc<Mutex<Snapshot>>,
    pub pcm: broadcast::Sender<PcmBlock>,
    pub now_playing: watch::Receiver<NowPlaying>,
}

impl EngineHandle {
    pub fn send(&self, c: Command) {
        let _ = self.cmd.send(c);
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

struct InputChannel {
    cfg: InputChannelConfig,
    stream: Option<InputStream>,
    reader: Option<TapReader>,
    error: Option<String>,
    strip: ChannelStrip,
    meter: Meter,
    fader: SmoothGain,
    last_voice: Option<Instant>,
}

impl InputChannel {
    fn new(cfg: InputChannelConfig) -> Self {
        let strip = ChannelStrip::new(cfg.processing.clone());
        let mut ch = Self {
            cfg,
            stream: None,
            reader: None,
            error: None,
            strip,
            meter: Meter::default(),
            fader: SmoothGain::new(0.0),
            last_voice: None,
        };
        ch.open();
        ch
    }

    fn open(&mut self) {
        self.stream = None;
        self.reader = None;
        self.error = None;
        if self.cfg.device.is_empty() {
            return;
        }
        match devices::open_input(&self.cfg.device, self.cfg.mode.clone()) {
            Ok(s) => {
                self.reader = Some(TapReader::new(s.device_rate));
                self.stream = Some(s);
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
}

struct CartState {
    slot: CartSlot,
    data: Option<Arc<Vec<f32>>>,
    loading: bool,
    error: Option<String>,
}

pub struct Engine {
    rx: Receiver<Command>,
    tx: Sender<Command>,
    snapshot: Arc<Mutex<Snapshot>>,
    pcm: broadcast::Sender<PcmBlock>,
    now_playing_tx: watch::Sender<NowPlaying>,
    ffmpeg: String,

    inputs: Vec<InputChannel>,
    decks: [Deck; 2],
    deck_meters: [Meter; 2],
    deck_faders: [f32; 2],
    cart_fader: f32,
    carts: Vec<CartState>,
    voices: Vec<CartVoice>,
    queue: VecDeque<QueueItem>,
    auto: bool,
    automation: AutomationConfig,
    library: Arc<Vec<Track>>,
    master_chain: MasterChain,
    master_fader: f32,
    master_meter: Meter,
    loudness: LoudnessMeter,
    duck: SmoothGain,
    ducking: bool,
    on_air: bool,
    silence_frames: u64,
    silence_handled: bool,
    monitor_cfg: MonitorConfig,
    monitor: Option<OutputStream>,
    monitor_error: Option<String>,
    now_playing: NowPlaying,
    active_deck: Option<usize>,
    late_blocks: u64,
    scratch: Vec<f32>,
    scratch2: Vec<f32>,
}

impl Engine {
    pub fn spawn(ffmpeg_path: String) -> EngineHandle {
        let (tx, rx) = std::sync::mpsc::channel();
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let (pcm, _) = broadcast::channel(400); // 4 s of 10 ms blocks
        let (np_tx, np_rx) = watch::channel(NowPlaying::default());
        let handle = EngineHandle {
            cmd: tx.clone(),
            snapshot: snapshot.clone(),
            pcm: pcm.clone(),
            now_playing: np_rx,
        };
        // cpal streams are not Send, so the engine (which owns the device
        // streams) is built on the mixer thread and never leaves it.
        let build = move || Engine {
            rx,
            tx,
            snapshot,
            pcm,
            now_playing_tx: np_tx,
            ffmpeg: ffmpeg_path,
            inputs: vec![],
            decks: [Deck::default(), Deck::default()],
            deck_meters: [Meter::default(), Meter::default()],
            deck_faders: [1.0, 1.0],
            cart_fader: 1.0,
            carts: vec![],
            voices: vec![],
            queue: VecDeque::new(),
            auto: false,
            automation: AutomationConfig::default(),
            library: Arc::new(vec![]),
            master_chain: MasterChain::new(MasterProcessing::default()),
            master_fader: 1.0,
            master_meter: Meter::default(),
            loudness: LoudnessMeter::default(),
            duck: SmoothGain::new(1.0),
            ducking: false,
            on_air: false,
            silence_frames: 0,
            silence_handled: false,
            monitor_cfg: MonitorConfig::default(),
            monitor: None,
            monitor_error: None,
            now_playing: NowPlaying::default(),
            active_deck: None,
            late_blocks: 0,
            scratch: Vec::with_capacity(BLOCK_FRAMES * 2),
            scratch2: Vec::with_capacity(BLOCK_FRAMES * 2),
        };
        std::thread::Builder::new()
            .name("studio-mixer".into())
            .spawn(move || build().run())
            .expect("could not start the mixer thread");
        handle
    }

    fn run(mut self) {
        let block = Duration::from_micros(BLOCK_FRAMES as u64 * 1_000_000 / SAMPLE_RATE as u64);
        let mut next = Instant::now();
        let mut n: u64 = 0;
        let mut program = vec![0f32; BLOCK_FRAMES * 2];
        let mut cue = vec![0f32; BLOCK_FRAMES * 2];
        loop {
            loop {
                match self.rx.try_recv() {
                    Ok(c) => self.handle(c),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                }
            }
            self.render(&mut program, &mut cue);
            n += 1;
            if n % 5 == 0 {
                self.publish();
            }
            next += block;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else if now - next > Duration::from_millis(200) {
                // fell far behind (machine asleep, debugger...): resync the clock
                self.late_blocks += 1;
                next = now;
            }
        }
    }

    fn handle(&mut self, c: Command) {
        match c {
            Command::SetInputs(cfgs) => self.set_inputs(cfgs),
            Command::ReopenInputs => {
                for ch in &mut self.inputs {
                    ch.open();
                }
            }
            Command::SetMaster(p, fader_db) => {
                self.master_chain.update(p);
                self.master_fader = db_to_gain(fader_db);
            }
            Command::SetDeckFaders(f) => self.deck_faders = [db_to_gain(f[0]), db_to_gain(f[1])],
            Command::SetCartFader(f) => self.cart_fader = db_to_gain(f),
            Command::SetAutomation(a) => self.automation = a,
            Command::SetMonitor(m) => self.set_monitor(m),
            Command::SetFfmpeg(p) => self.ffmpeg = p,
            Command::SetLibrary(l) => self.library = l,
            Command::DeckLoad(d, item) => {
                if d < 2 {
                    self.decks[d].load(&self.ffmpeg, item);
                }
            }
            Command::DeckPlay(d) => {
                if d < 2 {
                    self.start_deck(d);
                }
            }
            Command::DeckPause(d) => {
                if d < 2 {
                    self.decks[d].pause();
                }
            }
            Command::DeckStop(d) => {
                if d < 2 {
                    self.decks[d].unload();
                }
            }
            Command::DeckFadeOut(d) => {
                if d < 2 {
                    let secs = self.automation.crossfade_secs.max(0.5);
                    self.decks[d].fade_out(secs);
                }
            }
            Command::Enqueue(items, front) => {
                if front {
                    for i in items.into_iter().rev() {
                        self.queue.push_front(i);
                    }
                } else {
                    self.queue.extend(items);
                }
            }
            Command::QueueRemove(id) => self.queue.retain(|q| q.id != id),
            Command::QueueMove(id, to) => {
                if let Some(pos) = self.queue.iter().position(|q| q.id == id) {
                    if let Some(item) = self.queue.remove(pos) {
                        let to = to.min(self.queue.len());
                        self.queue.insert(to, item);
                    }
                }
            }
            Command::QueueClear => self.queue.clear(),
            Command::Next => self.next(1.0),
            Command::SetAuto(a) => self.auto = a,
            Command::SetCarts(slots) => self.set_carts(slots),
            Command::CartReady(slot, path, res) => {
                if let Some(c) = self.carts.get_mut(slot) {
                    if c.slot.path == path {
                        c.loading = false;
                        match res {
                            Ok(d) => {
                                c.data = Some(d);
                                c.error = None;
                            }
                            Err(e) => {
                                c.data = None;
                                c.error = Some(e);
                            }
                        }
                    }
                }
            }
            Command::FireCart(slot) => {
                if let Some(c) = self.carts.get(slot) {
                    if let Some(d) = &c.data {
                        // re-firing a playing cart restarts it
                        self.voices.retain(|v| v.slot != slot);
                        self.voices.push(CartVoice {
                            slot,
                            data: d.clone(),
                            pos: 0,
                            gain: db_to_gain(c.slot.gain_db),
                        });
                    }
                }
            }
            Command::StopCarts => self.voices.clear(),
        }
    }

    fn set_inputs(&mut self, cfgs: Vec<InputChannelConfig>) {
        let mut old: HashMap<Uuid, InputChannel> =
            self.inputs.drain(..).map(|c| (c.cfg.id, c)).collect();
        for cfg in cfgs {
            match old.remove(&cfg.id) {
                Some(mut ch) => {
                    let reopen = ch.cfg.device != cfg.device || ch.cfg.mode != cfg.mode;
                    if ch.cfg.processing != cfg.processing {
                        ch.strip.update(cfg.processing.clone());
                    }
                    ch.cfg = cfg;
                    if reopen {
                        ch.open();
                    }
                    self.inputs.push(ch);
                }
                None => self.inputs.push(InputChannel::new(cfg)),
            }
        }
        // dropped channels close their device streams here
    }

    fn set_monitor(&mut self, m: MonitorConfig) {
        if m.device != self.monitor_cfg.device || self.monitor.is_none() {
            self.monitor = None;
            self.monitor_error = None;
            if !m.device.is_empty() {
                match devices::open_output(&m.device) {
                    Ok(o) => self.monitor = Some(o),
                    Err(e) => self.monitor_error = Some(e.to_string()),
                }
            }
        }
        self.monitor_cfg = m;
    }

    fn set_carts(&mut self, slots: Vec<CartSlot>) {
        let mut new = vec![];
        for (i, slot) in slots.into_iter().enumerate() {
            let prev = self.carts.get(i);
            let same = prev.map(|p| p.slot.path == slot.path).unwrap_or(false);
            if same {
                let p = prev.unwrap();
                new.push(CartState {
                    slot,
                    data: p.data.clone(),
                    loading: p.loading,
                    error: p.error.clone(),
                });
                continue;
            }
            let loading = !slot.path.is_empty();
            if loading {
                let tx = self.tx.clone();
                let ffmpeg = self.ffmpeg.clone();
                let path = slot.path.clone();
                std::thread::spawn(move || {
                    // carts are short; cap at 5 minutes of audio in memory
                    let res = ffmpeg::decode_all(&ffmpeg, &PathBuf::from(&path), 300.0)
                        .map(Arc::new)
                        .map_err(|e| e.to_string())
                        .and_then(|d| {
                            if d.is_empty() {
                                Err("No audio could be decoded from this file".to_string())
                            } else {
                                Ok(d)
                            }
                        });
                    let _ = tx.send(Command::CartReady(i, path, res));
                });
            }
            new.push(CartState {
                slot,
                data: None,
                loading,
                error: None,
            });
        }
        self.carts = new;
    }

    fn free_deck(&self) -> usize {
        match self.active_deck {
            Some(a) => 1 - a,
            None => {
                if self.decks[0].state == DeckState::Playing {
                    1
                } else {
                    0
                }
            }
        }
    }

    fn pop_next(&mut self) -> Option<QueueItem> {
        if let Some(item) = self.queue.pop_front() {
            if self.automation.loop_playlist {
                self.queue.push_back(QueueItem::new(item.track.clone()));
            }
            return Some(item);
        }
        if self.automation.random_top_up && !self.library.is_empty() {
            let i = rand::thread_rng().gen_range(0..self.library.len());
            return Some(QueueItem::new(self.library[i].clone()));
        }
        None
    }

    fn start_deck(&mut self, d: usize) {
        let deck = &mut self.decks[d];
        if !matches!(deck.state, DeckState::Loaded | DeckState::Paused) {
            return;
        }
        let resumed = deck.state == DeckState::Paused;
        deck.play();
        self.active_deck = Some(d);
        if !resumed {
            if let Some(item) = &deck.item {
                let t = &item.track;
                self.now_playing = NowPlaying {
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album.clone(),
                    path: t.path.clone(),
                    duration_secs: t.duration_secs,
                    started_at: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                    display: t.display(),
                    source: t.source.clone(),
                };
                let _ = self.now_playing_tx.send(self.now_playing.clone());
            }
        }
    }

    /// Fades out whatever plays and starts the next track (manual "Next" or automation).
    fn next(&mut self, fade_secs: f32) {
        let target = self.free_deck();
        let preloaded = self.decks[target].state == DeckState::Loaded;
        if !preloaded {
            match self.pop_next() {
                Some(item) => self.decks[target].load(&self.ffmpeg, item),
                None => return,
            }
        }
        if let Some(a) = self.active_deck {
            if a != target && self.decks[a].state == DeckState::Playing {
                self.decks[a].fade_out(fade_secs);
                self.decks[a].segued = true;
            }
        }
        self.start_deck(target);
    }

    fn automation_tick(&mut self) {
        if !self.auto {
            return;
        }
        let xfade = self.automation.crossfade_secs.max(0.0) as f64;
        let any_playing = self.decks.iter().any(|d| d.state == DeckState::Playing);
        if !any_playing {
            self.next(0.05);
            return;
        }
        let Some(a) = self.active_deck else { return };
        let other = 1 - a;
        let (remaining, ended, segued) = {
            let d = &self.decks[a];
            (d.remaining_secs(), d.state == DeckState::Ended, d.segued)
        };
        if segued {
            return;
        }
        // preload the next track a few seconds before the segue so it starts cleanly
        if let Some(rem) = remaining {
            if rem <= xfade + 5.0
                && matches!(self.decks[other].state, DeckState::Empty | DeckState::Ended)
            {
                if let Some(item) = self.pop_next() {
                    self.decks[other].load(&self.ffmpeg, item);
                }
            }
        }
        let due = ended || remaining.map(|r| r <= xfade).unwrap_or(false);
        if due {
            self.decks[a].segued = true;
            if self.decks[other].state == DeckState::Loaded {
                let fade = remaining.unwrap_or(0.0).max(0.05) as f32;
                self.decks[a].fade_out(fade);
                self.start_deck(other);
            } else if let Some(item) = self.pop_next() {
                self.decks[other].load(&self.ffmpeg, item);
                let fade = remaining.unwrap_or(0.0).max(0.05) as f32;
                self.decks[a].fade_out(fade);
                self.start_deck(other);
            }
        }
    }

    fn render(&mut self, program: &mut [f32], cue: &mut [f32]) {
        program.iter_mut().for_each(|s| *s = 0.0);
        cue.iter_mut().for_each(|s| *s = 0.0);
        let frames = BLOCK_FRAMES;
        let max_step = 1.0 / (0.02 * SAMPLE_RATE as f32); // 20 ms fader ramps

        // ---- live inputs
        let mut duck_request = false;
        let mut on_air = false;
        let voice_thr = db_to_gain(self.automation.duck_threshold_db);
        for ch in &mut self.inputs {
            self.scratch.clear();
            match (&ch.stream, &mut ch.reader) {
                (Some(s), Some(r)) => r.read(&s.tap, frames, &mut self.scratch),
                _ => self.scratch.resize(frames * 2, 0.0),
            }
            let g = db_to_gain(ch.cfg.gain_db);
            if g != 1.0 {
                self.scratch.iter_mut().for_each(|s| *s *= g);
            }
            ch.strip.process(&mut self.scratch);
            ch.meter.feed(&self.scratch);
            let target = if ch.cfg.on { db_to_gain(ch.cfg.fader_db) } else { 0.0 };
            if ch.cfg.cue {
                for (c, s) in cue.iter_mut().zip(self.scratch.iter()) {
                    *c += *s;
                }
            }
            ch.fader.apply(&mut self.scratch, target, max_step);
            for (p, s) in program.iter_mut().zip(self.scratch.iter()) {
                *p += *s;
            }
            if ch.cfg.on {
                on_air = true;
                match ch.cfg.duck {
                    DuckMode::Off => {}
                    DuckMode::WhileOn => duck_request = true,
                    DuckMode::VoiceActivated => {
                        let peak = self
                            .scratch
                            .iter()
                            .fold(0f32, |a, b| a.max(b.abs()));
                        if peak > voice_thr {
                            ch.last_voice = Some(Instant::now());
                        }
                        if ch
                            .last_voice
                            .map(|t| t.elapsed() < Duration::from_millis(400))
                            .unwrap_or(false)
                        {
                            duck_request = true;
                        }
                    }
                }
            }
        }
        self.on_air = on_air;
        self.ducking = duck_request;

        // ---- music decks (ducked under live mics)
        self.automation_tick();
        self.scratch2.clear();
        self.scratch2.resize(frames * 2, 0.0);
        for d in 0..2 {
            self.scratch.clear();
            self.scratch.resize(frames * 2, 0.0);
            let mut tmp = std::mem::take(&mut self.scratch);
            let mut dec_scratch = Vec::new();
            self.decks[d].mix_into(&mut tmp, self.deck_faders[d], &mut dec_scratch);
            self.deck_meters[d].feed(&tmp);
            for (m, s) in self.scratch2.iter_mut().zip(tmp.iter()) {
                *m += *s;
            }
            self.scratch = tmp;
        }
        let duck_target = if duck_request {
            db_to_gain(self.automation.duck_db.min(0.0))
        } else {
            1.0
        };
        let duck_step = if duck_request {
            1.0 / (0.15 * SAMPLE_RATE as f32)
        } else {
            1.0 / (0.6 * SAMPLE_RATE as f32)
        };
        self.duck.apply(&mut self.scratch2, duck_target, duck_step);
        for (p, s) in program.iter_mut().zip(self.scratch2.iter()) {
            *p += *s;
        }

        // ---- carts (not ducked: IDs and sweepers should stay on top)
        let cart_gain = self.cart_fader;
        self.voices.retain_mut(|v| v.mix_into(program, cart_gain));

        // ---- master
        self.master_chain.process(program);
        let mf = self.master_fader;
        if mf != 1.0 {
            program.iter_mut().for_each(|s| *s *= mf);
        }
        self.master_meter.feed(program);
        self.loudness.feed(program);

        // ---- silence detection
        let peak = program.iter().fold(0f32, |a, b| a.max(b.abs()));
        if peak < db_to_gain(self.automation.silence_threshold_db) {
            self.silence_frames += frames as u64;
        } else {
            self.silence_frames = 0;
            self.silence_handled = false;
        }
        let silence_secs = self.silence_frames as f32 / SAMPLE_RATE as f32;
        if self.automation.silence_skip
            && self.automation.silence_alarm_secs > 0.0
            && silence_secs >= self.automation.silence_alarm_secs
            && !self.silence_handled
            && self.auto
        {
            self.silence_handled = true;
            self.next(0.05);
        }

        // ---- headphones / monitor
        if let Some(m) = &self.monitor {
            let lvl = db_to_gain(self.monitor_cfg.level_db);
            let src: &[f32] = if self.monitor_cfg.source == "cue" { cue } else { program };
            if let Ok(mut b) = m.buffer.lock() {
                b.extend(src.iter().map(|s| s * lvl));
            }
        }

        // ---- program feed for every output
        if self.pcm.receiver_count() > 0 {
            let pcm: Vec<i16> = program
                .iter()
                .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
                .collect();
            let _ = self.pcm.send(Arc::new(pcm));
        }
    }

    fn publish(&mut self) {
        let silence_secs = self.silence_frames as f32 / SAMPLE_RATE as f32;
        let snap = Snapshot {
            time_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            running: true,
            inputs: self
                .inputs
                .iter_mut()
                .map(|ch| {
                    let (rate, overruns, err) = match &ch.stream {
                        Some(s) => {
                            let t = s.tap.lock();
                            match t {
                                Ok(t) => (s.device_rate, t.overruns, t.error.clone()),
                                Err(_) => (s.device_rate, 0, None),
                            }
                        }
                        None => (0, 0, None),
                    };
                    InputSnapshot {
                        id: ch.cfg.id,
                        name: ch.cfg.name.clone(),
                        device: ch.cfg.device.clone(),
                        on: ch.cfg.on,
                        open: ch.stream.is_some(),
                        error: ch.error.clone().or(err),
                        meter: ch.meter.take(),
                        device_rate: rate,
                        underruns: ch.reader.as_ref().map(|r| r.underruns).unwrap_or(0),
                        overruns,
                    }
                })
                .collect(),
            decks: (0..2)
                .map(|i| {
                    let d = &self.decks[i];
                    DeckSnapshot {
                        state: d.state,
                        item: d.item.clone(),
                        position_secs: d.position_secs(),
                        duration_secs: d.duration_secs(),
                        error: d.error(),
                        meter: self.deck_meters[i].take(),
                    }
                })
                .collect(),
            carts: self
                .carts
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let voice = self.voices.iter().find(|v| v.slot == i);
                    CartSnapshot {
                        slot: i,
                        label: c.slot.label.clone(),
                        hotkey: c.slot.hotkey.clone(),
                        loaded: c.data.is_some(),
                        loading: c.loading,
                        playing: voice.is_some(),
                        remaining_secs: voice.map(|v| v.remaining_secs()).unwrap_or(0.0),
                        length_secs: c
                            .data
                            .as_ref()
                            .map(|d| d.len() as f64 / 2.0 / SAMPLE_RATE as f64)
                            .unwrap_or(0.0),
                        error: c.error.clone(),
                    }
                })
                .collect(),
            queue: self.queue.iter().cloned().collect(),
            auto: self.auto,
            master: self.master_meter.take(),
            master_gain_reduction_db: self.master_chain.last_gain_reduction_db,
            lufs_momentary: self.loudness.momentary(),
            lufs_short_term: self.loudness.short_term(),
            ducking: self.ducking,
            on_air: self.on_air,
            silence_secs,
            silence_alarm: self.automation.silence_alarm_secs > 0.0
                && silence_secs >= self.automation.silence_alarm_secs,
            monitor_device: self.monitor_cfg.device.clone(),
            monitor_error: self.monitor_error.clone(),
            now_playing: self.now_playing.clone(),
            late_blocks: self.late_blocks,
        };
        if let Ok(mut s) = self.snapshot.lock() {
            *s = snap;
        }
    }
}
