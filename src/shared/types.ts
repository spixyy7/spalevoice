// ─── Shared types ────────────────────────────────────────────────────────────

import type { UiLang } from './i18n';
import type { MissingKey, ModelProvider } from './models';
export type { UiLang } from './i18n';
export type { MissingKey, ModelProvider } from './models';

/** Visual state of the floating bubble + engine. */
export type VoiceBubbleState = 'idle' | 'recording' | 'processing' | 'success' | 'error';

/** The dictation language. 'sr-en' = auto-detect (let the model decide);
 *  anything else is the ISO code of a language in shared/languages.json, sent
 *  to the model as a hint for higher precision. Which of them a model hears is
 *  `supportFor` in shared/languages.ts. */
export type DictationLang = string;

/** Result of a transcription round-trip. */
export interface TranscribeResult {
  text: string;
  error?: string;
  /** What the provider says this call cost, when it reports it. Most report no
   *  cost at all, and then there is none here either. */
  usage?: { seconds?: number; cost?: number };
}

/** Running spend and volume. Transcription is billed per minute of audio, so
 *  without this the only way to know what dictation costs is to open the
 *  provider's dashboard. Counting starts at `since` and is resettable. */
export interface UsageStats {
  since: number;      // epoch ms
  segments: number;   // API calls made
  seconds: number;    // audio seconds sent
  cost: number;       // USD, summed from the provider's own figure
  chars: number;      // characters of text produced
}

/** Result of a text-injection attempt. */
export interface InjectResult {
  ok: boolean;
  error?: string;
  /** How many characters actually reached the field. NOT the length of the text
   *  handed in — injection normalises and collapses whitespace first — and it is
   *  the only honest number to count backspaces from when a dictation is
   *  cancelled and has to be taken back out. */
  typed?: number;
}

/** State pushed engine→main→bubble. */
export interface VoiceState {
  state: VoiceBubbleState;
  error?: string;
  /** With an error: only this phrase is lost, and the microphone is still open. */
  live?: boolean;
}

/** Public, secret-free config snapshot the renderer is allowed to see. The raw
 *  API key NEVER crosses the bridge — only `hasKey`. */
export interface PublicConfig {
  hasKey: boolean;
  /** Status from free key metadata and ordinary dictation; never a paid probe. */
  apiStatus?: 'unknown' | 'key_valid' | 'check_unavailable' | 'working' | 'invalid_key' | 'quota_exceeded' | 'rate_limited'
    | 'access_denied' | 'network_error' | 'service_error' | 'request_error';
  /** ElevenLabs is a separate vendor with a separate key — a Scribe model is
   *  unusable without it even when the OpenAI key is set. */
  hasElevenKey: boolean;
  /** The person's own server has an address. The address itself is a setting
   *  (`serverUrl`); this is only whether there is one to send to. */
  hasServer: boolean;
  /** A key is saved for that server. Optional: most servers on a local network
   *  ask for none. */
  hasServerKey: boolean;
  /** What the SELECTED model still needs, or null when it can run: a vendor's
   *  key, or — `'server'` — an address for the person's own server.
   *
   *  The engine has to ask this rather than work it out from `hasKey`, which is
   *  what it used to do: it refused to open the microphone without an OpenAI
   *  key, so Scribe was unreachable for anyone who had pasted an ElevenLabs key
   *  instead, and a model running entirely on the person's own computer was
   *  gated behind paying a vendor. Main knows the model and both keys; nobody
   *  else has to guess. */
  missingKey: MissingKey;
  model: string;
  /** Where the audio for the selected model goes, in one word. */
  provider: ModelProvider;
  hotkey: string;
  lang: DictationLang;
  micId: string;
}

/** The window-role query param: ?role=engine|bubble|settings|popup|splash|… */
export type WindowRole = 'engine' | 'bubble' | 'settings' | 'popup' | 'agent' | 'splash' | 'onboarding';

