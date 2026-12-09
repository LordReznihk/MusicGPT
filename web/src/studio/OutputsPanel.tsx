import { useState } from "react";
import { v4 as uuidv4 } from "uuid";
import {
  AudioCodec, FfmpegInfo, fmtBytes, OutputConfig, OutputKind, OutputStatus, post, StudioConfig, VideoSource
} from "./api.ts";
import { Btn, Card, Check, Field, FileBrowser, NumIn, Select, TextIn } from "./widgets.tsx";

const KIND_LABEL: Record<OutputKind, string> = {
  icecast: 'Icecast 2 server',
  shoutcast: 'SHOUTcast server (v1 source)',
  rtmp: 'RTMP / RTMPS (YouTube, Twitch, Facebook)',
  srt: 'SRT (OBS, vMix, restreamers)',
  rist: 'RIST',
  hls: 'HLS on this computer (LAN video/audio)',
  lan: 'LAN audio stream (listeners and OBS)',
  record: 'Record to file',
}

const KIND_HELP: Record<OutputKind, string> = {
  icecast: 'Sends audio to an Icecast 2 server as a source client. Use "legacy" only for Icecast older than 2.4.0.',
  shoutcast: 'SHOUTcast v1 source protocol (connects to port+1). For DNAS 2.x it feeds the stream ID you set; v2-only (Ultravox) sources are not supported.',
  rtmp: 'Paste the full server URL including the stream key, for example rtmps://a.rtmp.youtube.com/live2/YOUR-KEY. YouTube needs video, so pick a video source.',
  srt: 'Example: srt://192.168.1.20:9000?mode=caller. Needs ffmpeg-full (brew install ffmpeg-full).',
  rist: 'Example: rist://192.168.1.20:1968. Needs ffmpeg-full (brew install ffmpeg-full).',
  hls: 'Served by this app at /live/hls/<id>/index.m3u8. Works in Safari and VLC on your network.',
  lan: 'MP3 stream served by this app at /live/<mount>.mp3. OBS can pull it as a Media Source; the OBS tab does this for you.',
  record: 'Records the program feed. Leave the folder empty to use the MusicGPT data folder.',
}

function newOutput (kind: OutputKind, station: string): OutputConfig {
  const base: OutputConfig = {
    id: uuidv4(),
    name: KIND_LABEL[kind],
    kind,
    enabled_on_start: false,
    host: 'localhost',
    port: 8000,
    mount: '/live',
    username: 'source',
    password: '',
    tls: false,
    legacy: false,
    admin_user: '',
    admin_password: '',
    sid: 1,
    url: '',
    stream_name: station,
    description: '',
    genre: '',
    website: '',
    public: false,
    codec: 'mp3',
    bitrate_kbps: 128,
    sample_rate: 44100,
    video: { source: 'none', input: '', width: 1280, height: 720, fps: 30, bitrate_kbps: 6000, encoder: 'libx264' },
    path: '',
    send_metadata: true,
  }
  if (kind === 'rtmp') {
    // YouTube: AAC 44.1 kHz 128 kbps, keyframes every 2 s, ~6-8 Mbps for 720p30.
    base.codec = 'aac'
    base.video.source = 'waveform'
    base.url = 'rtmps://a.rtmp.youtube.com/live2/'
  }
  if (kind === 'srt') {
    base.codec = 'aac'
    base.sample_rate = 48000
    base.url = 'srt://127.0.0.1:9000?mode=caller'
  }
  if (kind === 'rist') {
    base.codec = 'aac'
    base.sample_rate = 48000
    base.url = 'rist://127.0.0.1:1968'
  }
  if (kind === 'hls') {
    base.codec = 'aac'
    base.sample_rate = 48000
  }
  if (kind === 'lan') {
    base.mount = '/studio'
  }
  if (kind === 'record') {
    base.codec = 'flac'
    base.bitrate_kbps = 192
    base.sample_rate = 48000
  }
  return base
}

const STATE_COLOR: Record<OutputStatus['state'], string> = {
  stopped: 'bg-gray-600',
  connecting: 'bg-yellow-500',
  live: 'bg-rose-600',
  retrying: 'bg-orange-500',
  error: 'bg-red-700',
}

interface Props {
  config: StudioConfig
  save: (c: StudioConfig) => Promise<void>
  statuses: OutputStatus[]
  ffmpeg: FfmpegInfo | null
  onError: (m: string) => void
}

