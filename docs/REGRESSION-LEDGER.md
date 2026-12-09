# Regression ledger

Every feature MusicGPT had before the Studio work, how the change could affect it, and how it was checked. A row is only marked **pass** after the check actually ran; until then it says **pending** with the reason.

Baseline: upstream v0.3.28 (commit 469dc62). `cargo build --release` on the Mac Studio passed in 1m36s before any Studio code was added.

| # | Existing feature | What changed near it | Check | Status |
|---|---|---|---|---|
| 1 | CLI mode: `musicgpt "prompt"` generates a WAV and plays it | `cli.rs` gained `--studio-only` and `--no-studio`. The prompt path is unchanged; the Studio never starts in CLI mode. `--studio-only` with a prompt is rejected. | `cargo run --release -- 'Create a LoFi song' --secs 1 --model small-quant --no-interactive --no-playback` (the upstream CI smoke test) | pending: needs a build |
| 2 | CLI flags `--model`, `--secs`, `--output`, `--gpu`, `--data-path`, `--force-download`, `--use-split-decoder`, `--no-playback`, `--no-interactive`, `--ui-port`, `--ui-expose`, `--ui-no-open` | Two new flags added, none removed or renamed. | `musicgpt --help` lists every old flag | pending: needs a build |
| 3 | Web UI chat: prompt, progress, play, download, abort, chat history, rename chat, theme toggle | `App.tsx` gained a Studio link in the top bar. `RoutedApp.tsx` gained the `/studio` route. No other chat code changed. | Open `/chats/new`, generate, abort, rename, toggle theme | pending: needs a build |
| 4 | WebSocket `/ws` protocol and `/files` static route | Router now merges Studio routes (`/api/studio/*`, `/studio/overlay`, `/live/*`, `/hls/*`). No path overlaps `/ws` or `/files`. The SPA fallback is unchanged. | Upstream server tests: `sending_a_job_processes_it`, `handles_job_failures`, `handles_chats`, `can_abort_a_job` (non-macOS) | pending: needs `cargo test` |
| 5 | `RunWebServerOptions` struct | New field `studio: Option<Arc<Studio>>`. All existing constructors (CLI and tests) set it. `None` gives the original app. | Compiles; tests above | pending |
| 6 | Data folder layout (`audios/`, `chats/`, models, onnxruntime) | The Studio writes only under `<data>/studio/`. It reads `audios/` and `chats/` to list generations, never writes them. | Inspect data folder after a session | pending |
| 7 | Dependencies | Added `sha2`, `base64` 0.22, `bytes`, `percent-encoding`, `url` (all already in Cargo.lock as transitive deps), enabled serde `derive` and time `formatting`/`parsing` features (already enabled transitively). No new crates downloaded. | `cargo build --locked` succeeds without lock changes | pending |
| 8 | Platforms: macOS, Linux, Windows | Unix-only file permissions are behind `#[cfg(unix)]`. AVFoundation capture is only offered when ffmpeg reports it. | CI `unit-test` matrix | pending |
| 9 | `--ui-no-open` | **Pre-existing upstream bug, not changed:** normal UI mode always opens the browser (`auto_open: true`) and ignores this flag. `--studio-only` does respect it. | Noted only | n/a |
| 10 | Built web bundle `web/dist/index.html` | Must be rebuilt with `npm run build` so the Studio pages are included. | `npm run build` passes `tsc` and Vite | pending: needs npm |
