// Types and HTTP helpers for the MusicGPT Studio backend (src/studio/api.rs).
// Field names mirror the Rust structs exactly; keep them in sync.
import useWebSocket from "react-use-websocket";
import { useCallback, useEffect, useRef, useState } from "react";

export const BACKEND_URL: string = import.meta.env.VITE_BACKEND_URL ?? window.location.origin
const STUDIO_WS_URL = `${BACKEND_URL.replace('http', 'ws')}/api/studio/ws`

export interface MeterReading {
  peak_l_db: number
  peak_r_db: number
  rms_l_db: number
  rms_r_db: number
}

export interface Track {
  path: string
  title: string
  artist: string
  album: string
  genre: string
  year: string
  duration_secs: number
  source: string
}

export interface QueueItem {
  id: string
  track: Track
}

export type DeckState = 'empty' | 'loaded' | 'playing' | 'paused' | 'ended'

export interface DeckSnapshot {
  state: DeckState
  item: QueueItem | null
  position_secs: number
  duration_secs: number
  error: string | null
  meter: MeterReading
}

export interface InputSnapshot {
  id: string
  name: string
  device: string
  on: boolean
  open: boolean
  error: string | null
  meter: MeterReading
  device_rate: number
  underruns: number
  overruns: number
}

export interface CartSnapshot {
  slot: number
  label: string
  hotkey: string
  loaded: boolean
  loading: boolean
  playing: boolean
  remaining_secs: number
  length_secs: number
  error: string | null
}

export interface NowPlaying {
  title: string
  artist: string
  album: string
  path: string
  duration_secs: number
  started_at: number
  display: string
  source: string
}

export interface Snapshot {
  time_ms: number
  running: boolean
  inputs: InputSnapshot[]
  decks: DeckSnapshot[]
  carts: CartSnapshot[]
  queue: QueueItem[]
  auto: boolean
  master: MeterReading
  master_gain_reduction_db: number
  lufs_momentary: number
  lufs_short_term: number
  ducking: boolean
  on_air: boolean
  silence_secs: number
  silence_alarm: boolean
  monitor_device: string
  monitor_error: string | null
  now_playing: NowPlaying
  late_blocks: number
}

export interface OutputStatus {
  id: string
  name: string
  state: 'stopped' | 'connecting' | 'live' | 'retrying' | 'error'
  since_ms: number
  bytes_out: number
  retries: number
  dropped_blocks: number
  last_error: string | null
  log: string[]
  command: string
  url: string | null
  last_metadata: string | null
}

export interface ObsStatus {
  connected: boolean
  connecting: boolean
  error: string | null
  obs_version: string
  websocket_version: string
  current_scene: string
  scenes: string[]
  streaming: boolean
  stream_reconnecting: boolean
  stream_timecode: string
  stream_bytes: number
  recording: boolean
  record_timecode: string
  last_action: string | null
}

export interface StudioState {
  snapshot: Snapshot
  outputs: OutputStatus[]
  obs: ObsStatus
  library_size: number
  library_scanning: boolean
}

export type ChannelMode = 'stereo' | 'mono_left' | 'mono_right' | 'mono_sum'
export type DuckMode = 'off' | 'while_on' | 'voice_activated'
export type OutputKind = 'icecast' | 'shoutcast' | 'rtmp' | 'srt' | 'rist' | 'hls' | 'lan' | 'record'
export type AudioCodec = 'mp3' | 'aac' | 'opus' | 'vorbis' | 'flac' | 'wav'
export type VideoSource = 'none' | 'waveform' | 'spectrum' | 'image' | 'camera' | 'screen'

export interface ChannelProcessing {
  highpass_enabled: boolean
  highpass_hz: number
  gate_enabled: boolean
  gate_threshold_db: number
  comp_enabled: boolean
  comp_threshold_db: number
  comp_ratio: number
  comp_makeup_db: number
  eq_enabled: boolean
  eq_low_db: number
  eq_mid_db: number
  eq_high_db: number
}

export interface InputChannelConfig {
  id: string
  name: string
  device: string
  mode: ChannelMode
  gain_db: number
  fader_db: number
  on: boolean
  duck: DuckMode
  processing: ChannelProcessing
  cue: boolean
}

export interface MasterProcessing {
  comp_enabled: boolean
  comp_threshold_db: number
  comp_ratio: number
  comp_makeup_db: number
  limiter_enabled: boolean
  limiter_ceiling_db: number
}

export interface AutomationConfig {
  crossfade_secs: number
  random_top_up: boolean
  loop_playlist: boolean
  duck_db: number
  duck_threshold_db: number
  silence_alarm_secs: number
  silence_threshold_db: number
  silence_skip: boolean
}

export interface MonitorConfig {
  device: string
  level_db: number
  source: 'program' | 'cue'
}

export interface VideoConfig {
  source: VideoSource
  input: string
  width: number
  height: number
  fps: number
  bitrate_kbps: number
  encoder: string
}

