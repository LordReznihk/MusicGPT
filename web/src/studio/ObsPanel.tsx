import { useState } from "react";
import { fmtBytes, ObsStatus, post, StudioConfig } from "./api.ts";
import { Btn, Card, Check, Field, NumIn, TextIn } from "./widgets.tsx";

interface Props {
  obs: ObsStatus
  config: StudioConfig
  save: (c: StudioConfig) => Promise<void>
  httpPort: number
  onError: (m: string) => void
}

export function ObsPanel ({ obs, config, save, httpPort, onError }: Props) {
  const [cfg, setCfg] = useState(config.obs)
  const [setupMsg, setSetupMsg] = useState<string | null>(null)
  const run = (p: Promise<unknown>) => p.catch(e => onError(String(e.message ?? e)))
  const action = (a: string, scene?: string) => run(post('/api/studio/obs/action', { action: a, scene }))
  const origin = window.location.origin

  return (
    <div className="grid gap-3 grid-cols-1 lg:grid-cols-2">
      <Card title="OBS Studio" right={
        <span className={`px-2 py-0.5 rounded text-xs font-bold uppercase ${obs.connected ? 'bg-green-700' : obs.connecting ? 'bg-yellow-600' : 'bg-gray-600'}`}>
          {obs.connected ? 'connected' : obs.connecting ? 'connecting' : 'not connected'}
        </span>
      }>
        {obs.connected && (
          <div className="text-xs text-gray-400 mb-2">OBS {obs.obs_version}, obs-websocket {obs.websocket_version}</div>
        )}
        {obs.error && <div className="text-sm text-red-400 mb-2">{obs.error}</div>}
        <div className="flex flex-wrap gap-2 mb-3">
          {obs.streaming
            ? <Btn kind="danger" disabled={!obs.connected} onClick={() => action('stop_stream')}>Stop OBS stream</Btn>
            : <Btn kind="live" disabled={!obs.connected} onClick={() => action('start_stream')}>Start OBS stream</Btn>}
          {obs.recording
            ? <Btn kind="danger" disabled={!obs.connected} onClick={() => action('stop_record')}>Stop OBS recording</Btn>
            : <Btn disabled={!obs.connected} onClick={() => action('start_record')}>Start OBS recording</Btn>}
        </div>
        <div className="text-sm grid grid-cols-2 gap-1 mb-3">
          <span className="text-gray-400">Stream</span>
          <span>{obs.streaming ? `LIVE ${obs.stream_timecode}${obs.stream_reconnecting ? ' (reconnecting)' : ''}, ${fmtBytes(obs.stream_bytes)}` : 'off'}</span>
          <span className="text-gray-400">Recording</span>
          <span>{obs.recording ? `REC ${obs.record_timecode}` : 'off'}</span>
          <span className="text-gray-400">Program scene</span>
          <span>{obs.current_scene || '—'}</span>
        </div>
        <div className="flex flex-wrap gap-2">
          {obs.scenes.map(s => (
            <Btn key={s} kind={s === obs.current_scene ? 'primary' : 'default'} disabled={!obs.connected}
                 onClick={() => action('set_scene', s)}>{s}</Btn>
          ))}
        </div>
        {obs.last_action && <div className="text-xs text-gray-400 mt-2">{obs.last_action}</div>}
      </Card>

      <Card title="Connection (obs-websocket 5)">
        <p className="text-xs text-gray-400 mb-3">
          In OBS 28 or newer open Tools, WebSocket Server Settings, tick "Enable WebSocket server",
          and copy the port and password here.
        </p>
        <div className="grid gap-3 grid-cols-2">
          <Field label="Host"><TextIn value={cfg.host} onChange={v => setCfg({ ...cfg, host: v })}/></Field>
          <Field label="Port"><NumIn value={cfg.port} onChange={v => setCfg({ ...cfg, port: Math.round(v) })}/></Field>
          <Field label="Password"><TextIn type="password" value={cfg.password} onChange={v => setCfg({ ...cfg, password: v })}/></Field>
          <Field label="Now-playing text source (optional)" hint="Name of a Text source in OBS to update with each song.">
            <TextIn value={cfg.now_playing_source} onChange={v => setCfg({ ...cfg, now_playing_source: v })}/>
          </Field>
          <Check checked={cfg.auto_connect} onChange={v => setCfg({ ...cfg, auto_connect: v })} label="Connect when MusicGPT starts"/>
        </div>
        <div className="flex gap-2 mt-3">
          <Btn kind="primary" onClick={() => run(save({ ...config, obs: cfg }).then(() => post('/api/studio/obs/connect')))}>Save and connect</Btn>
          <Btn onClick={() => run(post('/api/studio/obs/disconnect'))}>Disconnect</Btn>
        </div>
      </Card>

      <Card title="Send the studio into OBS" className="lg:col-span-2">
        <p className="text-sm mb-2">
          One click adds two sources to the current OBS scene: a Media Source playing the studio's program
          audio from a running LAN stream output, and a Browser Source with the now-playing overlay.
          Start a "LAN audio stream" output first (Outputs tab).
        </p>
        <Btn kind="primary" disabled={!obs.connected} onClick={() => run(
          post<{ done: string[] }>('/api/studio/obs/setup').then(r => setSetupMsg(r.done.join(' ')))
        )}>Add studio sources to OBS</Btn>
        {setupMsg && <div className="text-sm text-green-400 mt-2">{setupMsg}</div>}
        <div className="text-xs text-gray-400 mt-3 space-y-1">
          <div>Overlay for a Browser Source (1920×1080): <code className="text-sky-300">{origin}/studio/overlay</code></div>
          <div>Now playing for other tools: <code>{origin}/api/studio/nowplaying.json</code>, <code>.txt</code>, <code>.xml</code></div>
          <div>To use OBS on another computer, start MusicGPT with <code>--ui-expose</code> (port {httpPort}).</div>
        </div>
      </Card>
    </div>
  )
}