export function OutputsPanel ({ config, save, statuses, ffmpeg, onError }: Props) {
  const [editing, setEditing] = useState<OutputConfig | null>(null)
  const [adding, setAdding] = useState<OutputKind>('icecast')
  const [showLog, setShowLog] = useState<string | null>(null)
  const run = (p: Promise<unknown>) => p.catch(e => onError(String(e.message ?? e)))

  const upsert = async (o: OutputConfig) => {
    const exists = config.outputs.some(x => x.id === o.id)
    const outputs = exists ? config.outputs.map(x => x.id === o.id ? o : x) : [...config.outputs, o]
    await save({ ...config, outputs })
    setEditing(null)
  }
  const remove = (id: string) => {
    run(post(`/api/studio/output/${id}/stop`).then(() => save({ ...config, outputs: config.outputs.filter(o => o.id !== id) })))
  }

  return (
    <div className="flex flex-col gap-3">
      <Card title="Outputs" right={<>
        <Select<OutputKind> value={adding} onChange={setAdding}
                            options={(Object.keys(KIND_LABEL) as OutputKind[]).map(k => ({ value: k, label: KIND_LABEL[k] }))}/>
        <Btn kind="primary" onClick={() => setEditing(newOutput(adding, config.station_name))}>Add</Btn>
        <Btn kind="danger" onClick={() => run(post('/api/studio/outputs/stop-all'))}>Stop all</Btn>
      </>}>
        {config.outputs.length === 0 && (
          <div className="text-sm text-gray-400">
            No outputs yet. Add an Icecast or SHOUTcast server for internet radio, RTMP for YouTube or Twitch,
            a LAN stream for listeners and OBS on your network, or a recorder.
          </div>
        )}
        <div className="flex flex-col gap-2">
          {config.outputs.map(o => {
            const st = statuses.find(s => s.id === o.id)
            const state = st?.state ?? 'stopped'
            const running = state !== 'stopped' && state !== 'error'
            return (
              <div key={o.id} className="border border-gray-700 rounded p-2">
                <div className="flex items-center gap-2">
                  <span className={`px-2 py-0.5 rounded text-xs uppercase font-bold ${STATE_COLOR[state]}`}>{state}</span>
                  <span className="font-semibold">{o.name}</span>
                  <span className="text-xs text-gray-400">{KIND_LABEL[o.kind]}</span>
                  <span className="flex-1"/>
                  {st && running && <span className="text-xs tabular-nums text-gray-300">
                    {fmtBytes(st.bytes_out)} sent{st.retries > 0 ? `, ${st.retries} reconnects` : ''}
                    {st.dropped_blocks > 0 ? `, ${st.dropped_blocks} blocks dropped` : ''}
                  </span>}
                  {running
                    ? <Btn kind="danger" onClick={() => run(post(`/api/studio/output/${o.id}/stop`))}>Stop</Btn>
                    : <Btn kind="live" onClick={() => run(post(`/api/studio/output/${o.id}/start`))}>Go live</Btn>}
                  <Btn onClick={() => setEditing(structuredClone(o))} disabled={running}
                       title={running ? 'Stop the output to edit it' : ''}>Edit</Btn>
                  <Btn kind="ghost" onClick={() => setShowLog(showLog === o.id ? null : o.id)}>Log</Btn>
                  <Btn kind="ghost" onClick={() => remove(o.id)}>Delete</Btn>
                </div>
                {st?.url && <div className="text-xs text-sky-300 mt-1 break-all">{st.url}</div>}
                {st?.last_metadata && <div className="text-xs text-gray-400 mt-1">Metadata: {st.last_metadata}</div>}
                {st?.last_error && <div className="text-xs text-red-400 mt-1">{st.last_error}</div>}
                {showLog === o.id && st && (
                  <div className="mt-2 text-xs font-mono bg-black/60 p-2 rounded max-h-60 overflow-auto whitespace-pre-wrap">
                    <div className="text-gray-400 mb-1">$ ffmpeg {st.command}</div>
                    {st.log.join('\n')}
                  </div>
                )}
              </div>
            )
          })}
        </div>
      </Card>
      {editing && (
        <OutputEditor value={editing} ffmpeg={ffmpeg}
                      onCancel={() => setEditing(null)}
                      onSave={o => run(upsert(o))}/>
      )}
    </div>
  )
}