/** What the launch splash is waiting on. Reported honestly — it never shows
 *  progress the app hasn't actually made.
 *    boot    — main is up, the engine renderer created but not loaded
 *    engine  — the engine renderer has mounted and owns the microphone
 *    ready   — everything is wired
 *    dismiss — the window is being torn down; play the exit now
 *  'ready' and 'dismiss' are separate because they are hundreds of milliseconds
 *  apart: the engine typically reports ready at ~250ms but the splash is held
 *  to MIN_VISIBLE_MS. Collapsing them makes the plate fade out early and then
 *  sit there invisible. */
export type SplashPhase = 'boot' | 'engine' | 'ready' | 'dismiss';

// ─── User settings (premium utility) ─────────────────────────────────────────
// The full, secret-free preference tree persisted to <userData>/config.json.
// UserSettings is the MASTER; PublicConfig above is a lightweight projection of
// it (+ hasKey) that the engine/bubble windows consume — those keep using
// getConfig() unchanged, so the dictation pipeline is never disturbed.

export type ThemePref = 'system' | 'light' | 'dark';
/** toggle = click once / click again · hold = hold to talk.
 *  There is deliberately no 'ptt': true global push-to-talk needs a native
 *  key-up hook Electron's globalShortcut cannot provide, and the old 'ptt'
 *  option silently behaved like 'hold'. A control that lies about what it does
 *  is worse than one that isn't there. */
export type RecordingMode = 'toggle' | 'hold';

/** VAD trigger sensitivity. Low = only clear speech opens a segment (noisy room);
 *  High = a quiet voice or a distant mic still registers. */
export type MicSensitivity = 'low' | 'medium' | 'high';

/** How hard the app cleans the room out of the audio before the model hears it.
 *  This is SpaleVoice's own spectral denoiser, not the browser's — the browser
 *  chain is tuned to make a phone call intelligible and measurably costs
 *  recognition accuracy, which is why it is no longer offered.
 *    off    — raw. Correct in a quiet room, and the best a model can be given.
 *    light  — gentle subtraction. Removes steady hum, fans and hiss; a clean
 *             recording comes out of it essentially unchanged.
 *    strong — for a genuinely noisy room. Takes more of the noise and, with it,
 *             a little of the quietest speech. */
export type NoiseSuppression = 'off' | 'light' | 'strong';
/** Which family the three cue sounds are drawn from. Every family answers
 *  all three cues and keeps the same grammar — start rises, stop falls,
 *  confirm is brighter than both — so this changes the voice, never the
 *  meaning.
 *    bridge — legacy storage key for the current Spale pitch-glide signal.
 *    spale  — the struck-glass bell the product shipped with.
 *    chime  — the same bell, opened out: longer tails, a wetter room.
 *    click  — almost pitchless and gone in a tenth of a second. */
export type CueSound = 'minimal' | 'zen' | 'spale' | 'chime' | 'click';
/** What happens with the transcript: type it in / copy it / show a popup first. */
export type OutputMode = 'insert' | 'clipboard' | 'popup';
export type CloudPosition = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right' | 'custom';

/** Which monitor the bubble lives on.
 *  `'primary'` — the main screen, whichever one Windows currently calls main.
 *  `'cursor'`  — wherever the mouse is at the moment it is placed.
 *  a number    — one specific display's id. Ids are not stable across reboots,
 *                so `cloudDisplayKey` fingerprints the same monitor by geometry
 *                and is used when the id no longer resolves. */
export type CloudDisplay = 'primary' | 'cursor' | number;

/** What this computer actually is, asked before offering to run a model on it. */
export interface SystemCheck {
  platform: string;
  arch: string;
  cpuName: string;
  cpuCores: number;
  totalRamGb: number;
  freeRamGb: number;
  /** Undefined when the filesystem would not say. */
  freeDiskGb?: number;
  modelsDir: string;
}

export interface ModelDownloadState {
  percent: number;
  receivedBytes: number;
  totalBytes: number;
  /** Downloaded; an archive is being unpacked. Cannot be cancelled. */
  unpacking?: boolean;
}

/** A model in the catalogue, with everything the panel needs to decide what to
 *  offer: whether it is here, whether it is whole, and whether this machine
 *  could run it if it were. */
