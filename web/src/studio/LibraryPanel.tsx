import { useCallback, useEffect, useState } from "react";
import { api, fmtTime, post, Track } from "./api.ts";
import { Btn, Card, TextIn } from "./widgets.tsx";

export function LibraryPanel ({ scanning, size, onError }: { scanning: boolean, size: number, onError: (m: string) => void }) {
  const [q, setQ] = useState('')
  const [tracks, setTracks] = useState<Track[]>([])
  const [total, setTotal] = useState(0)
  const [selected, setSelected] = useState<Set<string>>(new Set())

  const search = useCallback((query: string) => {
    api<{ total: number, tracks: Track[] }>(`/api/studio/library?q=${encodeURIComponent(query)}&limit=500`)
      .then(r => {
        setTracks(r.tracks)
        setTotal(r.total)
      })
      .catch(e => onError(String(e.message ?? e)))
  }, [onError])

  useEffect(() => {
    const t = window.setTimeout(() => search(q), 200)
    return () => window.clearTimeout(t)
  }, [q, search, size])

  const run = (p: Promise<unknown>) => p.catch(e => onError(String(e.message ?? e)))
  const enqueue = (paths: string[], front = false) => run(post('/api/studio/queue', { paths, front }))
  const toggle = (path: string) => setSelected(prev => {
    const n = new Set(prev)
    if (n.has(path)) n.delete(path)
    else n.add(path)
    return n
  })

  return (
    <Card title={`Library (${total} tracks${scanning ? ', scanning…' : ''})`} right={<>
      <Btn disabled={selected.size === 0} onClick={() => {
        enqueue([...selected])
        setSelected(new Set())
      }}>Add {selected.size || ''} to playlist</Btn>
      <Btn onClick={() => run(post('/api/studio/library/rescan'))} disabled={scanning}>Rescan</Btn>
    </>}>
      <TextIn value={q} onChange={setQ} placeholder="Search title, artist, album, genre, or a MusicGPT prompt"/>
      <div className="text-xs text-gray-400 mt-1">
        Your MusicGPT generations are included automatically and titled by their prompt.
        Add music folders under Settings, Library.
      </div>
      <div className="mt-2 max-h-[60vh] overflow-auto">
        <table className="w-full text-sm">
          <thead className="text-left text-gray-400 sticky top-0 bg-gray-900">
            <tr>
              <th className="w-6"/>
              <th>Title</th>
              <th>Artist</th>
              <th className="hidden md:table-cell">Album</th>
              <th className="hidden md:table-cell">Source</th>
              <th className="text-right">Length</th>
              <th/>
            </tr>
          </thead>
          <tbody>
            {tracks.map(t => (
              <tr key={t.path} className="hover:bg-gray-800" onDoubleClick={() => enqueue([t.path])}
                  title={`${t.path}\nDouble-click to add to the playlist`}>
                <td><input type="checkbox" checked={selected.has(t.path)} onChange={() => toggle(t.path)}/></td>
                <td className="truncate max-w-xs">{t.title}</td>
                <td className="truncate max-w-[12rem]">{t.artist}</td>
                <td className="truncate max-w-[12rem] hidden md:table-cell">{t.album}</td>
                <td className="hidden md:table-cell text-gray-400">{t.source}</td>
                <td className="text-right tabular-nums">{fmtTime(t.duration_secs)}</td>
                <td className="whitespace-nowrap text-right">
                  <Btn kind="ghost" onClick={() => enqueue([t.path])} title="Add to the end of the playlist">+ End</Btn>
                  <Btn kind="ghost" onClick={() => enqueue([t.path], true)} title="Play next">+ Next</Btn>
                  <Btn kind="ghost" onClick={() => run(post('/api/studio/deck/0/load', { path: t.path }))}>A</Btn>
                  <Btn kind="ghost" onClick={() => run(post('/api/studio/deck/1/load', { path: t.path }))}>B</Btn>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {tracks.length === 0 && <div className="text-sm text-gray-400 p-2">No tracks match.</div>}
      </div>
    </Card>
  )
}
