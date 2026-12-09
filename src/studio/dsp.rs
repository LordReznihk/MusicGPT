//! Audio processing building blocks for the studio engine.
//!
//! Everything here runs on the real-time mixer thread, so nothing allocates
//! after construction.

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;

pub fn db_to_gain(db: f32) -> f32 {
    if db <= -96.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 1e-6 {
        -120.0
    } else {
        20.0 * gain.log10()
    }
}

/// One-pole smoothing coefficient for a time constant in milliseconds.
pub fn time_coef(ms: f32, sample_rate: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * sample_rate)).exp()
    }
}

/// Direct form I biquad, one instance per audio channel.
#[derive(Clone, Copy, Debug, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    pub fn new(b: [f64; 3], a: [f64; 3]) -> Self {
        let a0 = a[0];
        Self {
            b0: (b[0] / a0) as f32,
            b1: (b[1] / a0) as f32,
            b2: (b[2] / a0) as f32,
            a1: (a[1] / a0) as f32,
            a2: (a[2] / a0) as f32,
            ..Default::default()
        }
    }

    pub fn passthrough() -> Self {
        Self::new([1.0, 0.0, 0.0], [1.0, 0.0, 0.0])
    }

    /// RBJ audio EQ cookbook: high-pass.
    pub fn highpass(freq: f32, q: f32, sr: f32) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * freq as f64 / sr as f64;
        let alpha = w0.sin() / (2.0 * q as f64);
        let cos = w0.cos();
        Self::new(
            [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        )
    }

    /// RBJ audio EQ cookbook: peaking EQ.
    pub fn peaking(freq: f32, q: f32, gain_db: f32, sr: f32) -> Self {
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * freq as f64 / sr as f64;
        let alpha = w0.sin() / (2.0 * q as f64);
        let cos = w0.cos();
        Self::new(
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        )
    }

    /// RBJ audio EQ cookbook: low shelf (shelf slope S = 1).
    pub fn low_shelf(freq: f32, gain_db: f32, sr: f32) -> Self {
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * freq as f64 / sr as f64;
        let cos = w0.cos();
        let alpha = w0.sin() / 2.0 * 2f64.sqrt();
        let sa = 2.0 * a.sqrt() * alpha;
        Self::new(
            [
                a * ((a + 1.0) - (a - 1.0) * cos + sa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - sa),
            ],
            [
                (a + 1.0) + (a - 1.0) * cos + sa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - sa,
            ],
        )
    }

    /// RBJ audio EQ cookbook: high shelf (shelf slope S = 1).
    pub fn high_shelf(freq: f32, gain_db: f32, sr: f32) -> Self {
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * freq as f64 / sr as f64;
        let cos = w0.cos();
        let alpha = w0.sin() / 2.0 * 2f64.sqrt();
        let sa = 2.0 * a.sqrt() * alpha;
        Self::new(
            [
                a * ((a + 1.0) + (a - 1.0) * cos + sa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - sa),
            ],
            [
                (a + 1.0) - (a - 1.0) * cos + sa,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - sa,
            ],
        )
    }

    /// Keeps the filter state, swaps the coefficients (for live EQ changes).
    pub fn set_coefs_from(&mut self, other: &Biquad) {
        self.b0 = other.b0;
        self.b1 = other.b1;
        self.b2 = other.b2;
        self.a1 = other.a1;
        self.a2 = other.a2;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        // flush denormals
        self.y1 = if y.abs() < 1e-20 { 0.0 } else { y };
        self.y1
    }
}

/// Settings for the per-channel voice processing chain.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ChannelProcessing {
    pub highpass_enabled: bool,
    pub highpass_hz: f32,
    pub gate_enabled: bool,
    pub gate_threshold_db: f32,
    pub comp_enabled: bool,
    pub comp_threshold_db: f32,
    pub comp_ratio: f32,
    pub comp_makeup_db: f32,
    pub eq_enabled: bool,
    pub eq_low_db: f32,
    pub eq_mid_db: f32,
    pub eq_high_db: f32,
}

impl Default for ChannelProcessing {
    fn default() -> Self {
        Self {
            highpass_enabled: false,
            highpass_hz: 80.0,
            gate_enabled: false,
            gate_threshold_db: -50.0,
            comp_enabled: false,
            comp_threshold_db: -18.0,
            comp_ratio: 3.0,
            comp_makeup_db: 3.0,
            eq_enabled: false,
            eq_low_db: 0.0,
            eq_mid_db: 0.0,
            eq_high_db: 0.0,
        }
    }
}