export interface OutputConfig {
  id: string
  name: string
  kind: OutputKind
  enabled_on_start: boolean
  host: string
  port: number
  mount: string
  username: string
  password: string
  tls: boolean
  legacy: boolean
  admin_user: string
  admin_password: string
  sid: number
  url: string
  stream_name: string
  description: string
  genre: string
  website: string
  public: boolean
  codec: AudioCodec
  bitrate_kbps: number
  sample_rate: number
  video: VideoConfig
  path: string
  send_metadata: boolean
}

export interface ObsConfig {
  host: string
  port: number
  password: string
  auto_connect: boolean
  now_playing_source: string
}

export interface CartSlot {
  label: string
  path: string
  gain_db: number
  hotkey: string
}

export interface StudioConfig {
  station_name: string
  ffmpeg_path: string
  library_folders: string[]
  inputs: InputChannelConfig[]
  master: MasterProcessing
  master_fader_db: number
  deck_fader_db: [number, number]
  cart_fader_db: number
  automation: AutomationConfig
  monitor: MonitorConfig
  outputs: OutputConfig[]
  obs: ObsConfig
  carts: CartSlot[]
  loudness_target_lufs: number
}

export interface FfmpegInfo {
  path: string
  ffprobe: string
  version: string
  found: boolean
  protocols: string[]
  encoders: string[]
  has_avfoundation: boolean
}

export interface DeviceInfo {
  name: string
  is_input: boolean
  is_output: boolean
  default_input: boolean
  default_output: boolean
  input_channels: number
  output_channels: number
  sample_rates: number[]
}

export interface BrowseEntry {
  name: string
  path: string
  kind: 'dir' | 'audio' | 'image' | 'other'
}

export interface BrowseResult {
  path: string
  parent: string | null
  entries: BrowseEntry[]
}

export class ApiError extends Error {}

export async function api<T = unknown> (path: string, method = 'GET', body?: unknown): Promise<T> {
  const res = await fetch(`${BACKEND_URL}${path}`, {
    method,
    headers: body === undefined ? undefined : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  let data: unknown = null
  try {
    data = await res.json()
  } catch (_) {
    data = null
  }
  if (!res.ok) {
    const msg = (data as { error?: string } | null)?.error ?? `${res.status} ${res.statusText}`
    throw new ApiError(msg)
  }
  return data as T
}

export const post = <T = unknown> (path: string, body: unknown = {}) => api<T>(path, 'POST', body)

/** Live studio state, pushed every 100 ms over a websocket. */
export function useStudioState () {
  const { lastJsonMessage, readyState } = useWebSocket<StudioState>(STUDIO_WS_URL, {
    share: false,
    retryOnError: true,
    shouldReconnect: () => true,
    reconnectInterval: 1000,
    reconnectAttempts: 1_000_000,
  })
  return { state: lastJsonMessage ?? null, readyState }
}

/** The saved configuration. Secrets come back masked as "********". */
export function useStudioConfig () {
  const [config, setConfig] = useState<StudioConfig | null>(null)
  const [ffmpeg, setFfmpeg] = useState<FfmpegInfo | null>(null)
  const [httpPort, setHttpPort] = useState<number>(8642)
  const [error, setError] = useState<string | null>(null)

  const reload = useCallback(async () => {
    try {
      const r = await api<{ config: StudioConfig, ffmpeg: FfmpegInfo, http_port: number }>('/api/studio/config')
      setConfig(r.config)
      setFfmpeg(r.ffmpeg)
      setHttpPort(r.http_port)
      setError(null)
    } catch (e) {
      setError(String((e as Error).message ?? e))
    }
  }, [])

  const save = useCallback(async (next: StudioConfig) => {
    setConfig(next)
    try {
      const r = await api<{ config: StudioConfig }>('/api/studio/config', 'PUT', next)
      setConfig(r.config)
      setError(null)
    } catch (e) {
      setError(String((e as Error).message ?? e))
      throw e
    }
  }, [])

  // For faders: update the screen now, write to the server once the knob rests.
  const timer = useRef<number | undefined>(undefined)
  const saveSoon = useCallback((next: StudioConfig) => {
    setConfig(next)
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => {
      void save(next).catch(() => undefined)
    }, 150)
  }, [save])

  useEffect(() => {
    void reload()
  }, [reload])

  return { config, setConfig, ffmpeg, setFfmpeg, httpPort, error, reload, save, saveSoon }
}

export function fmtTime (secs: number): string {
  if (!isFinite(secs) || secs < 0) secs = 0
  const m = Math.floor(secs / 60)
  const s = Math.floor(secs % 60)
  return `${m}:${s.toString().padStart(2, '0')}`
}

export function fmtBytes (b: number): string {
  if (b < 1024) return `${b} B`
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`
  if (b < 1024 * 1024 * 1024) return `${(b / 1024 / 1024).toFixed(1)} MB`
  return `${(b / 1024 / 1024 / 1024).toFixed(2)} GB`
}

export function trackLabel (t: Track): string {
  return t.artist ? `${t.artist} - ${t.title}` : t.title
}