export interface LocalModelInfo {
  id: string;
  name: string;
  bytes: number;
  minRamGb: number;
  note: string;
  installed: boolean;
  /** Set when the copy we found is not ours — already on the computer from a
   *  whisper checkout, the Python package, or a folder of weights. Shown, and
   *  never offered for deletion: it is not ours to remove. */
  foreignPath?: string;
  /** Present but the wrong size — offered as a repair, not a download. */
  damaged: boolean;
  enoughRam: boolean;
  enoughDisk: boolean;
  state: ModelDownloadState | null;
  /** The download under way is a newer version replacing our copy, started by
   *  the program's daily check rather than by a button. */
  updating?: boolean;
  /** Which program runs it. `whisper` needs the engine row above the list;
   *  `sherpa` (Parakeet, Cohere) brings its own engine with the download. */
  engine?: 'whisper' | 'sherpa';
}

/** The walk over every fixed drive for models and an engine kept anywhere on
 *  the computer — the slow, complete answer to "I am sure I have it". */
export interface ScanStatus {
  running: boolean;
  /** Folders visited: counting up while running, the final count afterwards. */
  folders: number;
  /** When the last walk finished (epoch ms), or null when there has never been one. */
  at: number | null;
  /** The last walk hit its time limit before the last drive was over. */
  partial: boolean;
  /** Where whisper.cpp was found outside our own folder, if anywhere. */
  engine: string | null;
  /** How many of the catalogue's models were found outside our own folder. */
  models: number;
  /** ggml models on the computer that are not in the catalogue, by path. */
  others: string[];
}

/** One monitor, as the settings window needs to describe it. */
export interface DisplayInfo {
  id: number;
  /** The monitor's own name where Windows supplies one. Internal panels often
   *  report an empty string, so the UI must never rely on this alone. */
  label: string;
  primary: boolean;
  internal: boolean;
  bounds: { x: number; y: number; width: number; height: number };
  scaleFactor: number;
}

/** One server saved under Settings → Models. Its key, if any, is in .env. */
export interface SavedServer {
  id: string;
  /** What the person called it; empty shows the address's host. */
  name: string;
  url: string;
  model: string;
}

/** What checking a saved server found (`check_server` in transcribe.rs). A
 *  server can answer a model name it does not know with another model, and
 *  dictation's short reply never says which one ran; the check asks.
 *  - match: the model that ran is the one asked for
 *  - other: another model ran
 *  - listed / unlisted: the reply did not name the model; the name is / is
 *    not on the server's list of models
 *  - silent: the server answered and said nothing about its models
 *  - failed: no transcript; `error` says why */
export interface ServerCheck {
  verdict: 'match' | 'other' | 'listed' | 'unlisted' | 'silent' | 'failed';
  asked: string;
  answered?: string;
  listed?: string[];
  /** The test clip, there and back. */
  ms: number;
  error?: string;
}

/** One model a server lists at `/models`. `label` and `default` are sent by
 *  servers that have them (chen-stt); others give only the id. */
export interface ServerModel {
  id: string;
  label?: string;
  /** The model the server uses when it is asked for `default`. */
  default?: boolean;
}

/** A named set of shortcuts. An empty name is shown as "Default". */
export interface HotkeyProfile {
  id: string;
  name: string;
  hotkeys: {
    hotkeyToggleRecord: string[];
    hotkeyToggleCloud: string[];
    hotkeyPauseResume: string[];
    hotkeyCancel: string[];
    hotkeyAgent?: string[];
    hotkeyAgentMute?: string[];
    hotkeyAgentStop?: string[];
  };
}

/** Is Freefall here and the chosen AI signed in? `why` is a code. */
export interface AgentCheck {
  ok: boolean;
  why?: string;
}

/** A step that is hard to take back: asked about, allowed beforehand, or refused. */
export type AgentMay = 'ask' | 'always' | 'never';
export type AgentEffort = '' | 'low' | 'medium' | 'high' | 'xhigh' | 'max';

/** One of the person's own AIs. Its key is the host's to keep, by `id`. */
export interface OwnAi {
  id: string;
  name: string;
  /** As Freefall names it: `gemini`, `openrouter`, `ollama`… */
  maker: string;
  model: string;
  effort: AgentEffort;
  /** Where the server is, for an AI that runs on one's own. */
  address: string;
}