impl ChannelProcessing {
    /// Sensible starting point for a spoken-word microphone.
    pub fn voice_preset() -> Self {
        Self {
            highpass_enabled: true,
            highpass_hz: 80.0,
            gate_enabled: true,
            gate_threshold_db: -50.0,
            comp_enabled: true,
            comp_threshold_db: -20.0,
            comp_ratio: 3.0,
            comp_makeup_db: 4.0,
            eq_enabled: false,
            eq_low_db: 0.0,
            eq_mid_db: 0.0,
            eq_high_db: 0.0,
        }
    }
}

/// Stereo processing chain: high-pass, 3-band EQ, noise gate, compressor.
pub struct ChannelStrip {
    settings: ChannelProcessing,
    hp: [Biquad; 2],
    low: [Biquad; 2],
    mid: [Biquad; 2],
    high: [Biquad; 2],
    gate_env: f32,
    gate_gain: f32,
    comp_env: f32,
    sr: f32,
}

impl ChannelStrip {
    pub fn new(settings: ChannelProcessing) -> Self {
        let mut s = Self {
            settings: settings.clone(),
            hp: [Biquad::passthrough(); 2],
            low: [Biquad::passthrough(); 2],
            mid: [Biquad::passthrough(); 2],
            high: [Biquad::passthrough(); 2],
            gate_env: 0.0,
            gate_gain: 1.0,
            comp_env: 0.0,
            sr: SAMPLE_RATE as f32,
        };
        s.update(settings);
        s
    }

    pub fn update(&mut self, settings: ChannelProcessing) {
        let sr = self.sr;
        let hp = Biquad::highpass(settings.highpass_hz.clamp(20.0, 400.0), 0.707, sr);
        let low = Biquad::low_shelf(120.0, settings.eq_low_db.clamp(-15.0, 15.0), sr);
        let mid = Biquad::peaking(1500.0, 0.9, settings.eq_mid_db.clamp(-15.0, 15.0), sr);
        let high = Biquad::high_shelf(6000.0, settings.eq_high_db.clamp(-15.0, 15.0), sr);
        for c in 0..2 {
            self.hp[c].set_coefs_from(&hp);
            self.low[c].set_coefs_from(&low);
            self.mid[c].set_coefs_from(&mid);
            self.high[c].set_coefs_from(&high);
        }
        self.settings = settings;
    }

    /// Processes interleaved stereo in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        let s = &self.settings;
        let gate_thr = db_to_gain(s.gate_threshold_db);
        let env_att = time_coef(1.0, self.sr);
        let env_rel = time_coef(80.0, self.sr);
        let gate_open = time_coef(2.0, self.sr);
        let gate_close = time_coef(150.0, self.sr);
        let comp_att = time_coef(5.0, self.sr);
        let comp_rel = time_coef(120.0, self.sr);
        let makeup = db_to_gain(s.comp_makeup_db);
        let ratio = s.comp_ratio.max(1.0);
        for frame in buf.chunks_exact_mut(2) {
            let mut l = frame[0];
            let mut r = frame[1];
            if s.highpass_enabled {
                l = self.hp[0].process(l);
                r = self.hp[1].process(r);
            }
            if s.eq_enabled {
                l = self.high[0].process(self.mid[0].process(self.low[0].process(l)));
                r = self.high[1].process(self.mid[1].process(self.low[1].process(r)));
            }
            let peak = l.abs().max(r.abs());
            if s.gate_enabled {
                let c = if peak > self.gate_env { env_att } else { env_rel };
                self.gate_env = peak + c * (self.gate_env - peak);
                let target = if self.gate_env > gate_thr { 1.0 } else { 0.0 };
                let c = if target > self.gate_gain { gate_open } else { gate_close };
                self.gate_gain = target + c * (self.gate_gain - target);
                l *= self.gate_gain;
                r *= self.gate_gain;
            }
            if s.comp_enabled {
                let level = l.abs().max(r.abs());
                let c = if level > self.comp_env { comp_att } else { comp_rel };
                self.comp_env = level + c * (self.comp_env - level);
                let env_db = gain_to_db(self.comp_env);
                let over = env_db - s.comp_threshold_db;
                let gr_db = if over > 0.0 { over - over / ratio } else { 0.0 };
                let g = db_to_gain(-gr_db) * makeup;
                l *= g;
                r *= g;
            }
            frame[0] = l;
            frame[1] = r;
        }
    }
}

