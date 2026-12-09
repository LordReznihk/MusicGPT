import { useState } from "react";
import { DeckSnapshot, fmtTime, post, StudioConfig, StudioState, trackLabel } from "./api.ts";
import { Btn, Card, Fader, MiniMeter, StereoMeter } from "./widgets.tsx";

interface Props {
  state: StudioState
  config: StudioConfig
  save: (c: StudioConfig) => Promise<void>
  saveSoon: (c: StudioConfig) => void
  setLocal: (c: StudioConfig) => void
  onError: (msg: string) => void
}

export function OnAir ({ state, config, saveSoon, setLocal, onError }: Props) {
  const snap = state.snapshot
  const run = (p: Promise<unknown>) => p.catch(e => onError(String(e.message ?? e)))
  // Mic on/off, cue and channel faders use the fast per-input endpoint.
  const quick = (id: string, change: { on?: boolean, fader_db?: number, cue?: boolean }) => {
    setLocal({ ...config, inputs: config.inputs.map(c => c.id === id ? { ...c, ...change } : c) })
    run(post(`/api/studio/input/${id}`, change))
  }

  return (
    <div className="grid gap-3 grid-cols-1 xl:grid-cols-[auto_1fr]">
      <Card title="Mixer" className="overflow-x-auto">
        <div className="flex gap-4 items-end">
          {config.inputs.length === 0 && (
            <div className="text-sm text-gray-400 w-48 self-center">
              No microphone or line inputs yet. Add your G10 mixer or microphones under Settings, Inputs.
            </div>
          )}
          {config.inputs.map(ch => {
            const live = snap.inputs.find(i => i.id === ch.id)
            return (
              <div key={ch.id} className="flex flex-col items-center gap-2 w-24">
                <div className="text-xs font-semibold truncate w-full text-center" title={ch.device}>{ch.name}</div>
                <div className="flex gap-2 items-end">
                  <StereoMeter m={live?.meter}/>
                  <Fader value={ch.fader_db}
                         onChange={v => quick(ch.id, { fader_db: v })}/>
                </div>
                <Btn kind={ch.on ? 'live' : 'default'} className="w-full"
                     onClick={() => quick(ch.id, { on: !ch.on })}>
                  {ch.on ? 'ON AIR' : 'OFF'}
                </Btn>
                <Btn kind={ch.cue ? 'primary' : 'ghost'} className="w-full text-xs"
                     onClick={() => quick(ch.id, { cue: !ch.cue })}>
                  CUE
                </Btn>
                {live?.error && <div className="text-xs text-red-400" title={live.error}>device error</div>}
                {live && !live.open && !live.error && <div className="text-xs text-gray-400">closed</div>}
              </div>
            )
          })}
          {[0, 1].map(d => (
            <div key={d} className="flex flex-col items-center gap-2 w-20">
              <div className="text-xs font-semibold">Deck {d === 0 ? 'A' : 'B'}</div>
              <div className="flex gap-2 items-end">
                <StereoMeter m={snap.decks[d]?.meter}/>
                <Fader value={config.deck_fader_db[d]}
                       onChange={v => {
                         const f: [number, number] = [...config.deck_fader_db] as [number, number]
                         f[d] = v
                         saveSoon({ ...config, deck_fader_db: f })
                       }}/>
              </div>
            </div>
          ))}
          <div className="flex flex-col items-center gap-2 w-20">
            <div className="text-xs font-semibold">Carts</div>
            <Fader value={config.cart_fader_db}
                   onChange={v => saveSoon({ ...config, cart_fader_db: v })}/>
          </div>
          <div className="flex flex-col items-center gap-2 w-28 border-l border-gray-700 pl-4">
            <div className="text-xs font-semibold">PROGRAM</div>
            <div className="flex gap-2 items-end">
              <StereoMeter m={snap.master} height={180}/>
              <Fader value={config.master_fader_db}
                     onChange={v => saveSoon({ ...config, master_fader_db: v })}/>
            </div>
            <div className="text-xs tabular-nums text-center">
              <div title="EBU R128 / ITU-R BS.1770 momentary loudness (400 ms)">
                M {isFinite(snap.lufs_momentary) ? snap.lufs_momentary.toFixed(1) : '-∞'} LUFS
              </div>
              <div title="Short-term loudness (3 s). Target for music streams: -16 LUFS (AES TD1008)">
                S {isFinite(snap.lufs_short_term) ? snap.lufs_short_term.toFixed(1) : '-∞'} LUFS
              </div>
              <div title="Limiter gain reduction">GR {snap.master_gain_reduction_db.toFixed(1)} dB</div>
            </div>
          </div>
        </div>
      </Card>

      <div className="grid gap-3 grid-cols-1 lg:grid-cols-2">
        {[0, 1].map(d => <DeckPanel key={d} index={d} deck={snap.decks[d]} run={run}/>)}
      </div>

      <QueuePanel state={state} run={run}/>
      <CartWall state={state} run={run}/>
    </div>
  )
}