export interface AgentModel {
  id: string;
  name: string;
  about?: string;
  efforts?: string[];
}

export interface AgentModels {
  ok: boolean;
  why?: string;
  models?: AgentModel[];
}

/** What AI control's pill shows. */
export interface AgentPlate {
  phase: '' | 'starting' | 'listening' | 'thinking' | 'working' | 'question' | 'done' | 'failed' | 'stopped' | 'note';
  /** The program the AI is using, by its file name. */
  app: string;
  /** What was understood; while it is still being said, what there is so far. */
  heard: string;
  /** Said while the AI works on what is in `heard`. It is next. */
  next: string;
  /** The reply, when `phase` is `done`. */
  text: string;
  /** A code, or a program's own words, when it failed or was refused. */
  why: string;
  /** A conversation: the microphone stays open from one request to the next. */
  talk: boolean;
  /** The microphone is open, muted or not. */
  mic: boolean;
  muted: boolean;
  /** In a conversation: something is being said. */
  speaking: boolean;
  /** In a conversation: how the request before ended, while it listens for the
   *  next. `text` and `why` are then about that one. */
  after: '' | 'done' | 'failed' | 'stopped' | 'note';
  /** How many requests have ended. A new number is a new reply. */
  ends: number;
  /** `say`: the two words it can be answered with, while the microphone is open. */
  question: { id: string; what: string; seconds: number; always?: boolean; say?: [string, string, string?] } | null;
}

export interface UserSettings {
  // ── Voice input ──
  model: string;
  /** Your own server: where it is, as typed in Settings → Models. Used only
   *  while the model is `own-server`. Its key, when it has one, is a secret and
   *  lives in .env, not here. */
  serverUrl: string;
  /** The model name that server is asked for. Empty means `whisper-1`. */
  serverModel: string;
  /** Which of `servers` the two above were copied from; '' for none. */
  serverId: string;
  /** Every server the person saved, each under the name they gave it. */
  servers: SavedServer[];
  language: DictationLang;
  micId: string;
  recordingMode: RecordingMode;
  removeFillers: boolean;
  /** Whether the built-in filler lists apply while removeFillers is on. */
  fillerStock: boolean;
  /** The person's own filler words, removed wherever they stand. */
  fillerWords: string[];
  /** Keep the punctuation the model produced. Off strips it, for people who want
   *  bare words. (The model punctuates either way — this only decides whether we
   *  throw that away.) */
  autoPunctuation: boolean;
  /** Stop listening automatically after this many seconds of silence. 0 = never.
   *  In toggle mode you will eventually walk away with the mic still open. */
  autoStopSeconds: number;

  // ── Accuracy ──
  /** Names, jargon and product words the model keeps mangling. Sent to the model
   *  as vocabulary biasing (a word list, not an instruction). */
  customVocabulary: string;
  /** Feed the tail of the current session's transcript back as context, so the
   *  model sees continuity across VAD-split utterances. */
  contextCarryover: boolean;
  /** How hard to clean the room out of the audio before it is uploaded. Off by
   *  default — a quiet room needs nothing, and nothing is what a model likes
   *  best. Replaced `micProcessing`, which only switched the BROWSER's
   *  call-tuned chain on and hurt accuracy whichever way it was set. */
  noiseSuppression: NoiseSuppression;
  /** How much energy it takes to open a segment. Raise it in a noisy room, lower
   *  it for a quiet voice or a far-away mic. */
  micSensitivity: MicSensitivity;
  /** Take what this computer plays (music, a video, a call) out of the
   *  microphone, where the browser engine can. Off for somebody who dictates
   *  what comes out of the speakers. */
  removePcSound: boolean;

  // ── Floating cloud ──
  cloudEnabled: boolean;
  cloudAlwaysOnTop: boolean;
  cloudAutoHide: boolean;
  cloudSize: number;            // UI scale, 0.75 … 1.5 (1 = current size)
  cloudPosition: CloudPosition;
  /** Which monitor it lives on. Dragging the bubble to another screen writes
   *  this, so the pointer stays the authority and the setting only remembers. */
  cloudDisplay: CloudDisplay;
  /** Geometry fingerprint — "x,y,w,h" — of the chosen monitor, so the same
   *  physical screen is found again after a reboot renumbers the displays. */
  cloudDisplayKey: string;