/// Master bus processing: a broadband compressor followed by a peak limiter.
///
/// The limiter is a sample-peak limiter with a short look-ahead. It is not a
/// true-peak (inter-sample) limiter, so leave a little headroom under 0 dBFS.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MasterProcessing {
    pub comp_enabled: bool,
    pub comp_threshold_db: f32,
    pub comp_ratio: f32,
    pub comp_makeup_db: f32,
    pub limiter_enabled: bool,
    pub limiter_ceiling_db: f32,
}

impl Default for MasterProcessing {
    fn default() -> Self {
        Self {
            comp_enabled: true,
            comp_threshold_db: -16.0,
            comp_ratio: 2.0,
            comp_makeup_db: 2.0,
            limiter_enabled: true,
            limiter_ceiling_db: -1.0,
        }
    }
}

const LOOKAHEAD: usize = 96; // 2 ms at 48 kHz

pub struct MasterChain {
    settings: MasterProcessing,
    comp_env: f32,
    lim_gain: f32,
    delay: Vec<f32>,
    delay_pos: usize,
    window_peak: Vec<f32>,
    pub last_gain_reduction_db: f32,
}

impl MasterChain {
    pub fn new(settings: MasterProcessing) -> Self {
        Self {
            settings,
            comp_env: 0.0,
            lim_gain: 1.0,
            delay: vec![0.0; LOOKAHEAD * 2],
            delay_pos: 0,
            window_peak: vec![0.0; LOOKAHEAD],
            last_gain_reduction_db: 0.0,
        }
    }

    pub fn update(&mut self, settings: MasterProcessing) {
        self.settings = settings;
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        let s = self.settings.clone();
        let sr = SAMPLE_RATE as f32;
        let comp_att = time_coef(10.0, sr);
        let comp_rel = time_coef(250.0, sr);
        let makeup = db_to_gain(s.comp_makeup_db);
        let ratio = s.comp_ratio.max(1.0);
        let ceiling = db_to_gain(s.limiter_ceiling_db.min(0.0));
        let lim_rel = time_coef(80.0, sr);
        let mut max_gr: f32 = 0.0;
        for frame in buf.chunks_exact_mut(2) {
            let mut l = frame[0];
            let mut r = frame[1];
            if s.comp_enabled {
                let level = l.abs().max(r.abs());
                let c = if level > self.comp_env { comp_att } else { comp_rel };
                self.comp_env = level + c * (self.comp_env - level);
                let over = gain_to_db(self.comp_env) - s.comp_threshold_db;
                let gr = if over > 0.0 { over - over / ratio } else { 0.0 };
                max_gr = max_gr.max(gr);
                let g = db_to_gain(-gr) * makeup;
                l *= g;
                r *= g;
            }
            if s.limiter_enabled {
                // write the incoming frame into the look-ahead delay line
                let pos = self.delay_pos;
                self.delay[pos * 2] = l;
                self.delay[pos * 2 + 1] = r;
                self.window_peak[pos] = l.abs().max(r.abs());
                self.delay_pos = (pos + 1) % LOOKAHEAD;
                let peak = self.window_peak.iter().cloned().fold(0.0f32, f32::max);
                let target = if peak > ceiling { ceiling / peak } else { 1.0 };
                if target < self.lim_gain {
                    self.lim_gain = target; // instant attack: the delay gives it look-ahead
                } else {
                    self.lim_gain = target + lim_rel * (self.lim_gain - target);
                }
                let out_pos = self.delay_pos; // oldest sample
                l = self.delay[out_pos * 2] * self.lim_gain;
                r = self.delay[out_pos * 2 + 1] * self.lim_gain;
                // hard safety clip at the ceiling
                l = l.clamp(-ceiling, ceiling);
                r = r.clamp(-ceiling, ceiling);
                max_gr = max_gr.max(-gain_to_db(self.lim_gain));
            }
            frame[0] = l;
            frame[1] = r;
        }
        self.last_gain_reduction_db = max_gr;
    }
}

