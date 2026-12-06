# SpaleVoice

Voice dictation for Windows. Press a hotkey, talk, and what you said is typed into
whatever field has focus: your editor, a browser bar, a chat box, anything.

You choose who does the listening:

- **A cloud model, with your own key.** OpenAI (`gpt-transcribe`, `gpt-4o-transcribe`,
  `gpt-4o-mini-transcribe`) or ElevenLabs Scribe. You pay the provider directly;
  SpaleVoice adds nothing on top.
- **Your own server.** Anything that implements OpenAI's
  `POST /v1/audio/transcriptions`, at an address you enter.
- **A model on your own computer.** Whisper (base, small, medium, large v3 turbo,
  and two Serbian fine-tunes), NVIDIA Parakeet or Cohere Transcribe, downloaded
  once from their publishers. Nothing leaves the machine and nothing is billed.

No account, no licence key, no sign-in. It is free and open source under the
[MIT licence](LICENSE).

## Download

Installers are on the [releases page](https://github.com/spixyy7/spalevoice/releases).
Run `SpaleVoice_<version>_x64-setup.exe`; it installs for your Windows user only
and needs no administrator rights. A new version is installed by running its
installer over the old one. The app does not update itself.

Windows 10 or 11, 64-bit. WebView2 comes with Windows 11; the installer fetches it
on Windows 10 if it is missing.

## Using it

1. On first start, a short setup asks for the interface language, an API key
   (skip it if you will use a local model) and a model.
2. Press **Ctrl+Alt+K** anywhere, talk, and press it again. The text appears where
   your cursor is.
3. **Esc** while recording throws the whole dictation away, including what was
   already typed.

Everything else is in Settings (click the tray icon):

- **Home**: whether dictation is ready, the microphone, the language.
- **Dictation**: toggle or hold-to-talk, auto-stop, noise suppression, microphone
  sensitivity, your own word list.
- **Text**: type it in, copy it to the clipboard, or show it in a small window;
  add a space or press Enter after.
- **Models**: cloud models and keys, your own server, local model downloads.
- **Shortcuts**: any key combination, or a spare mouse button (Mouse 4 / Mouse 5
  on their own; right and middle click with a modifier). On a mouse button,
  hold-to-talk is a real hold.
- **Bubble**: the small floating button that shows what is happening. Size,
  screen, position, always on top, dim when idle.
- **History**: what you dictated, kept on this computer only (can be turned off).
- **App**: interface language (English, Serbian, Chinese), theme, start with
  Windows, sounds, pause while a full-screen app is in front.

### Your own server

Settings → Models → Cloud → **Your own server** has three fields:

- **Address**: where the server is, for example `http://192.168.1.20:8000/v1`.
  Each phrase is sent to `<address>/audio/transcriptions`. An address without a
  path gets `/v1`, and one without `http://` or `https://` gets `http://`.
- **Model name**: what the server expects in the `model` field. Left empty,
  `whisper-1` is sent.
- **Key**: only if the server asks for one. It is sent as a bearer token.

The server has to take OpenAI's request, a multipart upload with `file`, `model`,
`response_format=json`, `temperature` and, when set, `language` and `prompt`, and
answer with JSON that has a `text` field.

## Privacy

- With a cloud model, each recorded phrase is sent to the provider you picked,
  with your key, and nowhere else.
- With your own server, each recorded phrase is sent to the address you entered,
  and nowhere else.
- With a local model, your voice is not sent anywhere. Once a day SpaleVoice asks
  the publisher of each model you downloaded (Hugging Face or GitHub) whether a
  newer copy exists, and fetches it if so.
- Your keys are kept in `%APPDATA%\spalevoice\.env` on your computer. They are
  never shown to the interface and never written to the settings file.
- Settings, history and usage live in `%APPDATA%\spalevoice`. Downloaded models
  live in `%APPDATA%\spalevoice\models`.
- SpaleVoice has no telemetry, no crash reporting and no account.

## How it works

```
hotkey / bubble / tray ──► shell (Rust) ──► hidden engine window (React)
                                             │  microphone + voice detection
                                             ▼
                           one phrase ──► WAV ──► shell
                                             │  cloud provider or local model
                                             ▼
                           text ──► shell ──► typed into the focused window
```

- `src-tauri/` is the Tauri 2 shell in Rust: windows, tray, hotkeys, typing into
  other programs, transcription, local models, settings. `src-tauri/README.md`
  explains the parts WebView2 does not do on its own (microphone, a window that
  never takes focus, dragging frameless windows) and the installer.
- `src/renderer/` is the interface in React: the engine (microphone, voice
  detection, noise suppression), the bubble, Settings, the first-run setup, the
  launch splash and the transcript window. Each window is the same bundle with a
  different `?role=`.
- `src/shared/` holds the types both sides agree on, the interface words in three
  languages, the model list and the hotkey rules.
- `src/native/bridge-init.js` is the small script that gives every window
  `window.spaleVoice`, which forwards each call to the shell.

## Building from source

You need Node.js 22.18 or newer, Rust (stable, MSVC) and the Tauri CLI
(`cargo install tauri-cli --version "^2"`).

```sh
npm install
npm run dev        # Vite on the first free port from 5190, then `cargo tauri dev`
npm run build      # the interface into src-tauri/dist, then the installer
```

`dev.bat` does the same as `npm run dev` by double-click. The installer lands in
`src-tauri/target/release/bundle/nsis/`.

The dev binary is called `spalevoice-shell.exe` so that scripts which stop
processes by name never touch an installed `SpaleVoice.exe`. Both use the same
`%APPDATA%\spalevoice` folder, so a dev build sees your real settings and keys.

### Keys without the setup screen

The app reads keys from `.env` files, highest priority first:
`%APPDATA%\spalevoice\.env` (what Settings writes), a `.env` next to the app, then
the process environment.

| Name | Meaning |
|---|---|
| `OPENAI_API_KEY` | OpenAI key |
| `OPENAI_BASE_URL` | Where the OpenAI models' requests go (default `https://api.openai.com/v1`) |
| `ELEVENLABS_API_KEY` | ElevenLabs key, for Scribe |
| `SPALEVOICE_SERVER_KEY` | Key for your own server, if it asks for one |

The address and model name of your own server are not keys. They are settings,
kept in `%APPDATA%\spalevoice\config.json` as `serverUrl` and `serverModel`.

A `.env` changed while the app runs is picked up without a restart.

## Tests

```sh
npm run typecheck
npm test                         # the engine, voice detection, sounds, models, hotkeys
cd src-tauri && cargo test       # the shell
```

`cargo test` writes nothing into your real profile when `APPDATA` and
`LOCALAPPDATA` point at a scratch folder, which is the safe way to run it on a
computer where SpaleVoice is installed.

Other scripts:

- `npm run probe` sends one recording to the configured provider and prints the
  answer, to check a key and a model.
- `npm run bench:stt` compares models on a folder of recordings.
- `node scripts/preview.mjs settings` draws a window with made-up data and saves a
  picture of it, for working on the interface without starting the app.

## Licence

MIT, see [LICENSE](LICENSE). Third-party components and the local models keep
their own licences, listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
