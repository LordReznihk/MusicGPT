import { ReactNode, useEffect, useState } from "react";
import { api, BrowseResult, MeterReading } from "./api.ts";

const MIN_DB = -60

function dbToPct (db: number): number {
  if (!isFinite(db)) return 0
  return Math.max(0, Math.min(100, ((db - MIN_DB) / -MIN_DB) * 100))
}

/** Vertical stereo peak/RMS meter. Green below -18 dBFS, yellow to -6, red above. */
export function StereoMeter ({ m, height = 140 }: { m?: MeterReading, height?: number }) {
  const bar = (peak: number, rms: number) => (
    <div className="relative w-3 bg-gray-800 rounded-sm overflow-hidden" style={{ height }}>
      <div className="absolute bottom-0 w-full"
           style={{
             height: `${dbToPct(rms)}%`,
             background: 'linear-gradient(to top, #22c55e 0%, #22c55e 70%, #eab308 70%, #eab308 90%, #ef4444 90%)',
             backgroundSize: `100% ${height}px`,
             backgroundPosition: 'bottom',
           }}/>
      <div className="absolute w-full h-0.5 bg-white" style={{ bottom: `${dbToPct(peak)}%` }}/>
    </div>
  )
  return (
    <div className="flex gap-0.5" title={m ? `Peak ${m.peak_l_db.toFixed(1)} / ${m.peak_r_db.toFixed(1)} dBFS` : ''}>
      {bar(m?.peak_l_db ?? -Infinity, m?.rms_l_db ?? -Infinity)}
      {bar(m?.peak_r_db ?? -Infinity, m?.rms_r_db ?? -Infinity)}
    </div>
  )
}

/** Horizontal mini meter for lists. */
export function MiniMeter ({ m }: { m?: MeterReading }) {
  const db = Math.max(m?.peak_l_db ?? -Infinity, m?.peak_r_db ?? -Infinity)
  const pct = dbToPct(db)
  const color = db > -6 ? 'bg-red-500' : db > -18 ? 'bg-yellow-400' : 'bg-green-500'
  return (
    <div className="w-full h-1.5 bg-gray-800 rounded overflow-hidden">
      <div className={`h-full ${color}`} style={{ width: `${pct}%` }}/>
    </div>
  )
}

/** Vertical fader in dB (-60..+12). */
export function Fader ({ value, onChange, min = -60, max = 12, label }: {
  value: number, onChange: (v: number) => void, min?: number, max?: number, label?: string
}) {
  return (
    <div className="flex flex-col items-center gap-1">
      <input
        type="range" min={min} max={max} step={0.5} value={value}
        onChange={e => onChange(parseFloat(e.target.value))}
        onDoubleClick={() => onChange(0)}
        className="h-36"
        style={{ writingMode: 'vertical-lr', direction: 'rtl' }}
        aria-label={label ?? 'Fader'}
        title="Double-click for 0 dB"
      />
      <span className="text-xs tabular-nums">{value <= min ? '-∞' : value.toFixed(1)} dB</span>
    </div>
  )
}

export function Card ({ title, children, right, className = '' }: {
  title?: ReactNode, children: ReactNode, right?: ReactNode, className?: string
}) {
  return (
    <section className={`rounded-lg border border-gray-700 bg-gray-900/70 p-3 ${className}`}>
      {(title || right) && (
        <div className="flex items-center justify-between mb-2">
          <h3 className="text-sm font-semibold uppercase tracking-wide text-gray-300">{title}</h3>
          <div className="flex gap-2 items-center">{right}</div>
        </div>
      )}
      {children}
    </section>
  )
}

export function Btn ({ children, onClick, kind = 'default', disabled, title, className = '' }: {
  children: ReactNode, onClick?: () => void, kind?: 'default' | 'primary' | 'danger' | 'live' | 'ghost',
  disabled?: boolean, title?: string, className?: string
}) {
  const k = {
    default: 'bg-gray-700 hover:bg-gray-600 text-white',
    primary: 'bg-sky-600 hover:bg-sky-500 text-white',
    danger: 'bg-red-700 hover:bg-red-600 text-white',
    live: 'bg-rose-600 hover:bg-rose-500 text-white',
    ghost: 'bg-transparent hover:bg-gray-700 text-gray-200',
  }[kind]
  return (
    <button
      className={`px-2.5 py-1 rounded text-sm font-medium disabled:opacity-40 disabled:cursor-not-allowed ${k} ${className}`}
      onClick={onClick} disabled={disabled} title={title}>
      {children}
    </button>
  )
}