/// Peak and RMS meter with peak hold, read by the UI.
#[derive(Clone, Copy, Debug, Default)]
pub struct Meter {
    pub peak_l: f32,
    pub peak_r: f32,
    sum_sq_l: f64,
    sum_sq_r: f64,
    n: usize,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct MeterReading {
    pub peak_l_db: f32,
    pub peak_r_db: f32,
    pub rms_l_db: f32,
    pub rms_r_db: f32,
}

impl Meter {
    pub fn feed(&mut self, buf: &[f32]) {
        for f in buf.chunks_exact(2) {
            self.peak_l = self.peak_l.max(f[0].abs());
            self.peak_r = self.peak_r.max(f[1].abs());
            self.sum_sq_l += (f[0] * f[0]) as f64;
            self.sum_sq_r += (f[1] * f[1]) as f64;
            self.n += 1;
        }
    }

    pub fn take(&mut self) -> MeterReading {
        let n = self.n.max(1) as f64;
        let r = MeterReading {
            peak_l_db: gain_to_db(self.peak_l),
            peak_r_db: gain_to_db(self.peak_r),
            rms_l_db: gain_to_db((self.sum_sq_l / n).sqrt() as f32),
            rms_r_db: gain_to_db((self.sum_sq_r / n).sqrt() as f32),
        };
        *self = Self::default();
        r
    }

    pub fn current_peak(&self) -> f32 {
        self.peak_l.max(self.peak_r)
    }
}

/// Loudness meter following ITU-R BS.1770 (K-weighting, 48 kHz coefficients).
///
/// Reports momentary (400 ms) and short-term (3 s) loudness in LUFS.
pub struct LoudnessMeter {
    stage1: [Biquad; 2],
    stage2: [Biquad; 2],
    // mean square of 100 ms blocks (sum over both channels)
    blocks: Vec<f64>,
    block_acc: f64,
    block_n: usize,
}

const BLOCK_FRAMES: usize = (SAMPLE_RATE / 10) as usize; // 100 ms

impl Default for LoudnessMeter {
    fn default() -> Self {
        // BS.1770-4 table 1 and 2, 48 kHz.
        let s1 = Biquad::new(
            [1.53512485958697, -2.69169618940638, 1.19839281085285],
            [1.0, -1.69065929318241, 0.73248077421585],
        );
        let s2 = Biquad::new(
            [1.0, -2.0, 1.0],
            [1.0, -1.99004745483398, 0.99007225036621],
        );
        Self {
            stage1: [s1; 2],
            stage2: [s2; 2],
            blocks: Vec::with_capacity(64),
            block_acc: 0.0,
            block_n: 0,
        }
    }
}

impl LoudnessMeter {
    pub fn feed(&mut self, buf: &[f32]) {
        for f in buf.chunks_exact(2) {
            let l = self.stage2[0].process(self.stage1[0].process(f[0])) as f64;
            let r = self.stage2[1].process(self.stage1[1].process(f[1])) as f64;
            self.block_acc += l * l + r * r;
            self.block_n += 1;
            if self.block_n == BLOCK_FRAMES {
                if self.blocks.len() == 30 {
                    self.blocks.remove(0);
                }
                self.blocks.push(self.block_acc / BLOCK_FRAMES as f64);
                self.block_acc = 0.0;
                self.block_n = 0;
            }
        }
    }

    fn lufs_over(&self, n_blocks: usize) -> f32 {
        if self.blocks.len() < n_blocks.min(4) {
            return -120.0;
        }
        let take = n_blocks.min(self.blocks.len());
        let ms: f64 = self.blocks[self.blocks.len() - take..].iter().sum::<f64>() / take as f64;
        if ms <= 1e-12 {
            -120.0
        } else {
            (-0.691 + 10.0 * ms.log10()) as f32
        }
    }

    pub fn momentary(&self) -> f32 {
        self.lufs_over(4)
    }