  // ── Output behavior ──
  outputMode: OutputMode;
  pressEnterAfter: boolean;
  addSpaceAfter: boolean;
  desktopNotification: boolean;

  // ── Hotkeys ──
  // Each a list: an action can have several shortcuts, any of which does it.
  // A shortcut written `3x+…` takes that many quick presses (`Double+…`, how
  // 1.15.23 wrote 2, still reads). The first record shortcut is the one the
  // app names.
  hotkeyToggleRecord: string[];
  hotkeyToggleCloud: string[];
  hotkeyPauseResume: string[];
  /** Throw away the dictation in progress. Unlike the other three this one is
   *  held ONLY while recording — it defaults to Escape, and a global Escape the
   *  rest of the time would eat every dialog the person tries to close. */
  hotkeyCancel: string[];
  /** AI control: listen for a request. Held only while that is on. */
  hotkeyAgent: string[];
  /** Mute its microphone, and stop it. Held only while it listens or works. */
  hotkeyAgentMute: string[];
  hotkeyAgentStop: string[];
  /** Named sets of the shortcut lists above. The lists above are the
   *  active profile's; its entry here is kept up to date by the host. */
  hotkeyProfiles: HotkeyProfile[];
  hotkeyProfileId: string;

  // ── AI control ──
  // A spoken request carried out in the app in front, by an AI, through
  // Freefall. Off unless switched on. The lists hold program names ("Excel").
  agentEnabled: boolean;
  agentAi: 'claude' | 'chatgpt' | 'other';
  // Each AI keeps its own choices while another one is in use. An effort is
  // how long it thinks; '' leaves it to the AI. `cli` is the AI's own program
  // just as it is set up on this computer, `plan` the same program on the plan
  // one signs in with here, `key` an API key, which the host keeps.
  agentModel: 'haiku' | 'sonnet' | 'opus';
  agentEffort: AgentEffort;
  agentAccess: 'cli' | 'key';
  agentChatgptAccess: 'cli' | 'plan' | 'key';
  /** ChatGPT's model on the plan; '' leaves it to the plan. */
  agentChatgptModel: string;
  agentChatgptEffort: AgentEffort;
  /** Only ChatGPT through Codex. Auto follows the user's Codex settings. */
  agentChatgptSpeed: 'auto' | 'standard' | 'fast';
  /** And with a key. */
  agentOpenaiModel: string;
  agentOpenaiEffort: AgentEffort;
  /** The person's own AIs, and the one of them that is in use. */
  agentAis: OwnAi[];
  agentAiId: string;
  /** May it keep notes, and what is in them. */
  agentMemory: boolean;
  agentNotes: string[];
  /** Keep listening after a request, for the next one. */
  agentTalk: boolean;
  /** Send on a short pause and replace an unfinished request. */
  agentRealtime: boolean;
  /** The quiet, in seconds, after which what was said is a whole request. */
  agentPause: number;
  /** Where Freefall is, when it is not where a terminal finds it. */
  agentCommand: string;
  /** Only the app it is in, or everything on the screen around it. */
  agentSight: 'app' | 'screen';
  /** With the whole screen: in one app, in the background, or anywhere, with the real mouse and keyboard. */
  agentHands: 'app' | 'screen';
  /** Windows' orange frame around what the AI is looking at. */
  agentFrame: boolean;
  /** An arrow that goes where the AI presses, a moment before it does. */
  agentArrow: boolean;
  /** Its colour, `#RRGGBB`: one of ARROW_PRESETS or one of their own. */
  agentArrowColor: string;
  /** The colours the person added, oldest first. */
  agentArrowColors: string[];
  /** May it go to another app, or open one? */
  agentSwitch: boolean;
  /** Whether it asks before it goes to one the person did not name. */
  agentSwitchAsk: boolean;
  agentAppsMode: 'any' | 'listed';
  agentApps: string[];
  agentBlockedApps: string[];
  agentPictures: boolean;
  agentPress: boolean;
  agentType: boolean;
  agentKeys: boolean;
  agentScroll: boolean;
  agentSend: AgentMay;
  agentDelete: AgentMay;
  agentPay: AgentMay;
  /** Every other step it would ask about. */
  agentOther: AgentMay;
  agentMaxMinutes: number;

