//! Sound device discovery and capture/playback streams (CoreAudio on macOS via cpal).
//!
//! Class-compliant USB devices such as the G10 mixer or a USB-C wireless mic
//! receiver appear here like any built-in device.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, SizedSample, StreamConfig};
use serde::Serialize;

use crate::studio::config::ChannelMode;
use crate::studio::dsp::{Resampler, SAMPLE_RATE};

#[derive(Clone, Debug, Serialize)]
pub struct DeviceInfo {
    pub name: String,
    pub is_input: bool,
    pub is_output: bool,
    pub default_input: bool,
    pub default_output: bool,
    pub input_channels: u16,
    pub output_channels: u16,
    pub sample_rates: Vec<u32>,
}

pub fn list_devices() -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let def_in = host
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let def_out = host
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let mut out: Vec<DeviceInfo> = vec![];
    let Ok(devices) = host.devices() else {
        return out;
    };
    for d in devices {
        let Ok(name) = d.name() else { continue };
        let mut rates = vec![];
        let mut in_ch = 0;
        let mut out_ch = 0;
        if let Ok(cfgs) = d.supported_input_configs() {
            for c in cfgs {
                in_ch = in_ch.max(c.channels());
                for r in [44_100, 48_000, 88_200, 96_000] {
                    if c.min_sample_rate().0 <= r && r <= c.max_sample_rate().0 && !rates.contains(&r) {
                        rates.push(r);
                    }
                }
            }
        }
        if let Ok(cfgs) = d.supported_output_configs() {
            for c in cfgs {
                out_ch = out_ch.max(c.channels());
                for r in [44_100, 48_000, 88_200, 96_000] {
                    if c.min_sample_rate().0 <= r && r <= c.max_sample_rate().0 && !rates.contains(&r) {
                        rates.push(r);
                    }
                }
            }
        }
        rates.sort();
        out.push(DeviceInfo {
            default_input: name == def_in,
            default_output: name == def_out,
            name,
            is_input: in_ch > 0,
            is_output: out_ch > 0,
            input_channels: in_ch,
            output_channels: out_ch,
            sample_rates: rates,
        });
    }
    out
}

fn find_device(name: &str, input: bool) -> Option<cpal::Device> {
    let host = cpal::default_host();
    let mut devices = if input {
        host.input_devices().ok()?.collect::<Vec<_>>()
    } else {
        host.output_devices().ok()?.collect::<Vec<_>>()
    };
    if let Some(i) = devices.iter().position(|d| d.name().map(|n| n == name).unwrap_or(false)) {
        return Some(devices.swap_remove(i));
    }
    None
}

/// Picks 48 kHz when the device supports it, otherwise its default rate.
fn pick_config(device: &cpal::Device, input: bool) -> anyhow::Result<(StreamConfig, SampleFormat)> {
    let default = if input {
        device.default_input_config()?
    } else {
        device.default_output_config()?
    };
    let ranges: Vec<_> = if input {
        device.supported_input_configs()?.collect()
    } else {
        device.supported_output_configs()?.collect()
    };
    for r in &ranges {
        if r.channels() == default.channels()
            && r.sample_format() == default.sample_format()
            && r.min_sample_rate().0 <= SAMPLE_RATE
            && SAMPLE_RATE <= r.max_sample_rate().0
        {
            let cfg = r.with_sample_rate(cpal::SampleRate(SAMPLE_RATE));
            return Ok((cfg.config(), cfg.sample_format()));
        }
    }
    Ok((default.config(), default.sample_format()))
}

/// Shared buffer between a capture callback and the mixer thread.
pub struct TapBuffer {
    /// Interleaved stereo at the device rate.
    pub data: VecDeque<f32>,
    pub device_rate: u32,
    pub overruns: u64,
    pub last_callback: Option<Instant>,
    pub error: Option<String>,
}

pub type Tap = Arc<Mutex<TapBuffer>>;

/// An open capture stream. Dropping it stops capture.
pub struct InputStream {
    _stream: cpal::Stream,
    pub tap: Tap,
    pub device_channels: u16,
    pub device_rate: u32,
}

const MAX_TAP_SECS: f32 = 0.5;

pub fn open_input(device_name: &str, mode: ChannelMode) -> anyhow::Result<InputStream> {
    let device = find_device(device_name, true)
        .ok_or_else(|| anyhow::anyhow!("Input device \"{device_name}\" was not found. Is it plugged in?"))?;
    let (config, format) = pick_config(&device, true)?;
    let channels = config.channels;
    let rate = config.sample_rate.0;
    let tap: Tap = Arc::new(Mutex::new(TapBuffer {
        data: VecDeque::with_capacity((rate as f32 * 2.0 * MAX_TAP_SECS) as usize),
        device_rate: rate,
        overruns: 0,
        last_callback: None,
        error: None,
    }));
    let stream = match format {
        SampleFormat::F32 => build_input::<f32>(&device, &config, tap.clone(), mode)?,
        SampleFormat::I16 => build_input::<i16>(&device, &config, tap.clone(), mode)?,
        SampleFormat::I32 => build_input::<i32>(&device, &config, tap.clone(), mode)?,
        SampleFormat::U16 => build_input::<u16>(&device, &config, tap.clone(), mode)?,
        other => anyhow::bail!("Unsupported sample format {other} on \"{device_name}\""),
    };
    stream.play()?;
    Ok(InputStream {
        _stream: stream,
        tap,
        device_channels: channels,
        device_rate: rate,
    })
}