    pub fn short_term(&self) -> f32 {
        self.lufs_over(30)
    }
}

/// Streaming linear resampler for interleaved stereo.
pub struct Resampler {
    ratio: f64, // input rate / output rate
    pos: f64,
    prev: [f32; 2],
}

impl Resampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        Self {
            ratio: input_rate as f64 / output_rate as f64,
            pos: 0.0,
            prev: [0.0; 2],
        }
    }

    pub fn is_identity(&self) -> bool {
        (self.ratio - 1.0).abs() < 1e-9
    }

    /// Number of input frames needed to produce `out_frames` output frames.
    pub fn input_frames_needed(&self, out_frames: usize) -> usize {
        ((self.pos + out_frames as f64 * self.ratio).floor() as usize).max(1)
    }

    /// Consumes interleaved input and appends `out_frames` frames to `out`.
    /// `input` must hold at least `input_frames_needed(out_frames)` frames.
    pub fn process(&mut self, input: &[f32], out_frames: usize, out: &mut Vec<f32>) -> usize {
        let in_frames = input.len() / 2;
        let mut consumed = 0usize;
        for _ in 0..out_frames {
            let idx = self.pos.floor() as usize;
            let frac = (self.pos - idx as f64) as f32;
            let (a, b) = if idx == 0 {
                (self.prev, frame(input, 0, in_frames))
            } else {
                (frame(input, idx - 1, in_frames), frame(input, idx, in_frames))
            };
            out.push(a[0] + (b[0] - a[0]) * frac);
            out.push(a[1] + (b[1] - a[1]) * frac);
            self.pos += self.ratio;
        }
        let whole = self.pos.floor() as usize;
        if whole > 0 {
            consumed = whole.min(in_frames);
            self.prev = frame(input, consumed - 1, in_frames);
            self.pos -= whole as f64;
        }
        consumed
    }
}

fn frame(input: &[f32], i: usize, n: usize) -> [f32; 2] {
    if n == 0 {
        return [0.0; 2];
    }
    let i = i.min(n - 1);
    [input[i * 2], input[i * 2 + 1]]
}

/// Smoothly moves a gain towards a target; used for faders, ducking and fades.
#[derive(Clone, Copy, Debug)]
pub struct SmoothGain {
    pub current: f32,
}

impl SmoothGain {
    pub fn new(v: f32) -> Self {
        Self { current: v }
    }

    /// Applies a linear ramp over the buffer from the current gain to `target`,
    /// limited to `max_step` change per frame.
    pub fn apply(&mut self, buf: &mut [f32], target: f32, max_step: f32) {
        for f in buf.chunks_exact_mut(2) {
            let d = target - self.current;
            if d.abs() <= max_step {
                self.current = target;
            } else {
                self.current += max_step * d.signum();
            }
            f[0] *= self.current;
            f[1] *= self.current;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amp: f32, frames: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = amp * (2.0 * std::f32::consts::PI * freq * i as f32 / SAMPLE_RATE as f32).sin();
            v.push(s);
            v.push(s);
        }
        v
    }

    #[test]
    fn db_roundtrip() {
        assert!((gain_to_db(db_to_gain(-6.0)) + 6.0).abs() < 1e-4);
        assert_eq!(db_to_gain(-120.0), 0.0);
    }

    #[test]
    fn loudness_of_full_scale_1k_sine_is_about_minus_3() {
        // BS.1770: a 0 dBFS 997 Hz sine on both channels reads about +0 LUFS per
        // channel summed; a single channel reads -3.01 LUFS. Two channels → ~0.
        let mut m = LoudnessMeter::default();
        let buf = sine(997.0, 1.0, SAMPLE_RATE as usize * 3);
        m.feed(&buf);
        let st = m.short_term();
        assert!((st - 0.0).abs() < 0.3, "short-term loudness was {st}");
    }

    #[test]
    fn limiter_holds_ceiling() {
        let mut chain = MasterChain::new(MasterProcessing {
            comp_enabled: false,
            limiter_enabled: true,
            limiter_ceiling_db: -1.0,
            ..Default::default()
        });
        let mut buf = sine(440.0, 2.0, 48_000);
        chain.process(&mut buf);
        let ceiling = db_to_gain(-1.0) + 1e-5;
        assert!(buf.iter().all(|s| s.abs() <= ceiling));
    }

    #[test]
    fn resampler_produces_requested_frames() {
        let mut r = Resampler::new(44_100, 48_000);
        let input = sine(440.0, 0.5, 441);
        let need = r.input_frames_needed(480);
        assert!(need <= 441);
        let mut out = vec![];
        let consumed = r.process(&input, 480, &mut out);
        assert_eq!(out.len(), 960);
        assert!(consumed <= 441 && consumed >= 439, "consumed {consumed}");
    }

    #[test]
    fn gate_silences_low_noise() {
        let mut strip = ChannelStrip::new(ChannelProcessing {
            gate_enabled: true,
            gate_threshold_db: -40.0,
            ..Default::default()
        });
        let mut buf = sine(200.0, 0.001, 48_000); // -60 dBFS
        strip.process(&mut buf);
        let tail_peak = buf[48_000..].iter().fold(0f32, |a, b| a.max(b.abs()));
        assert!(tail_peak < 0.0001);
    }
}