function DeckPanel ({ index, deck, run }: { index: number, deck?: DeckSnapshot, run: (p: Promise<unknown>) => void }) {
  const name = index === 0 ? 'A' : 'B'
  const pos = deck?.position_secs ?? 0
  const dur = deck?.duration_secs ?? 0
  const remaining = Math.max(0, dur - pos)
  const playing = deck?.state === 'playing'
  return (
    <Card title={`Deck ${name}`} right={<span className="text-xs uppercase text-gray-400">{deck?.state ?? 'empty'}</span>}>
      <div className="text-lg font-semibold truncate">{deck?.item ? trackLabel(deck.item.track) : 'Nothing loaded'}</div>
      <div className="text-xs text-gray-400 truncate">{deck?.item?.track.album}</div>
      <div className="mt-2 h-2 bg-gray-800 rounded overflow-hidden">
        <div className="h-full bg-sky-500" style={{ width: `${dur > 0 ? (pos / dur) * 100 : 0}%` }}/>
      </div>
      <div className="flex justify-between text-sm tabular-nums mt-1">
        <span>{fmtTime(pos)}</span>
        <span className={remaining < 10 && playing ? 'text-red-400 font-bold' : ''}>-{fmtTime(remaining)}</span>
      </div>
      <div className="mt-1"><MiniMeter m={deck?.meter}/></div>
      {deck?.error && <div className="text-xs text-red-400 mt-1">{deck.error}</div>}
      <div className="flex gap-2 mt-2">
        <Btn kind="primary" disabled={!deck?.item || playing} onClick={() => run(post(`/api/studio/deck/${index}/play`))}>Play</Btn>
        <Btn disabled={!playing} onClick={() => run(post(`/api/studio/deck/${index}/pause`))}>Pause</Btn>
        <Btn disabled={!playing} onClick={() => run(post(`/api/studio/deck/${index}/fadeout`))}>Fade out</Btn>
        <Btn kind="danger" disabled={!deck?.item} onClick={() => run(post(`/api/studio/deck/${index}/stop`))}>Stop</Btn>
      </div>
    </Card>
  )
}

function QueuePanel ({ state, run }: { state: StudioState, run: (p: Promise<unknown>) => void }) {
  const snap = state.snapshot
  const [dragId, setDragId] = useState<string | null>(null)
  const total = snap.queue.reduce((a, q) => a + q.track.duration_secs, 0)
  return (
    <Card title={`Playlist (${snap.queue.length}, ${fmtTime(total)})`} right={<>
      <Btn kind={snap.auto ? 'live' : 'default'} onClick={() => run(post('/api/studio/auto', { on: !snap.auto }))}
           title="Automation: plays the playlist with crossfades and keeps the station on air">
        {snap.auto ? 'AUTO ON' : 'AUTO OFF'}
      </Btn>
      <Btn onClick={() => run(post('/api/studio/next'))}>Next</Btn>
      <Btn kind="danger" disabled={snap.queue.length === 0} onClick={() => run(post('/api/studio/queue/clear'))}>Clear</Btn>
    </>}>
      <div className="max-h-72 overflow-auto">
        {snap.queue.length === 0 && <div className="text-sm text-gray-400">The playlist is empty. Add tracks from the Library tab.</div>}
        {snap.queue.map((q, i) => (
          <div key={q.id}
               draggable
               onDragStart={() => setDragId(q.id)}
               onDragOver={e => e.preventDefault()}
               onDrop={() => {
                 if (dragId && dragId !== q.id) run(post('/api/studio/queue/move', { id: dragId, to: i }))
                 setDragId(null)
               }}
               className="flex items-center gap-2 px-2 py-1 text-sm hover:bg-gray-800 rounded cursor-move">
            <span className="w-6 text-gray-500 tabular-nums">{i + 1}</span>
            <span className="flex-1 truncate">{trackLabel(q.track)}</span>
            <span className="tabular-nums text-gray-400">{fmtTime(q.track.duration_secs)}</span>
            <Btn kind="ghost" disabled={i === 0} onClick={() => run(post('/api/studio/queue/move', { id: q.id, to: i - 1 }))}>↑</Btn>
            <Btn kind="ghost" disabled={i === snap.queue.length - 1} onClick={() => run(post('/api/studio/queue/move', { id: q.id, to: i + 1 }))}>↓</Btn>
            <Btn kind="ghost" onClick={() => run(post('/api/studio/queue/remove', { id: q.id }))}>✕</Btn>
          </div>
        ))}
      </div>
    </Card>
  )
}

function CartWall ({ state, run }: { state: StudioState, run: (p: Promise<unknown>) => void }) {
  const carts = state.snapshot.carts
  return (
    <Card title="Cart wall (jingles, IDs, effects)" right={
      <Btn kind="danger" onClick={() => run(post('/api/studio/carts/stop'))}>Stop all</Btn>
    }>
      <div className="grid grid-cols-4 gap-2">
        {carts.map(c => (
          <button key={c.slot}
                  disabled={!c.loaded}
                  onClick={() => run(post(`/api/studio/cart/${c.slot}/fire`))}
                  title={c.error ?? (c.loaded ? `Fire (${c.hotkey || 'no hotkey'})` : 'Assign a file in Settings, Carts')}
                  className={`h-16 rounded text-sm p-1 flex flex-col justify-between text-left
                    ${c.playing ? 'bg-rose-600' : c.loaded ? 'bg-indigo-700 hover:bg-indigo-600' : 'bg-gray-800 text-gray-500'}
                    ${c.error ? 'ring-2 ring-red-500' : ''}`}>
            <span className="truncate font-medium">{c.label || (c.loading ? 'Loading…' : `Cart ${c.slot + 1}`)}</span>
            <span className="flex justify-between text-xs opacity-80 tabular-nums">
              <span>{c.hotkey}</span>
              <span>{c.playing ? `-${fmtTime(c.remaining_secs)}` : c.loaded ? fmtTime(c.length_secs) : ''}</span>
            </span>
          </button>
        ))}
      </div>
    </Card>
  )
}