function OutputEditor ({ value, onSave, onCancel, ffmpeg }: {
  value: OutputConfig, onSave: (o: OutputConfig) => void, onCancel: () => void, ffmpeg: FfmpegInfo | null
}) {
  const [o, setO] = useState<OutputConfig>(value)
  const [browse, setBrowse] = useState<'image' | 'dir' | null>(null)
  const set = <K extends keyof OutputConfig> (k: K, v: OutputConfig[K]) => setO(prev => ({ ...prev, [k]: v }))
  const setV = <K extends keyof OutputConfig['video']> (k: K, v: OutputConfig['video'][K]) =>
    setO(prev => ({ ...prev, video: { ...prev.video, [k]: v } }))

  const server = o.kind === 'icecast' || o.kind === 'shoutcast'
  const urlKind = o.kind === 'rtmp' || o.kind === 'srt' || o.kind === 'rist'
  const videoKind = urlKind || o.kind === 'hls'
  const codecChoice = o.kind === 'icecast' || o.kind === 'record'
  const missingProto = ffmpeg && (o.kind === 'srt' || o.kind === 'rist') && !ffmpeg.protocols.includes(o.kind)

  return (
    <Card title={`Edit: ${KIND_LABEL[o.kind]}`}>
      <p className="text-xs text-gray-400 mb-3">{KIND_HELP[o.kind]}</p>
      {missingProto && (
        <p className="text-sm text-amber-400 mb-3">
          Your ffmpeg can't send {o.kind.toUpperCase()}. Run <code>brew install ffmpeg-full</code>, then press
          "Find ffmpeg again" in Settings.
        </p>
      )}
      <div className="grid gap-3 grid-cols-1 md:grid-cols-3">
        <Field label="Name"><TextIn value={o.name} onChange={v => set('name', v)}/></Field>
        <Check checked={o.enabled_on_start} onChange={v => set('enabled_on_start', v)} label="Start when MusicGPT starts"/>
        <Check checked={o.send_metadata} onChange={v => set('send_metadata', v)} label="Send now-playing titles"/>

        {server && <>
          <Field label="Server host"><TextIn value={o.host} onChange={v => set('host', v)}/></Field>
          <Field label="Port" hint={o.kind === 'shoutcast' ? 'The listener port; the source connects to port + 1.' : undefined}>
            <NumIn value={o.port} onChange={v => set('port', Math.round(v))} min={1} max={65535}/>
          </Field>
          {o.kind === 'icecast'
            ? <Field label="Mount point"><TextIn value={o.mount} onChange={v => set('mount', v)}/></Field>
            : <Field label="Stream ID (DNAS 2.x)" hint="1 for v1 servers.">
              <NumIn value={o.sid} onChange={v => set('sid', Math.max(1, Math.round(v)))} min={1}/>
            </Field>}
          {o.kind === 'icecast' && <Field label="Username"><TextIn value={o.username} onChange={v => set('username', v)}/></Field>}
          <Field label="Source password"><TextIn type="password" value={o.password} onChange={v => set('password', v)}/></Field>
          <Field label="Admin user (for titles, optional)"><TextIn value={o.admin_user} onChange={v => set('admin_user', v)}/></Field>
          <Field label="Admin password (optional)"><TextIn type="password" value={o.admin_password} onChange={v => set('admin_password', v)}/></Field>
          {o.kind === 'icecast' && <>
            <Check checked={o.tls} onChange={v => set('tls', v)} label="TLS (https)"/>
            <Check checked={o.legacy} onChange={v => set('legacy', v)} label="Legacy SOURCE method (Icecast < 2.4)"/>
          </>}
          <Field label="Station name"><TextIn value={o.stream_name} onChange={v => set('stream_name', v)}/></Field>
          <Field label="Description"><TextIn value={o.description} onChange={v => set('description', v)}/></Field>
          <Field label="Genre"><TextIn value={o.genre} onChange={v => set('genre', v)}/></Field>
          <Field label="Website"><TextIn value={o.website} onChange={v => set('website', v)}/></Field>
          <Check checked={o.public} onChange={v => set('public', v)} label="List in public directories"/>
        </>}

        {o.kind === 'lan' && (
          <Field label="Mount" hint="Listeners open http://<this-computer>:<port>/live<mount>.mp3">
            <TextIn value={o.mount} onChange={v => set('mount', v)}/>
          </Field>
        )}

        {urlKind && (
          <div className="md:col-span-3">
            <Field label={o.kind === 'rtmp' ? 'Server URL with stream key' : 'URL'}>
              <TextIn type={o.kind === 'rtmp' ? 'password' : 'text'} value={o.url} onChange={v => set('url', v)}/>
            </Field>
          </div>
        )}

        {o.kind === 'record' && (
          <Field label="Folder" hint="Empty: MusicGPT data folder / studio / recordings">
            <div className="flex gap-2"><TextIn value={o.path} onChange={v => set('path', v)}/><Btn onClick={() => setBrowse('dir')}>Browse</Btn></div>
          </Field>
        )}

        {codecChoice && (
          <Field label="Codec">
            <Select<AudioCodec> value={o.codec} onChange={v => set('codec', v)} options={
              (o.kind === 'icecast'
                ? ['mp3', 'aac', 'opus', 'vorbis', 'flac'] as AudioCodec[]
                : ['flac', 'wav', 'mp3', 'aac', 'opus'] as AudioCodec[]).map(c => ({ value: c, label: c.toUpperCase() }))
            }/>
          </Field>
        )}
        {!(o.kind === 'record' && (o.codec === 'flac' || o.codec === 'wav')) && (
          <Field label="Audio bitrate (kbps)"><NumIn value={o.bitrate_kbps} onChange={v => set('bitrate_kbps', Math.round(v))} min={32} max={320}/></Field>
        )}

        {videoKind && <>
          <Field label="Video">
            <Select<VideoSource> value={o.video.source} onChange={v => setV('source', v)} options={[
              { value: 'none', label: o.kind === 'rtmp' ? 'None (most platforms reject audio-only)' : 'None (audio only)' },
              { value: 'waveform', label: 'Animated waveform' },
              { value: 'spectrum', label: 'Animated spectrum' },
              { value: 'image', label: 'Still image' },
              { value: 'camera', label: 'Camera (AVFoundation)' },
              { value: 'screen', label: 'Screen capture (AVFoundation)' },
            ]}/>
          </Field>
          {o.video.source === 'image' && (
            <Field label="Image file">
              <div className="flex gap-2"><TextIn value={o.video.input} onChange={v => setV('input', v)}/><Btn onClick={() => setBrowse('image')}>Browse</Btn></div>
            </Field>
          )}
          {(o.video.source === 'camera' || o.video.source === 'screen') && (
            <Field label="Capture device" hint='AVFoundation index or name, see Settings, Devices. Example: "0" or "Capture screen 0".'>
              <TextIn value={o.video.input} onChange={v => setV('input', v)}/>
            </Field>
          )}
          {o.video.source !== 'none' && <>
            <Field label="Width"><NumIn value={o.video.width} onChange={v => setV('width', Math.round(v))}/></Field>
            <Field label="Height"><NumIn value={o.video.height} onChange={v => setV('height', Math.round(v))}/></Field>
            <Field label="Frames per second"><NumIn value={o.video.fps} onChange={v => setV('fps', Math.round(v))} min={1} max={60}/></Field>
            <Field label="Video bitrate (kbps)" hint="YouTube suggests about 8000 for 720p30 and 14000 for 1080p30.">
              <NumIn value={o.video.bitrate_kbps} onChange={v => setV('bitrate_kbps', Math.round(v))}/>
            </Field>
            <Field label="Video encoder" hint="libx264 (software) or h264_videotoolbox (Apple hardware).">
              <TextIn value={o.video.encoder} onChange={v => setV('encoder', v)}/>
            </Field>
          </>}
        </>}
      </div>
      <div className="flex gap-2 mt-4">
        <Btn kind="primary" onClick={() => onSave(o)}>Save</Btn>
        <Btn kind="ghost" onClick={onCancel}>Cancel</Btn>
      </div>
      {browse && (
        <FileBrowser
          pickDirs={browse === 'dir'}
          filter={browse === 'image' ? ['image'] : []}
          onClose={() => setBrowse(null)}
          onPick={p => {
            if (browse === 'dir') set('path', p)
            else setV('input', p)
            setBrowse(null)
          }}/>
      )}
    </Card>
  )
}
