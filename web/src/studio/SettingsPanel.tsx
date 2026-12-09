import { useCallback, useEffect, useState } from "react";
import { v4 as uuidv4 } from "uuid";
import {
  api, ChannelMode, ChannelProcessing, DeviceInfo, DuckMode, FfmpegInfo, InputChannelConfig, post, StudioConfig
} from "./api.ts";
import { Btn, Card, Check, Field, FileBrowser, NumIn, Select, TextIn } from "./widgets.tsx";

const VOICE_PRESET: ChannelProcessing = {
  highpass_enabled: true, highpass_hz: 80,
  gate_enabled: true, gate_threshold_db: -50,
  comp_enabled: true, comp_threshold_db: -20, comp_ratio: 3, comp_makeup_db: 4,
  eq_enabled: false, eq_low_db: 0, eq_mid_db: 0, eq_high_db: 0,
}

const FLAT: ChannelProcessing = {
  highpass_enabled: false, highpass_hz: 80,
  gate_enabled: false, gate_threshold_db: -50,
  comp_enabled: false, comp_threshold_db: -18, comp_ratio: 3, comp_makeup_db: 3,
  eq_enabled: false, eq_low_db: 0, eq_mid_db: 0, eq_high_db: 0,
}

interface Props {
  config: StudioConfig
  save: (c: StudioConfig) => Promise<void>
  ffmpeg: FfmpegInfo | null
  setFfmpeg: (f: FfmpegInfo) => void
  onError: (m: string) => void
}