  // ── History ──
  saveHistory: boolean;

  // ── App behavior ──
  /** Language of this app's own interface — separate from the dictation
   *  language, which is about the audio. */
  uiLanguage: UiLang;
  /** Whether the first-run screens have been completed. Not derived from
   *  "has a key": someone can skip the key and still not want to be walked
   *  through setup again every launch. */
  onboarded: boolean;
  theme: ThemePref;
  startOnStartup: boolean;
  launchMinimized: boolean;
  /** Show the launch splash. Suppressed anyway when launching minimized — an app
   *  that starts hidden in the tray has no business flashing a window. */
  showSplash: boolean;
  pauseOnFullscreen: boolean;

  // ── Sound ──
  /** The chime when dictation opens, and its quieter twin when it closes. */
  soundOnRecord: boolean;
  /** The chime when the text lands in the field. */
  soundOnInsert: boolean;
  /** How loud all of them are, 0.05–1. Independent of the two switches: this
   *  is the level, they are the on/off, and a slider that can reach silence
   *  would give the app two different ways to be quiet and no way to tell
   *  which one is in force. */
  soundVolume: number;
  /** Which family of sounds the three cues are played from. */
  cueSound: CueSound;

  // ── Runtime (persisted) ──
  paused: boolean;
  /** Internal: which generation of the default model this install has been
   *  carried to. Lets a new default reach users who never picked one. */
  modelGeneration?: number;
}

/** One saved transcription, kept in <userData>/history.json when saveHistory. */
export interface HistoryEntry {
  id: string;
  text: string;
  lang: DictationLang;
  ts: number;     // epoch ms
  chars: number;
}

/** What GitHub said about the newest release, or why it could not be asked. */
export interface UpdateCheck {
  version: string;
  newest?: string;
  newer?: boolean;
  bytes?: number;
  error?: string;
}

// ─── Preload bridge surface (window.spaleVoice) ──────────────────────────────
export interface SpaleVoiceApi {
  // engine ⇄ main
  /** Engine renderer → main: the recorder pipeline is live. Dismisses the splash. */
  engineReady: () => void;
  /** `age` is how long ago it was spoken, in ms. */
  transcribe: (wavBase64: string, lang: DictationLang, age?: number) => Promise<TranscribeResult>;
  injectText: (text: string) => Promise<InjectResult>;
  /** Per-segment output: append to the session buffer; in insert mode this types
   *  it immediately (streaming, exactly like the old injectText path). */
  outputSegment: (text: string, age?: number) => Promise<InjectResult>;
  /** Finalize the current dictation session (apply trailing space / Enter,
   *  clipboard, popup, notification) and reset the buffer. */
  dictationEnd: () => Promise<void>;
  /** In a session that stays open (a conversation with the AI): somebody began
   *  to speak, and they have paused long enough and it is all recognised. */
  dictationSpeaking: () => Promise<void>;
  dictationTurn: () => Promise<void>;
  /** With `pause` the session that starts stays open from one request to the
   *  next, and a pause of that many ms ends each. */
  onDictationToggle: (cb: (how: { pause: number } | null) => void) => () => void;
  /** Stop or start listening, on a microphone that stays open. */
  onDictationMute: (cb: (on: boolean) => void) => () => void;
  /** Hold-to-talk relays (main→engine): start/stop recording explicitly. */
  onDictationStart: (cb: () => void) => () => void;
  onDictationStop: (cb: () => void) => () => void;
  onDictationCancel: (cb: () => void) => () => void;
  micLevelPush: (level: number) => void;
  statePush: (state: VoiceState) => void;
  onEngineSetMic: (cb: (deviceId: string) => void) => () => void;