export function Field ({ label, children, hint }: { label: string, children: ReactNode, hint?: ReactNode }) {
  return (
    <label className="flex flex-col gap-1 text-sm">
      <span className="text-gray-300">{label}</span>
      {children}
      {hint && <span className="text-xs text-gray-400">{hint}</span>}
    </label>
  )
}

const inputCls = 'bg-gray-800 border border-gray-600 rounded px-2 py-1 text-sm text-white w-full'

export function TextIn ({ value, onChange, placeholder, type = 'text' }: {
  value: string, onChange: (v: string) => void, placeholder?: string, type?: string
}) {
  return <input className={inputCls} type={type} value={value} placeholder={placeholder}
                onChange={e => onChange(e.target.value)}/>
}

export function NumIn ({ value, onChange, step = 1, min, max }: {
  value: number, onChange: (v: number) => void, step?: number, min?: number, max?: number
}) {
  return <input className={inputCls} type="number" value={value} step={step} min={min} max={max}
                onChange={e => {
                  const v = parseFloat(e.target.value)
                  if (!isNaN(v)) onChange(v)
                }}/>
}

export function Select<T extends string> ({ value, onChange, options }: {
  value: T, onChange: (v: T) => void, options: { value: T, label: string }[]
}) {
  return (
    <select className={inputCls} value={value} onChange={e => onChange(e.target.value as T)}>
      {options.map(o => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  )
}

export function Check ({ checked, onChange, label }: { checked: boolean, onChange: (v: boolean) => void, label: string }) {
  return (
    <label className="flex items-center gap-2 text-sm cursor-pointer">
      <input type="checkbox" checked={checked} onChange={e => onChange(e.target.checked)}/>
      <span>{label}</span>
    </label>
  )
}

/** Browses folders on the computer running MusicGPT. */
export function FileBrowser ({ onPick, pickDirs = false, filter, onClose, start }: {
  onPick: (path: string) => void, pickDirs?: boolean, filter?: ('audio' | 'image')[],
  onClose: () => void, start?: string
}) {
  const [res, setRes] = useState<BrowseResult | null>(null)
  const [error, setError] = useState<string | null>(null)

  const go = (path?: string) => {
    api<BrowseResult>(`/api/studio/browse${path ? `?path=${encodeURIComponent(path)}` : ''}`)
      .then(r => {
        setRes(r)
        setError(null)
      })
      .catch(e => setError(String(e.message ?? e)))
  }
  useEffect(() => go(start), [start])

  return (
    <div className="fixed inset-0 z-50 bg-black/60 flex items-center justify-center" onClick={onClose}>
      <div className="bg-gray-900 border border-gray-700 rounded-lg w-[640px] max-h-[80vh] flex flex-col"
           onClick={e => e.stopPropagation()}>
        <div className="p-3 border-b border-gray-700 flex items-center gap-2">
          <Btn onClick={() => res?.parent && go(res.parent)} disabled={!res?.parent}>Up</Btn>
          <span className="text-sm truncate flex-1">{res?.path}</span>
          {pickDirs && res && <Btn kind="primary" onClick={() => onPick(res.path)}>Use this folder</Btn>}
          <Btn kind="ghost" onClick={onClose}>Close</Btn>
        </div>
        {error && <div className="p-2 text-red-400 text-sm">{error}</div>}
        <div className="overflow-auto">
          {res?.entries
            .filter(e => e.kind === 'dir' || !filter || filter.includes(e.kind as 'audio' | 'image'))
            .map(e => (
              <div key={e.path}
                   className="px-3 py-1.5 text-sm hover:bg-gray-800 cursor-pointer flex gap-2"
                   onClick={() => e.kind === 'dir' ? go(e.path) : onPick(e.path)}>
                <span className="w-12 text-gray-400">{e.kind === 'dir' ? 'folder' : e.kind}</span>
                <span className="truncate">{e.name}</span>
              </div>
            ))}
        </div>
      </div>
    </div>
  )
}
