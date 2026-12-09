import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { ReadyState } from "react-use-websocket";
import { fmtTime, post, useStudioConfig, useStudioState } from "./api.ts";
import { OnAir } from "./OnAir.tsx";
import { LibraryPanel } from "./LibraryPanel.tsx";
import { OutputsPanel } from "./OutputsPanel.tsx";
import { ObsPanel } from "./ObsPanel.tsx";
import { SettingsPanel } from "./SettingsPanel.tsx";

type Tab = 'onair' | 'library' | 'outputs' | 'obs' | 'settings'

const TABS: { id: Tab, label: string }[] = [
  { id: 'onair', label: 'On Air' },
  { id: 'library', label: 'Library' },
  { id: 'outputs', label: 'Outputs' },
  { id: 'obs', label: 'OBS' },
  { id: 'settings', label: 'Settings' },
]

export default function Studio () {
  const [tab, setTab] = useState<Tab>(() => (localStorage.getItem('studio-tab') as Tab) || 'onair')
  const { state, readyState } = useStudioState()
  const cfg = useStudioConfig()
  const [errors, setErrors] = useState<{ id: number, msg: string }[]>([])

  const onError = useCallback((msg: string) => {
    const id = Date.now() + Math.random()
    setErrors(prev => [...prev.slice(-3), { id, msg }])
    window.setTimeout(() => setErrors(prev => prev.filter(e => e.id !== id)), 8000)
  }, [])

  useEffect(() => {
    localStorage.setItem('studio-tab', tab)
  }, [tab])

  useEffect(() => {
    document.title = `${cfg.config?.station_name ?? 'MusicGPT'} Studio`
  }, [cfg.config?.station_name])

  // Cart hotkeys (F1-F12 by default, or whatever is set per cart). Ignored while typing.
  const carts = cfg.config?.carts
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement
      if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT')) return
      if (!carts) return
      const slot = carts.findIndex(c => c.hotkey && c.hotkey.toLowerCase() === e.key.toLowerCase())
      if (slot >= 0 && carts[slot].path) {
        e.preventDefault()
        post(`/api/studio/cart/${slot}/fire`).catch(err => onError(String(err.message ?? err)))
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [carts, onError])

  const snap = state?.snapshot
  const liveOutputs = state?.outputs.filter(o => o.state === 'live').length ?? 0
  const connected = readyState === ReadyState.OPEN

  return (
    <div className="min-h-screen w-full bg-gray-950 text-gray-100">
      <header className="sticky top-0 z-20 bg-gray-950/95 border-b border-gray-800 px-4 py-2 flex flex-wrap items-center gap-4">
        <Link to="/chats/new" className="text-sm text-gray-400 hover:text-white">← MusicGPT</Link>
        <h1 className="font-bold">{cfg.config?.station_name ?? 'MusicGPT'} Studio</h1>
        <span className={`px-2 py-0.5 rounded text-xs font-bold ${snap?.on_air ? 'bg-rose-600 animate-pulse' : 'bg-gray-700'}`}>
          {snap?.on_air ? 'MIC LIVE' : 'MIC OFF'}
        </span>
        <span className={`px-2 py-0.5 rounded text-xs font-bold ${liveOutputs > 0 ? 'bg-rose-700' : 'bg-gray-700'}`}>
          {liveOutputs > 0 ? `STREAMING (${liveOutputs})` : 'NOT STREAMING'}
        </span>
        {snap?.ducking && <span className="px-2 py-0.5 rounded text-xs bg-amber-700">DUCKING</span>}
        {snap?.auto && <span className="px-2 py-0.5 rounded text-xs bg-sky-700">AUTO</span>}
        <div className="flex-1 min-w-0 text-sm truncate">
          {snap?.now_playing.title
            ? <>Now playing: <b>{snap.now_playing.display || snap.now_playing.title}</b>
              <span className="text-gray-400"> ({fmtTime(snap.now_playing.duration_secs)})</span></>
            : <span className="text-gray-500">Nothing playing</span>}
        </div>
        {!connected && <span className="text-xs text-amber-400">Reconnecting to the studio engine…</span>}
        <nav className="flex gap-1">
          {TABS.map(t => (
            <button key={t.id} onClick={() => setTab(t.id)}
                    className={`px-3 py-1 rounded text-sm ${tab === t.id ? 'bg-sky-700' : 'hover:bg-gray-800'}`}>
              {t.label}
            </button>
          ))}
        </nav>
      </header>

      {snap?.silence_alarm && (
        <div className="bg-red-700 text-white px-4 py-2 font-semibold">
          DEAD AIR: the program has been silent for {snap.silence_secs.toFixed(0)} seconds.
        </div>
      )}
      {snap?.monitor_error && (
        <div className="bg-amber-800 text-white px-4 py-1 text-sm">Headphone monitor: {snap.monitor_error}</div>
      )}
      {cfg.error && <div className="bg-red-900 text-white px-4 py-1 text-sm">{cfg.error}</div>}

      <main className="p-3">
        {(!state || !cfg.config)
          ? <div className="text-gray-400 p-8">Connecting to the studio engine…</div>
          : <>
            {tab === 'onair' && <OnAir state={state} config={cfg.config} save={cfg.save} saveSoon={cfg.saveSoon}
                                       setLocal={cfg.setConfig} onError={onError}/>}
            {tab === 'library' && <LibraryPanel scanning={state.library_scanning} size={state.library_size} onError={onError}/>}
            {tab === 'outputs' && <OutputsPanel config={cfg.config} save={cfg.save} statuses={state.outputs}
                                                ffmpeg={cfg.ffmpeg} onError={onError}/>}
            {tab === 'obs' && <ObsPanel obs={state.obs} config={cfg.config} save={cfg.save}
                                        httpPort={cfg.httpPort} onError={onError}/>}
            {tab === 'settings' && <SettingsPanel config={cfg.config} save={cfg.save} ffmpeg={cfg.ffmpeg}
                                                  setFfmpeg={cfg.setFfmpeg} onError={onError}/>}
          </>}
      </main>

      <div className="fixed bottom-3 right-3 flex flex-col gap-2 z-50">
        {errors.map(e => (
          <div key={e.id} className="bg-red-800 text-white text-sm px-3 py-2 rounded shadow max-w-md">{e.msg}</div>
        ))}
      </div>
    </div>
  )
}