  // bubble ⇄ main
  onMicLevel: (cb: (level: number) => void) => () => void;
  onVoiceStateUpdate: (cb: (s: VoiceState) => void) => () => void;
  bubbleToggleDictation: () => void;
  /** Hold-to-talk (bubble→main): pointer down starts, pointer up stops. */
  bubbleHoldStart: () => void;
  bubbleHoldStop: () => void;
  /** The pill's CANCEL button: stop dictating and throw the words away. */
  bubbleCancel: () => void;
  /**
   * The pill telling the host what shape it just became, in logical px relative
   * to the bubble window's top-left. The host sizes the window to it, so
   * the desktop stays clickable everywhere the pill is not.
   */
  bubbleShape: (x: number, y: number, width: number, height: number) => void;
  buttonDragStart: () => void;
  buttonDragMove: () => void;
  buttonDragEnd: () => void;
  buttonContextMenu: () => void;

  // language (all windows)
  setDictationLang: (lang: DictationLang) => void;
  getDictationLang: () => Promise<DictationLang>;
  onDictationLang: (cb: (lang: DictationLang) => void) => () => void;

  // config / settings
  openSettings: () => void;
  getConfig: () => Promise<PublicConfig>;
  checkApiStatus: () => Promise<PublicConfig>;
  setKey: (key: string) => Promise<{ ok: boolean }>;
  clearKey: () => Promise<{ ok: boolean }>;
  /** Every binding of one action at once; a list the OS refuses is put back.
   *  The cancel key is not one of them: it is only held while dictating, so
   *  there is nothing to check it against until then. */
  setHotkey: (
    accelerators: string[],
    key?: 'hotkeyToggleRecord' | 'hotkeyToggleCloud' | 'hotkeyPauseResume' | 'hotkeyAgent',
  ) => Promise<{ ok: boolean; error?: string }>;
  /** Let go of every hotkey while a shortcut field listens (true), and take
   *  them back (false). The host takes them back on its own after 30 s. */
  suspendHotkeys?: (on: boolean) => Promise<void>;
  /** Shortcut profiles: switch to one, add one (a copy of the active set,
   *  made active), rename or remove one. Answers the settings afterwards. */
  hotkeyProfile?: (op: 'switch' | 'add' | 'rename' | 'remove', id?: string, name?: string) => Promise<UserSettings>;
  setModel: (model: string) => Promise<{ ok: boolean }>;
  setMic: (deviceId: string) => Promise<{ ok: boolean }>;
  onConfigChanged: (cb: (cfg: PublicConfig) => void) => () => void;

  // full settings tree (Settings window)
  getSettings: () => Promise<UserSettings>;
  setElevenKey: (key: string) => Promise<{ ok: boolean }>;
  clearElevenKey: () => Promise<{ ok: boolean }>;
  /** The optional key for the person's own server. Its address and model name
   *  are ordinary settings and go through patchSettings. */
  setServerKey: (key: string, id?: string) => Promise<{ ok: boolean }>;
  clearServerKey: (id?: string) => Promise<{ ok: boolean }>;
  /** The server in use changes from `prev` to `next`; its key follows. */
  switchServerKey: (prev: string, next: string) => Promise<{ ok: boolean }>;
  forgetServerKey: (id: string) => Promise<{ ok: boolean }>;
  /** Which of these saved servers have a key. Ids only. */
  serverKeyIds: (ids: string[]) => Promise<string[]>;
  /** Send a saved server (the one in use without an id) one second of
   *  silence and report which model answered. */
  checkServer: (id?: string) => Promise<ServerCheck>;
  /** What a saved server (the one in use without an id) lists at /models;
   *  `models` is null when it keeps no list or did not answer. */
  serverModels: (id?: string) => Promise<{ models: ServerModel[] | null }>;
  patchSettings: (patch: Partial<UserSettings>) => Promise<UserSettings>;
  onSettingsChanged: (cb: (s: UserSettings) => void) => () => void;

  // dictation control (Status card)
  toggleDictation: () => void;