export function SettingsPanel ({ config, save, ffmpeg, setFfmpeg, onError }: Props) {
  const [draft, setDraft] = useState<StudioConfig>(config)
  const [dirty, setDirty] = useState(false)
  const [devices, setDevices] = useState<{ audio: DeviceInfo[], video: string[] } | null>(null)
  const [browse, setBrowse] = useState<{ kind: 'folder' } | { kind: 'cart', slot: number } | null>(null)
  const run = (p: Promise<unknown>) => p.catch(e => onError(String(e.message ?? e)))

  useEffect(() => {
    if (!dirty) setDraft(config)
  }, [config, dirty])

  const loadDevices = useCallback(() => {
    api<{ audio: DeviceInfo[], video: string[] }>('/api/studio/devices')
      .then(setDevices)
      .catch(e => onError(String(e.message ?? e)))
  }, [onError])
  useEffect(loadDevices, [loadDevices])

  const edit = (next: StudioConfig) => {
    setDraft(next)
    setDirty(true)
  }
  const setInput = (id: string, change: Partial<InputChannelConfig>) =>
    edit({ ...draft, inputs: draft.inputs.map(c => c.id === id ? { ...c, ...change } : c) })
  const setProc = (id: string, change: Partial<ChannelProcessing>) =>
    edit({ ...draft, inputs: draft.inputs.map(c => c.id === id ? { ...c, processing: { ...c.processing, ...change } } : c) })

  const inputDevices = devices?.audio.filter(d => d.is_input) ?? []
  const outputDevices = devices?.audio.filter(d => d.is_output) ?? []
  const g10 = inputDevices.find(d => /g10/i.test(d.name))

  const addInput = (device: string, name: string) => edit({
    ...draft,
    inputs: [...draft.inputs, {
      id: uuidv4(), name, device, mode: 'stereo', gain_db: 0, fader_db: 0, on: false,
      duck: 'while_on', processing: { ...VOICE_PRESET }, cue: false,
    }],
  })

  return (
    <div className="flex flex-col gap-3">
      <div className="sticky top-0 z-10 flex items-center gap-2 bg-gray-950/90 py-2">
        <Btn kind="primary" disabled={!dirty} onClick={() => run(save(draft).then(() => setDirty(false)))}>Save settings</Btn>
        <Btn kind="ghost" disabled={!dirty} onClick={() => {
          setDraft(config)
          setDirty(false)
        }}>Discard changes</Btn>
        {dirty && <span className="text-sm text-amber-400">Unsaved changes</span>}
      </div>

      <Card title="Station">
        <div className="grid gap-3 grid-cols-1 md:grid-cols-3">
          <Field label="Station name"><TextIn value={draft.station_name} onChange={v => edit({ ...draft, station_name: v })}/></Field>
          <Field label="Loudness target (LUFS)" hint="AES TD1008 recommends -16 LUFS for music streams. Shown on the program meter.">
            <NumIn value={draft.loudness_target_lufs} onChange={v => edit({ ...draft, loudness_target_lufs: v })} step={0.5}/>
          </Field>
        </div>
      </Card>

      <Card title="Audio devices" right={<>
        <Btn onClick={loadDevices}>Refresh</Btn>
        <Btn onClick={() => run(post('/api/studio/inputs/reopen'))} title="Reconnects every input, for example after replugging the G10">Reopen inputs</Btn>
      </>}>
        {g10
          ? <p className="text-sm text-green-400 mb-2">Found your G10 mixer: "{g10.name}".</p>
          : <p className="text-sm text-gray-400 mb-2">
            No device named "G10" is connected. Plug the G10 into this Mac with its USB-C OTG port and press Refresh.
            USB microphones (for example Hingso) appear here under their own names.
          </p>}
        <table className="w-full text-sm">
          <thead className="text-left text-gray-400"><tr><th>Device</th><th>In</th><th>Out</th><th>Rates</th><th/></tr></thead>
          <tbody>
            {devices?.audio.map(d => (
              <tr key={`${d.name}-${d.is_input}-${d.is_output}`} className="hover:bg-gray-800">
                <td>{d.name}{d.default_input ? ' (default in)' : ''}{d.default_output ? ' (default out)' : ''}</td>
                <td>{d.input_channels || ''}</td>
                <td>{d.output_channels || ''}</td>
                <td className="text-xs text-gray-400">{d.sample_rates.slice(0, 6).join(', ')}</td>
                <td className="text-right">
                  {d.is_input && <Btn kind="ghost" onClick={() => addInput(d.name, d.name.slice(0, 24))}>Add as input</Btn>}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {devices && devices.video.length > 0 && (
          <div className="mt-3 text-xs text-gray-400">
            Video capture devices (for RTMP/SRT/HLS video): {devices.video.map((v, i) => <span key={i} className="mr-3">[{i}] {v}</span>)}
          </div>
        )}
      </Card>

      <Card title="Inputs (microphones, mixer, line)" right={
        <Btn onClick={() => addInput('', 'Mic')}>Add input</Btn>
      }>
        {draft.inputs.length === 0 && <p className="text-sm text-gray-400">No inputs. Use "Add as input" next to a device above.</p>}
        <div className="flex flex-col gap-3">
          {draft.inputs.map(ch => (
            <div key={ch.id} className="border border-gray-700 rounded p-2">
              <div className="grid gap-3 grid-cols-2 md:grid-cols-6">
                <Field label="Name"><TextIn value={ch.name} onChange={v => setInput(ch.id, { name: v })}/></Field>
                <div className="col-span-2">
                  <Field label="Device">
                    <Select<string> value={ch.device} onChange={v => setInput(ch.id, { device: v })} options={[
                      { value: '', label: 'Choose a device' },
                      ...inputDevices.map(d => ({ value: d.name, label: d.name })),
                      ...(ch.device && !inputDevices.some(d => d.name === ch.device) ? [{ value: ch.device, label: `${ch.device} (not connected)` }] : []),
                    ]}/>
                  </Field>
                </div>
                <Field label="Channels" hint="Mono for a single mic on a stereo interface.">
                  <Select<ChannelMode> value={ch.mode} onChange={v => setInput(ch.id, { mode: v })} options={[
                    { value: 'stereo', label: 'Stereo' },
                    { value: 'mono_left', label: 'Mono (left / ch 1)' },
                    { value: 'mono_right', label: 'Mono (right / ch 2)' },
                    { value: 'mono_sum', label: 'Mono (sum L+R)' },
                  ]}/>
                </Field>
                <Field label="Trim gain (dB)"><NumIn value={ch.gain_db} onChange={v => setInput(ch.id, { gain_db: v })} step={0.5}/></Field>
                <Field label="Ducks music">
                  <Select<DuckMode> value={ch.duck} onChange={v => setInput(ch.id, { duck: v })} options={[
                    { value: 'off', label: 'Never' },
                    { value: 'while_on', label: 'While the mic is on' },
                    { value: 'voice_activated', label: 'When you speak' },
                  ]}/>
                </Field>
              </div>
              <div className="grid gap-3 grid-cols-2 md:grid-cols-6 mt-2">
                <Check checked={ch.processing.highpass_enabled} onChange={v => setProc(ch.id, { highpass_enabled: v })} label="High-pass"/>
                <Field label="High-pass Hz"><NumIn value={ch.processing.highpass_hz} onChange={v => setProc(ch.id, { highpass_hz: v })}/></Field>
                <Check checked={ch.processing.gate_enabled} onChange={v => setProc(ch.id, { gate_enabled: v })} label="Noise gate"/>
                <Field label="Gate threshold dB"><NumIn value={ch.processing.gate_threshold_db} onChange={v => setProc(ch.id, { gate_threshold_db: v })}/></Field>
                <Check checked={ch.processing.comp_enabled} onChange={v => setProc(ch.id, { comp_enabled: v })} label="Compressor"/>
                <Field label="Comp threshold dB"><NumIn value={ch.processing.comp_threshold_db} onChange={v => setProc(ch.id, { comp_threshold_db: v })}/></Field>
                <Field label="Comp ratio"><NumIn value={ch.processing.comp_ratio} onChange={v => setProc(ch.id, { comp_ratio: v })} step={0.5} min={1}/></Field>
                <Field label="Makeup dB"><NumIn value={ch.processing.comp_makeup_db} onChange={v => setProc(ch.id, { comp_makeup_db: v })} step={0.5}/></Field>
                <Check checked={ch.processing.eq_enabled} onChange={v => setProc(ch.id, { eq_enabled: v })} label="EQ"/>
                <Field label="Low dB"><NumIn value={ch.processing.eq_low_db} onChange={v => setProc(ch.id, { eq_low_db: v })} step={0.5}/></Field>
                <Field label="Mid dB"><NumIn value={ch.processing.eq_mid_db} onChange={v => setProc(ch.id, { eq_mid_db: v })} step={0.5}/></Field>
                <Field label="High dB"><NumIn value={ch.processing.eq_high_db} onChange={v => setProc(ch.id, { eq_high_db: v })} step={0.5}/></Field>
              </div>
              <div className="flex gap-2 mt-2">
                <Btn kind="ghost" onClick={() => setProc(ch.id, VOICE_PRESET)}>Voice preset</Btn>
                <Btn kind="ghost" onClick={() => setProc(ch.id, FLAT)}>Flat (music/line)</Btn>
                <span className="flex-1"/>
                <Btn kind="danger" onClick={() => edit({ ...draft, inputs: draft.inputs.filter(c => c.id !== ch.id) })}>Remove</Btn>
              </div>
            </div>
          ))}
        </div>
      </Card>

      <Card title="Headphone monitor">
        <div className="grid gap-3 grid-cols-1 md:grid-cols-3">
          <Field label="Output device" hint="Leave empty for no monitor. Use headphones to avoid feedback.">
            <Select<string> value={draft.monitor.device} onChange={v => edit({ ...draft, monitor: { ...draft.monitor, device: v } })} options={[
              { value: '', label: 'Off' },
              ...outputDevices.map(d => ({ value: d.name, label: d.name })),
            ]}/>
          </Field>
          <Field label="Level (dB)"><NumIn value={draft.monitor.level_db} onChange={v => edit({ ...draft, monitor: { ...draft.monitor, level_db: v } })} step={0.5}/></Field>
          <Field label="Listen to">
            <Select<'program' | 'cue'> value={draft.monitor.source} onChange={v => edit({ ...draft, monitor: { ...draft.monitor, source: v } })} options={[
              { value: 'program', label: 'Program (what listeners hear)' },
              { value: 'cue', label: 'Cue (channels with CUE pressed)' },
            ]}/>
          </Field>
        </div>
      </Card>

      <Card title="Automation">
        <div className="grid gap-3 grid-cols-2 md:grid-cols-4">
          <Field label="Crossfade (s)"><NumIn value={draft.automation.crossfade_secs} onChange={v => edit({ ...draft, automation: { ...draft.automation, crossfade_secs: v } })} step={0.5} min={0}/></Field>
          <Field label="Music duck (dB)"><NumIn value={draft.automation.duck_db} onChange={v => edit({ ...draft, automation: { ...draft.automation, duck_db: v } })} step={1}/></Field>
          <Field label="Voice trigger (dBFS)"><NumIn value={draft.automation.duck_threshold_db} onChange={v => edit({ ...draft, automation: { ...draft.automation, duck_threshold_db: v } })} step={1}/></Field>
          <Check checked={draft.automation.random_top_up} onChange={v => edit({ ...draft, automation: { ...draft.automation, random_top_up: v } })} label="Add random library tracks when the playlist runs out"/>
          <Check checked={draft.automation.loop_playlist} onChange={v => edit({ ...draft, automation: { ...draft.automation, loop_playlist: v } })} label="Loop the playlist"/>
          <Field label="Silence alarm after (s)"><NumIn value={draft.automation.silence_alarm_secs} onChange={v => edit({ ...draft, automation: { ...draft.automation, silence_alarm_secs: v } })} min={0}/></Field>
          <Field label="Silence below (dBFS)"><NumIn value={draft.automation.silence_threshold_db} onChange={v => edit({ ...draft, automation: { ...draft.automation, silence_threshold_db: v } })}/></Field>
          <Check checked={draft.automation.silence_skip} onChange={v => edit({ ...draft, automation: { ...draft.automation, silence_skip: v } })} label="Skip to the next track on silence (automation on)"/>
        </div>
      </Card>

      <Card title="Master processing">
        <div className="grid gap-3 grid-cols-2 md:grid-cols-6">
          <Check checked={draft.master.comp_enabled} onChange={v => edit({ ...draft, master: { ...draft.master, comp_enabled: v } })} label="Compressor"/>
          <Field label="Threshold dB"><NumIn value={draft.master.comp_threshold_db} onChange={v => edit({ ...draft, master: { ...draft.master, comp_threshold_db: v } })}/></Field>
          <Field label="Ratio"><NumIn value={draft.master.comp_ratio} onChange={v => edit({ ...draft, master: { ...draft.master, comp_ratio: v } })} step={0.5} min={1}/></Field>
          <Field label="Makeup dB"><NumIn value={draft.master.comp_makeup_db} onChange={v => edit({ ...draft, master: { ...draft.master, comp_makeup_db: v } })} step={0.5}/></Field>
          <Check checked={draft.master.limiter_enabled} onChange={v => edit({ ...draft, master: { ...draft.master, limiter_enabled: v } })} label="Limiter"/>
          <Field label="Ceiling dBFS"><NumIn value={draft.master.limiter_ceiling_db} onChange={v => edit({ ...draft, master: { ...draft.master, limiter_ceiling_db: v } })} step={0.1}/></Field>
        </div>
      </Card>

      <Card title="Library folders" right={<Btn onClick={() => setBrowse({ kind: 'folder' })}>Add folder</Btn>}>
        <p className="text-xs text-gray-400 mb-2">MusicGPT generations are always included. Add folders of MP3, AAC/M4A, FLAC, WAV, OGG or Opus files.</p>
        {draft.library_folders.map(f => (
          <div key={f} className="flex items-center gap-2 text-sm">
            <span className="flex-1 truncate">{f}</span>
            <Btn kind="ghost" onClick={() => edit({ ...draft, library_folders: draft.library_folders.filter(x => x !== f) })}>Remove</Btn>
          </div>
        ))}
      </Card>

      <Card title="Cart wall">
        <div className="grid gap-2 grid-cols-1 md:grid-cols-2">
          {draft.carts.map((c, i) => (
            <div key={i} className="flex gap-2 items-end">
              <span className="w-6 text-sm text-gray-400">{i + 1}</span>
              <div className="w-32"><Field label="Label"><TextIn value={c.label} onChange={v => edit({ ...draft, carts: draft.carts.map((x, j) => j === i ? { ...x, label: v } : x) })}/></Field></div>
              <div className="flex-1"><Field label="File"><TextIn value={c.path} onChange={v => edit({ ...draft, carts: draft.carts.map((x, j) => j === i ? { ...x, path: v } : x) })}/></Field></div>
              <Btn onClick={() => setBrowse({ kind: 'cart', slot: i })}>…</Btn>
              <div className="w-16"><Field label="Gain"><NumIn value={c.gain_db} onChange={v => edit({ ...draft, carts: draft.carts.map((x, j) => j === i ? { ...x, gain_db: v } : x) })}/></Field></div>
              <div className="w-16"><Field label="Key"><TextIn value={c.hotkey} onChange={v => edit({ ...draft, carts: draft.carts.map((x, j) => j === i ? { ...x, hotkey: v } : x) })}/></Field></div>
            </div>
          ))}
        </div>
      </Card>

      <Card title="ffmpeg (encoding and streaming engine)" right={
        <Btn onClick={() => run(post<FfmpegInfo>('/api/studio/ffmpeg/rescan').then(setFfmpeg))}>Find ffmpeg again</Btn>
      }>
        <div className="grid gap-3 grid-cols-1 md:grid-cols-2">
          <Field label="ffmpeg path" hint="Empty: found automatically. ffmpeg-full is preferred when installed.">
            <TextIn value={draft.ffmpeg_path} onChange={v => edit({ ...draft, ffmpeg_path: v })}/>
          </Field>
          <div className="text-sm">
            {ffmpeg?.found
              ? <>
                <div>Using <code>{ffmpeg.path}</code></div>
                <div className="text-gray-400">{ffmpeg.version}</div>
                <div className="mt-1">
                  {['icecast', 'rtmp', 'rtmps', 'srt', 'rist'].map(p => (
                    <span key={p} className={`mr-2 ${ffmpeg.protocols.includes(p) ? 'text-green-400' : 'text-red-400'}`}>
                      {ffmpeg.protocols.includes(p) ? '✓' : '✕'} {p}
                    </span>
                  ))}
                </div>
                <div>
                  {['libmp3lame', 'aac', 'libopus', 'libvorbis', 'flac', 'libx264', 'h264_videotoolbox'].map(e => (
                    <span key={e} className={`mr-2 ${ffmpeg.encoders.includes(e) ? 'text-green-400' : 'text-red-400'}`}>
                      {ffmpeg.encoders.includes(e) ? '✓' : '✕'} {e}
                    </span>
                  ))}
                </div>
              </>
              : <span className="text-red-400">ffmpeg was not found. Install it with <code>brew install ffmpeg</code>.</span>}
          </div>
        </div>
      </Card>

      {browse && (
        <FileBrowser
          pickDirs={browse.kind === 'folder'}
          filter={browse.kind === 'folder' ? [] : ['audio']}
          onClose={() => setBrowse(null)}
          onPick={p => {
            if (browse.kind === 'folder') {
              if (!draft.library_folders.includes(p)) edit({ ...draft, library_folders: [...draft.library_folders, p] })
            } else {
              const slot = browse.slot
              const name = p.split('/').pop()?.replace(/\.[^.]+$/, '') ?? ''
              edit({ ...draft, carts: draft.carts.map((x, j) => j === slot ? { ...x, path: p, label: x.label || name } : x) })
            }
            setBrowse(null)
          }}/>
      )}
    </div>
  )
}