fn build_input<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    tap: Tap,
    mode: ChannelMode,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample,
    f32: cpal::FromSample<T>,
{
    let ch = config.channels as usize;
    let max_len = (config.sample_rate.0 as f32 * 2.0 * MAX_TAP_SECS) as usize;
    let err_tap = tap.clone();
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let Ok(mut t) = tap.lock() else { return };
            t.last_callback = Some(Instant::now());
            for frame in data.chunks(ch) {
                let a: f32 = frame[0].to_sample::<f32>();
                let b: f32 = if ch > 1 { frame[1].to_sample::<f32>() } else { a };
                let (l, r) = match mode {
                    ChannelMode::Stereo => (a, b),
                    ChannelMode::MonoLeft => (a, a),
                    ChannelMode::MonoRight => (b, b),
                    ChannelMode::MonoSum => {
                        let m = (a + b) * 0.5;
                        (m, m)
                    }
                };
                t.data.push_back(l);
                t.data.push_back(r);
            }
            if t.data.len() > max_len {
                let drop = t.data.len() - max_len / 2;
                let drop = drop - drop % 2;
                t.data.drain(..drop);
                t.overruns += 1;
            }
        },
        move |err| {
            if let Ok(mut t) = err_tap.lock() {
                t.error = Some(err.to_string());
            }
        },
        None,
    )?;
    Ok(stream)
}

/// Pulls 48 kHz stereo from a capture tap, resampling and absorbing clock drift.
pub struct TapReader {
    resampler: Resampler,
    scratch: Vec<f32>,
    pub underruns: u64,
}

impl TapReader {
    pub fn new(device_rate: u32) -> Self {
        Self {
            resampler: Resampler::new(device_rate, SAMPLE_RATE),
            scratch: Vec::with_capacity(8192),
            underruns: 0,
        }
    }

    /// Appends exactly `frames` frames to `out` (silence if the device is behind).
    pub fn read(&mut self, tap: &Tap, frames: usize, out: &mut Vec<f32>) {
        let start = out.len();
        let need = self.resampler.input_frames_needed(frames);
        let mut t = match tap.lock() {
            Ok(t) => t,
            Err(_) => {
                out.resize(start + frames * 2, 0.0);
                return;
            }
        };
        // Keep latency bounded: if more than ~120 ms is queued, skip ahead.
        let rate = t.device_rate as usize;
        let max_queue = rate * 2 * 120 / 1000;
        if t.data.len() > max_queue + need * 2 {
            let drop = t.data.len() - (need * 2 + rate * 2 * 20 / 1000);
            let drop = drop - drop % 2;
            t.data.drain(..drop);
        }
        if t.data.len() < need * 2 {
            self.underruns += 1;
            out.resize(start + frames * 2, 0.0);
            return;
        }
        self.scratch.clear();
        self.scratch.extend(t.data.iter().take(need * 2));
        let consumed = self.resampler.process(&self.scratch, frames, out);
        t.data.drain(..consumed * 2);
    }
}

/// An open playback stream for headphones/speakers. Dropping it stops playback.
pub struct OutputStream {
    _stream: cpal::Stream,
    pub buffer: Arc<Mutex<VecDeque<f32>>>,
    pub device_rate: u32,
}

pub fn open_output(device_name: &str) -> anyhow::Result<OutputStream> {
    let device = find_device(device_name, false)
        .ok_or_else(|| anyhow::anyhow!("Output device \"{device_name}\" was not found"))?;
    let (config, format) = pick_config(&device, false)?;
    let rate = config.sample_rate.0;
    let buffer = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(48_000)));
    let stream = match format {
        SampleFormat::F32 => build_output::<f32>(&device, &config, buffer.clone())?,
        SampleFormat::I16 => build_output::<i16>(&device, &config, buffer.clone())?,
        SampleFormat::I32 => build_output::<i32>(&device, &config, buffer.clone())?,
        SampleFormat::U16 => build_output::<u16>(&device, &config, buffer.clone())?,
        other => anyhow::bail!("Unsupported sample format {other} on \"{device_name}\""),
    };
    stream.play()?;
    Ok(OutputStream {
        _stream: stream,
        buffer,
        device_rate: rate,
    })
}

fn build_output<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    buffer: Arc<Mutex<VecDeque<f32>>>,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + cpal::FromSample<f32>,
{
    let ch = config.channels as usize;
    let mut resampler = Resampler::new(SAMPLE_RATE, config.sample_rate.0);
    let mut scratch: Vec<f32> = Vec::with_capacity(16_384);
    let mut converted: Vec<f32> = Vec::with_capacity(16_384);
    let stream = device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            let frames = data.len() / ch;
            converted.clear();
            if let Ok(mut b) = buffer.lock() {
                let need = resampler.input_frames_needed(frames);
                if b.len() >= need * 2 {
                    scratch.clear();
                    scratch.extend(b.iter().take(need * 2));
                    let consumed = resampler.process(&scratch, frames, &mut converted);
                    b.drain(..consumed * 2);
                }
                // bound latency
                if b.len() > 48_000 / 5 * 2 {
                    let drop = b.len() - 48_000 / 25 * 2;
                    let drop = drop - drop % 2;
                    b.drain(..drop);
                }
            }
            for (i, frame) in data.chunks_mut(ch).enumerate() {
                let (l, r) = if converted.len() >= (i + 1) * 2 {
                    (converted[i * 2], converted[i * 2 + 1])
                } else {
                    (0.0, 0.0)
                };
                for (c, s) in frame.iter_mut().enumerate() {
                    let v = match c {
                        0 => l,
                        1 => r,
                        _ => 0.0,
                    };
                    *s = T::from_sample(v);
                }
            }
        },
        |err| tracing::warn!("Monitor output error: {err}"),
        None,
    )?;
    Ok(stream)
}