  // pause / cloud controls
  togglePause: () => void;
  setPaused: (paused: boolean) => void;
  showCloud: () => void;
  hideCloud: () => void;
  toggleCloud: () => void;
  resetCloudPosition: () => void;
  /** Which version this is. */
  updateGet: () => Promise<{ version: string }>;
  /** Ask GitHub for the newest release. Only when the person presses the button. */
  updateCheck: () => Promise<UpdateCheck>;
  /** Download it and start its installer, which closes SpaleVoice. `ok: false`
   *  without an error: there was nothing newer. */
  updateInstall: () => Promise<{ ok: boolean; error?: string }>;
  onUpdateProgress: (cb: (p: { percent: number }) => void) => () => void;

  // ── local models ──
  modelsSystem: () => Promise<SystemCheck>;
  modelsList: () => Promise<LocalModelInfo[]>;
  /** '__engine__' downloads whisper.cpp itself; any other id is a model. */
  modelDownload: (id: string) => Promise<{ ok: boolean; error?: string }>;
  modelCancel: (id: string) => void;
  /** Walk every fixed drive for models and an engine. True when a walk
   *  started, false when one was already under way. */
  modelsScan: () => Promise<boolean>;
  modelsScanStatus: () => Promise<ScanStatus>;
  modelDelete: (id: string) => Promise<{ ok: boolean; error?: string }>;
  onModelsChanged: (cb: (rows: LocalModelInfo[]) => void) => () => void;

  /** Every monitor currently attached, for the Screen picker. */
  listDisplays: () => Promise<DisplayInfo[]>;
  /** Fires when a monitor is plugged, unplugged or rearranged — the picker has
   *  to redraw or it offers screens that are no longer there. */
  onDisplaysChanged: (cb: (displays: DisplayInfo[]) => void) => () => void;

  // local history
  historyList: () => Promise<HistoryEntry[]>;
  historyDelete: (id: string) => Promise<HistoryEntry[]>;
  historyClear: () => Promise<HistoryEntry[]>;

  // usage / spend
  usageGet: () => Promise<UsageStats>;
  usageReset: () => Promise<UsageStats>;

  // launch splash
  onSplashPhase: (cb: (phase: SplashPhase) => void) => () => void;

  // transcript popup (outputMode === 'popup')
  onPopupText: (cb: (text: string) => void) => () => void;
  popupCopy: (text: string) => void;
  popupInsert: (text: string) => void;
  popupDismiss: () => void;

  // AI control
  agentCheck: () => Promise<AgentCheck>;
  /** The models there are: ChatGPT's (`who: 'chatgpt'`), or a maker's. `key` is
   *  one that is typed but not saved yet. */
  agentModels: (of: { who: string; access?: string; maker?: string; address?: string }, key?: string) => Promise<AgentModels>;
  /** Opens the AI's own sign-in page in the browser and waits for it. */
  agentSignIn: (who: string) => Promise<AgentCheck>;
  /** Which AIs have a key saved: `claude`, `chatgpt`, or the id of an own one. */
  agentKeys: () => Promise<string[]>;
  /** An empty key takes the saved one away. */
  setAgentKey: (who: string, key: string) => Promise<{ ok: boolean }>;
  /** The programs that have a window open now. */
  agentApps: () => Promise<string[]>;
  onAgentState: (cb: (plate: AgentPlate) => void) => () => void;
  /** How loud the voice is, 0 to 1, while a request is being spoken. */
  onAgentLevel: (cb: (level: number) => void) => () => void;
  agentState: () => Promise<AgentPlate>;
  /** The rectangles ([x, y, w, h]) the pill is drawn in; the rest of its
   *  window takes no clicks. */
  agentArea: (rects: number[][]) => void;
  agentAnswer: (id: string, yes: boolean, always?: boolean) => void;
  agentStop: () => void;
  agentMute: () => void;
  agentDismiss: () => void;

  /** Told by the engine window, which is the only one always alive and the
   *  only place the browser's online/offline events exist. */
  netOnline: (online: boolean) => void;
  onOnboardingGoto: (cb: (step: string) => void) => () => void;

  // misc
  quit: () => void;
  /** Close the window this renderer is in — frameless windows draw their own X. */
  closeWindow: () => void;
  role: () => WindowRole;
}

declare global {
  interface Window {
    spaleVoice: SpaleVoiceApi;
  }
}
