<p align="center">
  <img src="assets/icon.png" width="128" height="128" alt="SpaleVoice">
</p>

<h1 align="center">SpaleVoice</h1>

<p align="center">
  <b>Talk, and it types. Ask, and it does it.</b><br>
  Voice dictation for Windows, with the cloud, your own server or a model on your computer,
  and an AI that works in your apps when you tell it to.
</p>

<p align="center">
  <a href="https://github.com/spixyy7/spalevoice/releases/latest"><b>Download</b></a>
  &nbsp;&middot;&nbsp;
  <a href="#using-it">Using it</a>
  &nbsp;&middot;&nbsp;
  <a href="#ai-control-test">AI control</a>
  &nbsp;&middot;&nbsp;
  <a href="#privacy">Privacy</a>
  &nbsp;&middot;&nbsp;
  <a href="#building-from-source">Build from source</a>
  &nbsp;&middot;&nbsp;
  <a href="LICENSE">MIT licence</a>
</p>

<br>

Press a shortcut, talk, and what you said is typed into whatever field has focus:
your editor, a browser bar, a chat box, anything.

You choose who does the listening:

- **A cloud model, with your own key.** OpenAI (`gpt-transcribe`, `gpt-4o-transcribe`,
  `gpt-4o-mini-transcribe`) or ElevenLabs Scribe. You pay the provider directly;
  SpaleVoice adds nothing on top.
- **Your own server.** Anything that implements OpenAI's
  `POST /v1/audio/transcriptions`. Save as many servers as you like, each under a
  name, and switch between them.
- **A model on your own computer.** Whisper (base, small, medium, large v3 turbo,
  and two Serbian fine-tunes), NVIDIA Parakeet or Cohere Transcribe, downloaded
  once from their publishers. Nothing leaves the machine and nothing is billed.

It keeps hearing you while music plays: a voice detector on your computer tells a
voice from a song, and what the computer plays itself is taken out of the microphone.

