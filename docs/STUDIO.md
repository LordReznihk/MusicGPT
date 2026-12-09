# MusicGPT Studio

MusicGPT Studio turns MusicGPT into a live broadcasting workstation: a mixer for your microphones and USB mixer, two playout decks with automation, a cart wall, a music library that includes your MusicGPT generations, and outputs to internet radio servers, video platforms, your LAN, OBS and files.

Open it at `http://localhost:8642/studio`, or press **Studio** in the top bar of the chat app.

The research behind each feature and protocol, with sources, is in the project file `broadcast-studio/research-and-plan.md`. Nothing here is a guess. Anything not verified is marked **unverified**.

## Starting it

| Command | What happens |
|---|---|
| `musicgpt` | Chat app and Studio, with MusicGen loaded (as before). |
| `musicgpt --studio-only` | Studio only. Skips downloading and loading the models, so it starts at once. Generation requests fail with a clear message. |
| `musicgpt --no-studio` | The original chat app only. Nothing in the Studio runs. |
| `--ui-expose` | Listen on all network interfaces, so phones, tablets, other computers and OBS on another machine can reach the Studio and LAN streams. |
| `--ui-port 8642` | Change the port. |

The Studio needs `ffmpeg` for decoding files and for every output. On a Mac: `brew install ffmpeg`. For SRT and RIST use `brew install ffmpeg-full`; the Studio prefers it automatically when it's installed.

## Tabs

### On Air
- **Mixer.** One strip per input, with stereo peak and RMS meters, a fader (double-click for 0 dB), an ON AIR button, and CUE. Deck A, Deck B and carts have their own faders. The program strip shows peak/RMS, momentary and short-term loudness (ITU-R BS.1770 / EBU R128), and limiter gain reduction.
- **Decks.** Play, pause, fade out and stop, with elapsed and remaining time. Remaining time turns red under 10 seconds.
- **Playlist.** Drag to reorder, or use the arrows. **AUTO** plays the playlist with crossfades, keeps going with random library tracks if you enable it, and can loop.
- **Cart wall.** 16 slots for jingles, IDs and effects. F1 to F12 fire carts 1 to 12 by default; you can change the key per cart.

The header shows MIC LIVE, how many outputs are streaming, DUCKING, AUTO, and the current song. A red DEAD AIR banner appears if the program is silent for longer than the silence alarm time.

### Library
Search by title, artist, album, genre, or the prompt you gave MusicGPT. Double-click or press **+ End** to add to the playlist, **+ Next** to play next, or **A**/**B** to load a deck. Add folders under Settings.

### Outputs
Add as many outputs as you want and run them at the same time. Each one runs its own encoder, reconnects by itself (2 s, then backing off to 30 s), and shows bytes sent, reconnects, the last error and a log with the exact ffmpeg command (passwords and stream keys masked).

| Output | Notes |
|---|---|
| Icecast 2 | HTTP PUT source. Tick "Legacy" only for Icecast older than 2.4.0. MP3, AAC, Opus, Vorbis or FLAC. Song titles go through `/admin/metadata` (MP3 and AAC only, per the Icecast docs). |
| SHOUTcast (v1 source) | Connects to port + 1 and sends the password, then the `icy-*` headers. For DNAS 2.4.7+ set the stream ID. Titles go through `admin.cgi`. Native SHOUTcast v2 (Ultravox) sources are **not supported**. |
| RTMP / RTMPS | YouTube, Twitch, Facebook and restreamers. Paste the server URL with the stream key. Audio is AAC at 44.1 kHz; keyframes every 2 seconds. Pick a video source: animated waveform or spectrum, a still image, a camera, or the screen. |
| SRT, RIST | MPEG-TS. Needs ffmpeg-full. |
| HLS | Served by this app at `/hls/<id>/index.m3u8` for Safari, VLC and smart TVs on your network. |
| LAN audio stream | MP3 at `/live/<mount>.mp3`, for listeners on your network and for OBS. |
| Record | FLAC, WAV, MP3, AAC or Opus file of the program. |

### OBS
In OBS 28 or newer, open Tools, WebSocket Server Settings, enable the server, and enter the port (4455 by default) and password in the OBS tab. The Studio then shows OBS's streaming and recording state, lets you start and stop both, and switch scenes. Enter a Text source name to have OBS show the current song.

**Add studio sources to OBS** adds two sources to the current scene: a Media Source playing the program audio from a running LAN stream output, and a Browser Source with the now-playing overlay (`/studio/overlay`).

This is control over OBS's official websocket API. It is **not** a compiled OBS plugin.

### Settings
- **Audio devices.** Every input and output the Mac sees. The Studio says whether your G10 mixer is connected. Use **Add as input** to make a mixer strip, and **Reopen inputs** after replugging a device.
- **Inputs.** Device, mono or stereo, trim gain, whether the mic ducks the music (never, while on, or when you speak), high-pass, noise gate, compressor and 3-band EQ. "Voice preset" and "Flat" set sensible starting points.
- **Headphone monitor.** Any output device, listening to the program or to CUE. Use headphones to avoid feedback.
- **Automation.** Crossfade length, duck depth, voice trigger level, random top-up, loop, silence alarm and skip on silence.
- **Master processing.** Compressor and a look-ahead peak limiter (ceiling -1 dBFS by default).
- **Library folders**, the **cart wall** and **ffmpeg**, including which protocols and encoders your ffmpeg supports.

## Your hardware

**G10 mixer (tenlamp G10).** Connect its USB-C OTG port to the Mac. macOS lists it as one stereo device (its own hardware mix of all its mics), at 48 kHz. Add it as one input. If you also send Studio audio back to the G10, turn LOOPBACK off on the G10 so the program doesn't come back into the mic channel. **Unverified** until it is plugged in and listed in Settings, Audio devices.

**Hingso wireless mics.** If the receiver plugs into the Mac by USB-C and macOS lists it, add it as its own input with its own fader. Otherwise plug its 3.5 mm output into the G10. **Unverified for your exact model.**

## Now playing and logs
- `/api/studio/nowplaying.json`, `.txt` and `.xml` for websites, OBS and other tools.
- Every song that airs goes to a monthly CSV play log (download at `/api/studio/playlog.csv`), stored in the MusicGPT data folder under `studio/playlogs/`.

## Files
Settings live in the MusicGPT data folder at `studio/config.json` (readable only by you, since it holds server passwords). Recordings go to `studio/recordings/` unless you pick a folder.

## Known limits
- SHOUTcast v2 native (Ultravox) source protocol: not implemented; the v1 source protocol works with DNAS 2.
- SRT and RIST need `ffmpeg-full`.
- OBS integration uses obs-websocket; there is no native OBS plugin.
- The Studio's web server listens on 127.0.0.1 unless you start with `--ui-expose`.
- Listener statistics from Icecast/SHOUTcast servers and timed events are not built yet.