There is also **[AI control](#ai-control-test)**, a test that is off until you switch it
on: say "go to the next video" or "turn it down", and Claude, ChatGPT or an AI of your
choice does it, with your own plan or key. It asks before it sends, deletes or does
anything else risky, unless you tell it not to.

No SpaleVoice account, and nothing is sent to us. It is free and
open source under the [MIT licence](LICENSE).

## Download

Installers are on the [releases page](https://github.com/spixyy7/spalevoice/releases).
Run `SpaleVoice_<version>_x64-setup.exe`; it installs for your Windows user only
and needs no administrator rights. Each release lists the installer's SHA-256.

- The installer is not code-signed. If Windows shows *Windows protected your PC*,
  choose **More info**, then **Run anyway**.
- For a new version press **Check for updates** in Settings → App: it looks at the
  releases page, and one more press downloads the new installer, checks that it
  arrived whole and runs it. Running an installer over the old version yourself does
  the same. Your settings, keys, history and models stay. Nothing is looked for or
  installed without the press.
- Everything AI control needs on this computer is in the installer, except the AI
  itself. That is most of its size; switched off, it does not run.

Windows 10 or 11, 64-bit. WebView2 comes with Windows 11; the installer fetches it
on Windows 10 if it is missing.

## Using it

1. On first start, a short setup asks for the interface language, an API key
   (skip it if you will use a local model or your own server) and a model.
2. Press **Ctrl+Alt+K** anywhere, talk, and press it again. The bubble opens and
   the start sound plays once the microphone is really listening, so nothing said
   while Windows wakes the device is lost.
3. The text appears where your cursor is. It is pasted through the clipboard, and
   whatever you had copied is put back afterwards. If the window will not take the
   text, it stays on the clipboard and a notification says so.
4. **Esc** while dictating throws the whole dictation away, including what was
   already typed. Esc is only taken while you dictate; the rest of the time it
   belongs to whatever you are using.

Everything else is in Settings (click the tray icon). The search box at the top
finds a setting by name.

- **Home**: whether dictation is ready, the model in use, the microphone, the
  dictation language (Auto, Serbian, English or Chinese) and what you dictated last.
- **Dictation**: toggle or hold-to-talk, stop after silence, microphone
  sensitivity, custom vocabulary (names and words the model keeps getting wrong),
  carrying context between phrases, noise suppression.
- **Music and talk in the room**: a small voice detector (Silero VAD, on your computer)
  tells a voice from music, so a sentence ends when you stop speaking and not when the
  song does. What this computer plays itself is taken out of the microphone first;
  switch that off under Dictation to dictate what comes out of the speakers. Somebody
  singing or speaking on another device is still a voice.
- **Text**: type the text in, only copy it, or show it in a popup first. Remove
  filler words: the built-in list (uh, um, hmm, a filler "like", the "..." a model
  writes where you paused) and your own words, added as tags. "I like it" and
  "looks like rain" stay. No punctuation: only the words, without commas,
  periods, question marks, quotes or other marks (numbers such as 3.14 and 10:30
  stay whole). Add a space or press Enter after, a notification per dictation,
  and the sounds (Minimal, Zen, Bell, Chime or Click, with a volume).
- **Models**: models on this computer (download, delete, repair) and cloud models
  with their keys and your own servers.
- **Shortcuts**: see below.
- **Bubble**: the small floating button that shows what is happening. Size,
  screen, position, always on top, fade when idle.
- **AI control** (a test, off by default): say what you want done and an AI does
  it, in the app in front or in another one you name. See below.
- **History**: what you dictated, kept on this computer only, one line per entry
  (click to open it). Can be turned off.
- **App**: interface language (English, Serbian, Chinese), theme, start at login,
  launch minimised, the launch screen, pause while a full-screen app is in front,
  a counter of how much audio you sent and what the provider reported it cost.

### Shortcuts

There are four actions: **Start / Stop recording**, **Show / Hide bubble**,
**Pause / Resume** and **Cancel what I am saying**. AI control has its own three, on
its page, which work only while it is on. Each can have several
shortcuts, added with **Add shortcut**, and any of them works.

- A shortcut is a key combination with Ctrl, Alt or Shift, or a spare mouse
  button: Mouse 4 and Mouse 5 on their own, the right and middle buttons with a
  modifier. A bare key is refused, because it would fire every time you typed it.
- A shortcut can be pressed more than once in a row: 2×, 3× and so on. A row of
  presses does one thing, so Ctrl+K can start and stop while 2× Ctrl+K cancels. A
  single press waits a moment only when a longer row is bound on the same keys.
- The same keys at the same count cannot do two things; the field names the
  action that already has them.
- **Profiles** are tabs above the list. Each profile keeps its own set of
  shortcuts and a click on a tab puts its set in use. **+** makes a new profile
  from a copy of the one in use; it can be renamed (or double-clicked) and
  deleted.
- In hold-to-talk mode, holding the bubble or a mouse-button shortcut is a real
  hold: let go and the dictation ends. Keyboard shortcuts still toggle.

### AI control (test)

Off until you switch it on in Settings → AI control. Then press **Ctrl+Alt+J** in
an app, say what you want done, and press it again. An AI does it in that app, or
goes to the one you name, and answers in a sentence. A pill at the top middle of
the screen shows what is going on: listening, thinking, working, a question with
**Decline**, **Always allow** and **Allow** and the seconds left to answer (silence is a
no), and the first two lines of the reply for five seconds; move the mouse over it to
read all of it. Its square stops everything, and so does **Esc** pressed twice.

With **Keep listening** on you press the shortcut once and just talk:

- Switch on **Real-time commands** to keep listening through long pauses. After about
  320 ms of quiet, SpaleVoice sends the phrase for transcription. Speak again
  even while Claude, ChatGPT or another AI is working. A new recognized
  command interrupts the running task. Actions already
  taken stay in effect. The microphone stays open for local speech detection.
  Silence alone starts no upload. Transcription and model response times vary.
- Turn off Real-time commands to choose a pause of 1, 2 or 3 seconds and
  let the running request finish first. This mode ends after five idle minutes.
- On its own, the word "stop" stops what is running (so do "stani", "prekini",
  "停止" and a few more), and "stop listening" ends listening. So do the shortcut
  pressed again, the ✕ on the pill and starting a dictation.
- A question can be answered out loud: "allow", "always allow" or "decline" ("dozvoli",
  "uvek dozvoli" and "odbij" where Serbian is recognised, "允许", "始终允许" and "不允许"
  in Chinese). A plain "yes" or a greeting is not an allow, and whoever says both gets a
  no. What was spoken before the question could be read is not taken as an answer.
- The letter on the pill lights up while you are being heard.

Whenever it listens, the microphone on the pill mutes it, and so does
**Ctrl+Alt+M**. **Ctrl+Alt+X** stops what the AI is doing, or the listening when
it does nothing. Both work only while it listens or works, and both can be changed.

The seeing and pressing is done by
[Freefall for Windows](https://github.com/spixyy7/freefall-windows), our version of the
open-source [Freefall](https://github.com/walidboulanouar/freefall). It comes with
SpaleVoice, in the folder `freefall` beside it, with a Python of its own; there is
nothing to install. The AI is yours: Claude Code or Codex signed in on this computer,
or an API key. **Check** on the page says what is missing.

- **Which AI**: Claude, ChatGPT, or one of **My AIs**. Each keeps its own model,
  thinking effort and key, and finds them as you left them when you come back to it,
  also after SpaleVoice was closed or a new version was installed.
  - **Claude** runs on the *CLI* or on an *API key*, **ChatGPT** on either of them or on
    *your plan*. The CLI is Claude Code or Codex as it is set up and signed in on this
    computer. *Your plan* is the same Codex with a **Sign in** button: it starts Codex's
    own sign-in, on OpenAI's page in your browser, and SpaleVoice sees nothing of it.
    Claude has no such button, because Anthropic does not let other apps offer a sign-in
    with a Claude plan; sign in to Claude Code itself, in a terminal. ChatGPT's list of
    models is the one your plan has. With a key you pay by use; ChatGPT then does not
    need Codex, and Claude still needs Claude Code.
  - **My AIs** is a list you fill yourself: as many as you like, each with a name, the
    maker (Gemini, OpenAI, Anthropic, OpenRouter, DeepSeek, Vercel AI Gateway, Ollama,
    LM Studio, or your own server in OpenAI's format), a model and a key. The pencil
    renames or changes one, the bin removes it, and a click puts it in use. A server
    that is not on this computer needs an `https://` address, because pictures of the
    screen go there. A model that cannot look at pictures works badly here.
- **ChatGPT speed** appears when ChatGPT runs through Codex. *Auto* follows
  Codex, *Standard* requests regular processing, and *Fast* requests faster
  processing on supported models. Fast may use more of your plan. Changing
  speed keeps your model and thinking effort.
- With whole-screen control, short requests such as "open Brave"
  and "scroll down" can run locally. SpaleVoice can also open YouTube, Google
  and Gmail in a supported default browser when your app and action settings
  allow it. A longer request such as "open YouTube and find a song" goes to
  the selected model.
- **Thinking effort**: how long the AI thinks, from *Low* to *Max*, or *Auto*. More
  helps with harder requests; it is slower and uses more of your plan or money. How
  far it goes depends on the AI and the model, and some have no such setting.
- **What it remembers**: say "remember that…" (who somebody is, how you want something
  done) and it keeps a note and uses it the next time; "forget…" takes one away. The
  notes are a list on the page, to read, change, add to and remove. When it wants to
  keep something you did not ask for, the pill shows the note and asks first, because
  the idea can come from something on the screen.
- **How much of the screen**: *One app* shows it only the app it is in. *Whole
  screen* shows it everything on the screen that app is on, other windows and
  notifications included.
- **Where it acts**, with the whole screen: *One app at a time* presses and types in
  the app it is in, in the background, and your mouse stays yours. *Anywhere* works
  on the whole screen as you do, the taskbar and Windows' own settings included, and
  goes to other apps without asking. The limits below
  still hold. It does not click in or type into the apps on the never list or
  SpaleVoice itself, and does not press SpaleVoice's shortcuts. A click on a
  window behind brings that window to the front first, so that what a button says
  can be checked before it is pressed. It types nothing into a password field.
- **Your mouse and its arrow**: you can both work at the same time. In a browser, and
  in programs built on one (Discord, Spotify, VS Code), it does not touch your pointer
  at all: it stays where it is and looks as it did, with the AI's arrow on or off.
  Elsewhere Windows has only one pointer, so *Anywhere* takes it for the few
  milliseconds of a click and puts it back; dragging there, or opening a menu that only
  shows under a mouse, needs it for a moment longer. There is one keyboard: if you
  click or type in the middle of a step, it looks again and repeats it.
- **Sound volume**: "turn it up", "set the volume to 40", "mute". It belongs to
  Windows, not to an app, so the AI can change it wherever it acts.
- **Which apps**: any app, or only the ones you list. The **never** list wins over
  everything and starts with password managers and terminals. What these lists
  keep out is black in the picture of the whole screen too.
- **Pictures**: off, it gets only the names and contents of the controls of the app
  it is in. The whole screen needs them on.
- **Arrow**: flies to where the AI is about to press, scroll or drag, a moment before
  it does, waits there while the AI thinks, and gets a check mark when the
  request is done. The AI does not see it, and neither do screenshots. Six colours to
  pick from, and up to six of your own: **+** adds one, the × on it removes it. On
  unless you switch it off.
- **Orange frame**: the one Windows draws around what is being captured. Off unless
  you want to see it; Windows 10 always draws it.
- **Go to other apps**: "open the calculator", "go to Chrome". It brings the app to
  the front or opens it from the Start menu. When it wants to go to one you did not
  name, the pill asks you first, unless it acts anywhere.
- **What it may do**: press, type, use keys and scroll, each on its own switch.
  Scrolling includes swiping: "next video", "swipe left" drag the way a finger does.
- **Risky steps**: sending, deleting, paying, going to an app you did not name, and
  other risky steps (closing things, shortcuts, what it cannot tell is harmless) are each
  *Ask me*, *Always allow* or *Never*. Paying starts as *Never*, the others as *Ask
  me*. **Always allow** on the pill, or said out loud, sets the same thing: from then
  on that kind of step is not asked about, until you change it on the page. Passwords
  and signing in are always left to you, and so are the apps on the never list.
- **Longest time** for one request: 1, 2 or 5 minutes.

Risky steps are recognised by what a button is called, so a badly named one can
slip past, and the AI can misunderstand you. Start with something small and stay
at the computer.

### Your own server

Settings → Models → Cloud → **Your own server**. Saved servers are a list:
**Add server** opens a new one, the pencil edits one, and a click on a server
puts it in use.
Each has four fields:

- **Name**: what you call it. Left empty, the list shows the address's host.
- **Address**: where the server is, for example `http://192.168.1.20:8000/v1`.
  Each phrase is sent to `<address>/audio/transcriptions`. An address without a
  path gets `/v1`, and one without `http://` or `https://` gets `http://`.
- **Model name**: what the server expects in the `model` field. Left empty,
  `whisper-1` is sent.
- **Key**: only if the server asks for one. It is sent as a bearer token.

The server has to take OpenAI's request, a multipart upload with `file`, `model`,
`response_format=json`, `temperature` and, when set, `language` and `prompt`, and
answer with JSON that has a `text` field.

**Its models.** When the server lists its models at `<address>/models` (OpenAI's
`{ data: [{ id }] }`), the panel shows them under the server, and a click puts
one in use, so the model name is chosen rather than typed. A server that also
sends a `label` per model gets its own names shown, and one that marks a model
`default: true` shows it under **Server's choice**, which sends `default` and lets
the server decide. The Model name field suggests the same names while you type.
The list is read again while Settings is open (when the window comes forward,
every 20 seconds and after each Check), so a model added to or taken off the
server appears or goes by itself. A model in use that the server no longer lists
stays in the list, marked, until you choose another.

**Check** sends the server one second of silence asking for `verbose_json` and
says which model answered, because a server may answer a model name it does not
have with another model. The line goes amber when the model that answered is not
the one asked for. Saving a server, or putting one or one of its models in use,
checks it by itself. A server that does not name the model in its answer is
compared with its list instead, and one with neither is said to have answered.

### Models on this computer

Whisper models run on whisper.cpp, which arrives (about 8 MB) with the first
Whisper model you download. Parakeet and Cohere Transcribe bring their own
engine, sherpa-onnx. Models are kept in `%APPDATA%\spalevoice\models`.

Whisper models and whisper.cpp that are already somewhere on your computer are
found by themselves: at every start SpaleVoice looks through your drives in the
background and lists what it finds. **Search now** looks again.

## Privacy

SpaleVoice has no account, no telemetry, no crash reporting and no server of
ours. What it sends, it sends only to the places below.

- **A cloud model**: each recorded phrase goes to the provider you picked
  (OpenAI or ElevenLabs), with your key, together with your custom vocabulary
  and, when *Carry context* is on, what you said just before. With an OpenAI
  model in use, Settings also asks OpenAI, at most once a minute, whether the key
  still works (it reads OpenAI's list of models); no audio goes with it.
- **Your own server**: each recorded phrase, with the same vocabulary and
  context, goes to the address you entered and nowhere else. Settings also reads
  the list of models of the server in use while it is open (every 20 seconds while
  visible), and **Check** (or saving a
  server, or putting it or one of its models in use) sends it one second of
  silence; nothing of yours goes with either.
- **A local model**: your voice is not sent anywhere. Models and engines are
  downloaded from their publishers (Hugging Face and GitHub) only when you ask.
  Once a day SpaleVoice asks those publishers whether a newer copy of what you
  downloaded exists, and fetches it if so.
- **AI control**, when you switch it on and only after its own shortcut: your words
  are recognised the same way as dictation, and then go to the AI you picked
  there, together with its notes (*What it remembers*) and what the app it works in shows: the names and contents of its
  controls and, unless you switch pictures off, pictures of it. With *Keep
  listening* the microphone stays open until you end it or mute it: the quiet stays
  on this computer, and everything that sounds like speech is recognised and sent
  like a request, also when you were talking to somebody else. With *One app*
  nothing else on the screen is included. With *Whole screen* the pictures hold
  everything on that screen, without the apps your lists keep out. With *Anywhere*
  the app it works in is whichever one is in front, the Start menu and Windows'
  settings included. How loud the sound is set goes along too. When it asks for
  an app that is not found, or for the one it is in already, it gets the names of
  the open apps it may use. The request and the reply are not put in History, and
  the log has only their length and the names of the apps it was in. **Check** asks
  Claude Code or Codex whether it is signed in, or the AI's maker whether your key
  works; the list of models comes from the same place. A short answer to a question
  is sent to be recognised with a recording of the question in front of it, which
  is how "allow" is told apart from "hello". When a server of your own does not
  answer, the same recording is sent to it again, three times at most.
- **Check for updates**, when you press it: asks GitHub which release of SpaleVoice is
  the newest, and downloads it from there if you press again.
- The search for models already on your computer only reads your drives. Nothing
  about them is sent.
- Your keys are kept in `%APPDATA%\spalevoice\.env` on your computer, each saved
  server's and each AI's key on a line of its own. They are never shown to the
  interface and never written to the settings file. AI control's key is handed only
  to the program that talks to that AI. The notes are in the settings file.
- Settings, history and the spend counter live in `%APPDATA%\spalevoice`.
- A log, `boot.log` in the same folder, records what the app did, including the
  title of each window it typed into, and any crash. It stays on your computer.

## How it works

```
shortcut / bubble / tray ──► shell (Rust) ──► hidden engine window (React)
                                               │  microphone + voice detection
                                               ▼
                             one phrase ──► WAV ──► shell
                                               │  cloud provider, your server or local model
                                               ▼
                             text ──► shell ──► typed into the focused window
```

- `src-tauri/` is the Tauri 2 shell in Rust: windows, tray, shortcuts and mouse
  buttons, typing into other programs, transcription, local models, settings.
  `src-tauri/README.md` explains the parts WebView2 does not do on its own
  (microphone, a window that never takes focus, dragging frameless windows) and
  the installer.
- `src-tauri/src/agent.rs` is AI control: it starts `freefall talk` for the app in
  front, hands it the request and the limits, and ends it with everything it
  started. `agent_apps.rs` finds, opens and brings forward the app it is sent to.
  The program itself is the folder `freefall` next to `SpaleVoice.exe`, made in
  [freefall-windows](https://github.com/spixyy7/freefall-windows).
- `src/renderer/engine/vad.ts` is the voice detector: Silero VAD written out in
  TypeScript, with its weights in `silero-vad.bin`, so it needs no runtime.
- `src/renderer/` is the interface in React: the engine (microphone, voice
  detection, noise suppression), the bubble, Settings, the first-run setup, the
  launch splash, the popup and AI control's pill. Each window is the same bundle with a different
  `?role=`.
- `src/shared/` holds the types both sides agree on, the interface words in three
  languages, the model list and the shortcut rules.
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

`npm run build` first fetches Freefall for Windows into `src-tauri/freefall`: one
release, named in `scripts/get-freefall.mjs` together with its SHA-256. To pack one you
built yourself, run `node scripts/get-freefall.mjs <folder>` and then
`cargo tauri build` in `src-tauri`. A dev build has no such folder beside it and uses
the `freefall` on your PATH, or the one set under AI control.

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
| `SPALEVOICE_SERVER_KEY` | Key for the server in use, if it asks for one |
| `SPALEVOICE_SERVER_KEY_<ID>` | Key of each saved server, by its id; Settings writes these |

The servers themselves are not keys. They are settings, kept in
`%APPDATA%\spalevoice\config.json` as `servers` (each with `id`, `name`, `url`
and `model`) and `serverId`, the one in use.

A `.env` changed while the app runs is picked up without a restart.

## Tests

```sh
npm run build:renderer           # once: the shell's tests need src-tauri/dist
npm run typecheck
npm test                         # the engine, voice detection, sounds, models, shortcuts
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
- `cargo test --locked pill_gallery -- --ignored` (in `src-tauri`) draws every
  state of the bubble into `target/pill-gallery.bmp`.

## Licence

MIT, see [LICENSE](LICENSE). Third-party components and the local models keep
their own licences, listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
