// ─── Look at a window without launching the app ───────────────────────────────
// The surfaces all come out of one renderer bundle, picked by ?role=. That
// bundle is ES modules, which will not load over file://, and every surface
// expects the `window.spaleVoice` bridge the preload normally installs — so this
// serves src-tauri/dist over http and injects a mock bridge before the app boots.
//
// Why not just open the real app: the settings window is opened from the tray,
// the bubble never takes focus, and screenshotting either means driving the OS.
// This is for looking at layout and iterating on it, not for testing behaviour —
// nothing here talks to the engine, the API or the config on disk.
//
// Run:  node scripts/preview.mjs settings            (writes a png next to it)
//       node scripts/preview.mjs settings --size 520x860 --theme light
//       node scripts/preview.mjs settings --serve     (leave it up, open it yourself)

import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const ROOT = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const DIST = path.join(ROOT, 'src-tauri', 'dist');
const OUT = path.join(ROOT, 'scripts', 'preview');

const CHROME_CANDIDATES = [
  'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
  'C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe',
  'C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe',
  // Edge is a 32-bit install on most Windows machines, and it is the only
  // Chromium a fresh one has.
  'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
  'C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe',
  '/usr/bin/google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
];

const MIME = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8', '.json': 'application/json; charset=utf-8',
  '.png': 'image/png', '.svg': 'image/svg+xml', '.woff2': 'font/woff2',
};

/** Enough of the bridge for the surfaces to mount and paint. Every value here
 *  is invented — this harness must never be mistaken for a live app. */
const MOCK = `
<script>
(() => {
  const noop = () => {};
  const off  = () => noop;
  const settings = {
    model: 'gpt-transcribe', serverUrl: '', serverModel: '', serverId: '', servers: [],
    language: 'sr-en', micId: '', recordingMode: 'toggle',
    removeFillers: true, fillerStock: true, fillerWords: ['basically', 'okay so', 'right'], autoPunctuation: true, autoStopSeconds: 0,
    customVocabulary: '', contextCarryover: true, noiseSuppression: 'off', micSensitivity: 'medium', removePcSound: true,
    cloudEnabled: true, cloudAlwaysOnTop: true, cloudAutoHide: false, cloudSize: 1,
    cloudPosition: 'custom', cloudDisplay: 'primary', cloudDisplayKey: '',
    outputMode: 'insert', pressEnterAfter: false, addSpaceAfter: true,
    desktopNotification: false,
    soundOnRecord: true, soundOnInsert: false, soundVolume: 0.8,
    hotkeyToggleRecord: ['Control+Alt+K'], hotkeyToggleCloud: ['Control+Alt+B'], hotkeyPauseResume: [],
    hotkeyCancel: ['Escape'], hotkeyAgent: ['Control+Alt+J'], hotkeyAgentMute: ['Control+Alt+M'], hotkeyAgentStop: ['Control+Alt+X'],
    agentTalk: false, agentRealtime: false, agentPause: 2,
    agentEnabled: true, agentAi: 'claude', agentModel: 'sonnet', agentCommand: '', agentAccess: 'cli', agentChatgptAccess: 'plan', agentChatgptModel: '', agentChatgptEffort: 'low', agentOpenaiModel: '', agentOpenaiEffort: '', agentAis: [], agentAiId: '', agentMemory: true, agentNotes: [],
    agentEffort: '', agentSight: 'app', agentHands: 'app', agentFrame: false, agentArrow: true, agentArrowColor: '#4C8DFF', agentArrowColors: ['#12AB9F', '#FFD23F', '#C2410C'], agentSwitch: true, agentAppsMode: 'any', agentApps: ['Excel'], agentBlockedApps: ['1Password', 'Bitwarden', 'KeePass', 'WindowsTerminal', 'powershell'],
    agentPictures: true, agentPress: true, agentType: true, agentKeys: true, agentScroll: true,
    agentSend: 'ask', agentDelete: 'ask', agentPay: 'never', agentOther: 'ask', agentSwitchAsk: true, agentMaxMinutes: 2,
    hotkeyProfiles: [{ id: 'p1', name: '', hotkeys: {} }], hotkeyProfileId: 'p1',
    cueSound: 'minimal', uiLanguage: 'en', startOnStartup: false, launchMinimized: false,
    saveHistory: true, theme: 'system', launchAtLogin: false, showSplash: true,
    pauseOnFullscreen: false, paused: false,
  };
  const qs = new URLSearchParams(location.search);
  // ?hotkeys=several — actions with more than one shortcut each.
  // ?sight=screen&hands=screen&effort=high&ai=chatgpt — AI control's choices.
  if (qs.get('sight')) settings.agentSight = qs.get('sight');
  if (qs.get('hands')) settings.agentHands = qs.get('hands');
  if (qs.get('effort')) settings.agentEffort = qs.get('effort');
  if (qs.get('ai')) settings.agentAi = qs.get('ai');
  if (qs.get('talk')) settings.agentTalk = true;
  // &access=key, &gpt=<model>, &ais=some (three of one's own), &notes=some.
  if (qs.get('access')) settings.agentAccess = settings.agentChatgptAccess = qs.get('access');
  if (qs.get('gpt')) settings.agentChatgptModel = qs.get('gpt');
  if (qs.get('ais')) {
    settings.agentAis = [
      { id: 'a1', name: 'Fast one', maker: 'gemini', model: 'gemini-flash', effort: 'low', address: '' },
      { id: 'b2', name: 'Home computer', maker: 'ollama', model: 'qwen3-vl:8b', effort: '', address: '' },
      { id: 'c3', name: '', maker: 'openrouter', model: 'some-lab/some-model', effort: 'high', address: '' },
    ];
    settings.agentAiId = qs.get('ais') === 'some' ? 'a1' : qs.get('ais');
  }
  if (qs.get('notes')) settings.agentNotes = ['In WeChat, Ana is ana_k', 'The weekly report goes to Mark as a PDF, with “Week” and the number of the week in the subject'];
  const agentKeys = new Set(qs.get('ais') ? ['a1'] : []);
  if (qs.get('hotkeys') === 'several') {
    settings.hotkeyToggleRecord = ['Control+Alt+K', 'Mouse4'];
    settings.hotkeyCancel = ['Escape', 'Mouse5'];
  }
  // ?profiles=some — three shortcut profiles, the second one in use.
  if (qs.get('profiles') === 'some') {
    settings.hotkeyProfiles = [
      { id: 'p1', name: '', hotkeys: { hotkeyToggleRecord: ['Control+Alt+K'], hotkeyToggleCloud: [], hotkeyPauseResume: [], hotkeyCancel: ['Escape'] } },
      { id: 'p2', name: 'Games', hotkeys: {} },
      { id: 'p3', name: 'Work', hotkeys: { hotkeyToggleRecord: ['Mouse5'], hotkeyToggleCloud: [], hotkeyPauseResume: ['Mouse4'], hotkeyCancel: ['Escape'] } },
    ];
    settings.hotkeyProfileId = 'p2';
    settings.hotkeyToggleRecord = ['Control+Shift+Space'];
  }
  // ?hotkeys=counted — one button, three press counts.
  if (qs.get('hotkeys') === 'counted') {
    settings.hotkeyToggleRecord = ['Mouse5', 'Control+Alt+K'];
    settings.hotkeyPauseResume = ['3x+Mouse5'];
    settings.hotkeyToggleCloud = ['Double+Mouse5'];
  }
  // ?keys=none|openai|eleven|both — which API keys are saved (default openai).
  // Saving or removing one in the window flips it, so the model page can be
  // driven through "paste a key, and it becomes the model in use".
  // ?server=<address> — your own server already has an address (default none);
  // ?serverKey=1 — and a key. Saving them in the window does the same.
  const keys = {
    openai: !['none', 'eleven'].includes(qs.get('keys') || 'openai'),
    eleven: ['eleven', 'both'].includes(qs.get('keys') || ''),
    server: !!qs.get('serverKey'),
  };
  if (qs.get('server')) settings.serverUrl = qs.get('server');
  if (qs.get('serverModel')) settings.serverModel = qs.get('serverModel');
  // ?servers=2 — two invented servers saved by name, the first in use.
  if (qs.get('servers')) {
    settings.servers = [
      { id: 'a1', name: 'Home server', url: 'http://10.0.0.5:8000/v1', model: 'large-v3' },
      { id: 'b2', name: '', url: 'http://10.0.0.9:9000/v1', model: '' },
    ].slice(0, Number(qs.get('servers')) || 2);
    settings.serverId = 'a1';
    settings.serverUrl = settings.servers[0].url;
    settings.serverModel = settings.servers[0].model;
  }
  const config = () => {
    const local = settings.model.startsWith('local-');
    const eleven = /^scribe/.test(settings.model);
    const server = settings.model === 'own-server';
    const hasServer = !!settings.serverUrl;
    return {
      apiStatus: qs.get('apiStatus') || 'unknown',
      provider: local ? 'local' : server ? 'server' : eleven ? 'elevenlabs' : 'openai',
      hasKey: keys.openai, hasElevenKey: keys.eleven,
      hasServer, hasServerKey: keys.server,
      missingKey: local ? null
        : server ? (hasServer ? null : 'server')
        : eleven ? (keys.eleven ? null : 'elevenlabs')
        : (keys.openai ? null : 'openai'),
      model: settings.model,
    };
  };
  // ?models=fresh (nothing installed) | ready (engine + small) | busy (downloading)
  // A download in the window finishes after a moment and the list says so.
  const modelCbs = [];
  let localModels = null;
  const modelList = () => {
    if (localModels) return localModels;
    const mode = qs.get('models') || 'busy';
    const M = (id, name, bytes, minRamGb, note, extra) => Object.assign(
      { id, name, bytes, minRamGb, note, installed: false, damaged: false, enoughRam: true, enoughDisk: true, state: null },
      extra,
    );
    localModels = [
      M('__engine__', 'Speech engine', 8388608, 0, 'whisper.cpp, the program that actually runs a model.',
        { installed: mode !== 'fresh' }),
      M('base', 'Whisper Base', 147951465, 4,
        'The smallest one worth having. Understands Serbian, but loses names and endings. Fine for notes to yourself.'),
      M('small', 'Whisper Small', 487601967, 8,
        'The first size that is genuinely usable for Serbian. This is the one to take if you are unsure.',
        mode === 'ready' ? { installed: true }
          : mode === 'busy' ? { state: { percent: 43, receivedBytes: 209_000_000, totalBytes: 487601967 } } : {}),
      M('medium', 'Whisper Medium', 1533763059, 16,
        'Clearly better on accents and long sentences, and clearly slower without a graphics card.'),
      M('large-v3-turbo', 'Whisper Large v3 Turbo', 1624555275, 16,
        'The most accurate that still runs at a sensible speed. Wants a recent processor or a graphics card.'),
      M('small-sr', 'Whisper Small · Serbian', 175209680, 4,
        'Trained on Serbian. Small and quick, and better at Serbian than the general Small. Serbian only.'),
      M('large-v3-sr', 'Whisper Large v3 · Serbian', 1081140203, 8,
        'The most accurate for Serbian. Trained on Serbian speech; slower than Turbo without a graphics card. Serbian only.'),
      M('parakeet-v2', 'Parakeet v2 · English', 660000000, 4,
        'NVIDIA Parakeet. English only — more accurate at English than any Whisper here, and fast on an ordinary processor.',
        { engine: 'sherpa' }),
      M('cohere-transcribe', 'Cohere Transcribe · English', 3113851289, 64,
        'The most accurate local model for English (also Chinese and 12 more languages — not Serbian). Big: 2.9 GB, several minutes to unpack, slower to start each sentence.',
        { engine: 'sherpa', enoughRam: false }),
    ];
    return localModels;
  };
  const modelsChanged = () => { const copy = modelList().map((m) => Object.assign({}, m)); modelCbs.forEach((cb) => cb(copy)); };
  const plate = (phase) => {
    const talk = !!qs.get('talk');
    const over = phase === 'listening' ? qs.get('after') || '' : phase;
    const said = 'put the total of column B under the table and send it to Ana';
    return {
      phase, app: 'Excel', talk, mic: phase === 'listening' || (talk && phase !== 'starting'), muted: !!qs.get('muted'),
      speaking: !!qs.get('speaking'), after: phase === 'listening' ? over : '', ends: over ? 1 : 0,
      heard: phase === 'note' ? '' : phase === 'listening' ? (qs.get('speaking') ? 'and send it to' : '') : said,
      next: qs.get('next') || '',
      text: over === 'done' ? qs.get('text') || 'The total is 18,420. It is in B14, and the sheet is on its way to Ana.' : '',
      why: over === 'note' ? 'blocked' : over === 'failed' ? (qs.get('why') || 'time') : '',
      question: phase === 'question' ? { id: 'q1', what: qs.get('what') || 'press button "Send"', seconds: 60, always: !qs.get('what'), ...(talk ? { say: ['allow', 'decline', 'always allow'] } : {}) } : null,
    };
  };
  window.spaleVoice = new Proxy({
    // main.tsx asks the bridge which surface to mount — NOT the query string.
    // Returning anything else (a promise, undefined) mounts nothing at all.
    role: () => new URLSearchParams(location.search).get('role') || 'engine',
    // AI control. ?check=<code> answers the check with that code; ?plate=listening|
    // thinking|working|question|done|failed|note|stopped paints the pill (role "agent").
    // &talk=1 makes it a conversation (&speaking=1, &muted=1, &after=done), and
    // &from=starting begins in another state and goes to that one after 300 ms.
    agentCheck: async () => { const why = qs.get('check'); return why ? { ok: false, why } : { ok: true }; },
    agentSignIn: async () => { await new Promise((r) => setTimeout(r, 4000)); return { ok: true }; },
    agentKeys: async () => [...agentKeys],
    setAgentKey: async (who, key) => { if (key) agentKeys.add(who); else agentKeys.delete(who); return { ok: true }; },
    agentModels: async (of) => (of.access === 'plan' ? { ok: true, models: [
      { id: 'gpt-a', name: 'GPT-A', about: 'Our most capable and intuitive model.', efforts: ['low', 'medium', 'high', 'xhigh', 'max', 'ultra'] },
      { id: 'gpt-b', name: 'GPT-B', about: 'Efficient model that excels at visual understanding and computer use.', efforts: ['low', 'medium', 'high'] },
    ] } : of.maker === 'ollama' ? { ok: false, why: 'unreachable' } : { ok: true, models: [{ id: 'model-one', name: 'Model One' }, { id: 'model-two', name: 'Model Two' }] }),
    agentApps: async () => ['Excel', 'explorer', 'firefox', 'Spotify'],
    agentState: async () => plate(qs.get('from') || qs.get('plate') || 'thinking'),
    onAgentState: (cb) => {
      if (qs.get('from')) setTimeout(() => cb(plate(qs.get('plate'))), 300);
      return noop;
    },
    onAgentLevel: (cb) => {
      let n = 0;
      const id = setInterval(() => { n++; cb(0.5 + 0.4 * Math.sin(n / 2.3)); }, 50);
      return () => clearInterval(id);
    },
    // ?loading=1 holds the read open so the loading plate can be photographed.
    getSettings: async () => {
      if (new URLSearchParams(location.search).get('loading') === '1') await new Promise(() => {});
      // ?ui=sr|zh paints the window in that interface language.
      const ui = new URLSearchParams(location.search).get('ui');
      if (ui) settings.uiLanguage = ui;
      // The window follows the SETTING once it has it, so --theme has to reach
      // the setting too or a light screenshot comes out in the system's theme.
      const theme = new URLSearchParams(location.search).get('theme');
      if (theme === 'light' || theme === 'dark') settings.theme = theme;
      // ?model=local-small|scribe-v2|… is the model in use; ?lang=sr|en the
      // dictation language (which decides what the model page recommends).
      if (qs.get('model')) settings.model = qs.get('model');
      if (qs.get('lang')) settings.language = qs.get('lang');
      return settings;
    },
    // ?listening=1 holds the window in the middle of a dictation, with a level
    // that moves, so the live voice line can be photographed.
    onVoiceStateUpdate: (cb) => {
      if (new URLSearchParams(location.search).get('listening') === '1') setTimeout(() => cb({ state: 'recording' }), 50);
      return noop;
    },
    onMicLevel: (cb) => {
      if (new URLSearchParams(location.search).get('listening') !== '1') return noop;
      let n = 0;
      const id = setInterval(() => { n++; cb(Math.max(0, Math.min(1, 0.45 + 0.4 * Math.sin(n / 2.3) + 0.25 * Math.sin(n / 0.9)))); }, 50);
      return () => clearInterval(id);
    },
    // ?history=some puts three dictations in the list.
    historyList: async () => new URLSearchParams(location.search).get('history') === 'some' ? [
      { id: 'h1', ts: Date.now() - 4 * 60_000, chars: 58, lang: 'sr', text: 'Pošalji mi izveštaj do petka, pa ćemo videti šta dalje.' },
      { id: 'h2', ts: Date.now() - 52 * 60_000, chars: 71, lang: 'sr-en', text: 'Napravi novi branch, push-uj commit i otvori pull request na GitHub-u.' },
      { id: 'h3', ts: Date.now() - 26 * 3600_000, chars: 44, lang: 'en', text: 'Let me know when the build is green again.' },
    ] : [],
    patchSettings: async (p) => Object.assign({}, Object.assign(settings, p)),
    setHotkey: async (list, key = 'hotkeyToggleRecord') => { settings[key] = list; return { ok: true }; },
    // The host's profile rules, enough of them to drive the tabs.
    hotkeyProfile: async (op, id = '', name = '') => {
      const keys = ['hotkeyToggleRecord', 'hotkeyToggleCloud', 'hotkeyPauseResume', 'hotkeyCancel', 'hotkeyAgent', 'hotkeyAgentMute', 'hotkeyAgentStop'];
      const live = () => Object.fromEntries(keys.map((k) => [k, [...settings[k]]]));
      const load = (p) => keys.forEach((k) => { settings[k] = [...(p.hotkeys?.[k] ?? (k === 'hotkeyCancel' ? ['Escape'] : []))]; });
      const list = settings.hotkeyProfiles;
      const cur = list.find((p) => p.id === settings.hotkeyProfileId);
      if (cur) cur.hotkeys = live();
      if (op === 'switch') {
        const p = list.find((q) => q.id === id);
        if (p) { load(p); settings.hotkeyProfileId = id; }
      } else if (op === 'add') {
        const n = Math.max(0, ...list.map((p) => Number(p.id.slice(1)) || 0)) + 1;
        list.push({ id: 'p' + n, name: name.trim().slice(0, 32), hotkeys: live() });
        settings.hotkeyProfileId = 'p' + n;
      } else if (op === 'rename') {
        const p = list.find((q) => q.id === id);
        if (p && name.trim()) p.name = name.trim().slice(0, 32);
      } else if (op === 'remove' && list.length > 1) {
        const i = list.findIndex((q) => q.id === id);
        if (i >= 0) {
          list.splice(i, 1);
          if (id === settings.hotkeyProfileId) { const p = list[Math.max(0, i - 1)]; load(p); settings.hotkeyProfileId = p.id; }
        }
      }
      return JSON.parse(JSON.stringify(settings));
    },
    onSettingsChanged: off,
    getConfig: async () => config(),
    onConfigChanged: off,
    setKey: async () => { keys.openai = true; return { ok: true }; },
    clearKey: async () => { keys.openai = false; return { ok: true }; },
    setElevenKey: async () => { keys.eleven = true; return { ok: true }; },
    clearElevenKey: async () => { keys.eleven = false; return { ok: true }; },
    setServerKey: async () => { keys.server = true; return { ok: true }; },
    clearServerKey: async () => { keys.server = false; return { ok: true }; },
    switchServerKey: async () => ({ ok: true }),
    forgetServerKey: async () => ({ ok: true }),
    serverKeyIds: async () => [],
    checkServer: async () => {
      await new Promise((r) => setTimeout(r, 900));
      return { verdict: 'match', asked: 'whisper-large-v3-turbo', answered: 'whisper-large-v3-turbo', ms: 930 };
    },
    serverModels: async () => ({ models: [
      { id: 'parakeet-tdt-0.6b-v2', label: 'Parakeet TDT 0.6B v2' },
      { id: 'whisper-large-v3-turbo', label: 'Whisper large-v3 turbo' },
    ] }),
    usageGet: async () => ({ since: Date.now() - 3 * 86400_000, segments: 41, seconds: 618, cost: 0.062, chars: 9120 }),
    listDisplays: async () => ([
      { id: 1, label: '27M2N3500FQ', primary: true, internal: false, bounds: { x: 0, y: 0, width: 2560, height: 1440 }, scaleFactor: 1 },
      { id: 2, label: '', primary: false, internal: true, bounds: { x: 403, y: -1080, width: 1920, height: 1080 }, scaleFactor: 1 },
    ]),
    onDisplaysChanged: off,
    updateGet: async () => ({ version: '1.15.9' }),
    updateCheck: async () => ({ version: '1.15.9', newest: '1.16.0', newer: true, bytes: 27080125 }),
    updateInstall: async () => new Promise(() => {}),
    onUpdateProgress: (cb) => { setTimeout(() => cb({ percent: 43 }), 900); return noop; },
    modelsScanStatus: async () => ({ running: false, at: 0, folders: 0, models: 0, engine: false, partial: false, others: [] }),

    onOnboardingGoto: off,

    // ── local models ──
    modelsSystem: async () => ({
      platform: 'Windows_NT 10.0.26200', arch: 'x64',
      cpuName: 'AMD Ryzen 7 5800X', cpuCores: 16,
      totalRamGb: 32, freeRamGb: 18.4, freeDiskGb: 411.2,
      modelsDir: 'C:\\\\Users\\\\Ana\\\\AppData\\\\Roaming\\\\SpaleVoice\\\\models',
    }),
    modelsList: async () => modelList().map((m) => Object.assign({}, m)),
    onModelsChanged: (cb) => { modelCbs.push(cb); return noop; },
    modelDownload: async (id) => {
      const m = modelList().find((x) => x.id === id);
      if (!m) return { ok: false, error: 'No such model.' };
      m.state = { percent: 40, receivedBytes: 1, totalBytes: 2 };
      modelsChanged();
      await new Promise((r) => setTimeout(r, 400));
      if (!m.state) return { ok: false, error: 'Download cancelled.' };
      m.state = null; m.installed = true;
      modelsChanged();
      return { ok: true };
    },
    modelCancel: (id) => { const m = modelList().find((x) => x.id === id); if (m) { m.state = null; modelsChanged(); } },
    modelDelete: async (id) => {
      const m = modelList().find((x) => x.id === id);
      if (m) { m.installed = false; modelsChanged(); }
      return { ok: true };
    },
  }, {
    // Anything not mocked still has to answer in the shape the caller expects,
    // or one missing method blanks the whole window: an \`onX\` hands back an
    // unsubscribe, everything else hands back a resolved promise.
    get: (t, k) => {
      if (k in t) return t[k];
      if (typeof k !== 'string') return undefined;
      if (/^on[A-Z]/.test(k)) return off;
      return async () => undefined;
    },
  });
  // ?q= types into the search field once the surface is up. React owns that
  // input, so the value has to be set through the native setter and announced,
  // or the next render throws it away.
  const wanted = new URLSearchParams(location.search).get('q');
  if (wanted) {
    const type = () => {
      const el = document.querySelector('.sv-find-input');
      if (!el) return setTimeout(type, 60);
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      set.call(el, wanted);
      el.dispatchEvent(new Event('input', { bubbles: true }));
    };
    setTimeout(type, 120);
  }
})();
</script>
`;

function serve() {
  const server = http.createServer((req, res) => {
    const rel = decodeURIComponent((req.url ?? '/').split('?')[0]).replace(/^\/+/, '') || 'index.html';
    const file = path.resolve(DIST, rel);
    if (!file.startsWith(DIST) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
      res.writeHead(404).end('not found');
      return;
    }
    const type = MIME[path.extname(file).toLowerCase()] ?? 'application/octet-stream';
    if (file.endsWith('index.html')) {
      // The mock has to be in place before the bundle runs, so it goes in ahead
      // of everything in <head>.
      const html = fs.readFileSync(file, 'utf8').replace('<head>', `<head>${MOCK}`);
      res.writeHead(200, { 'Content-Type': type, 'Cache-Control': 'no-store' }).end(html);
      return;
    }
    res.writeHead(200, { 'Content-Type': type, 'Cache-Control': 'no-store' });
    fs.createReadStream(file).pipe(res);
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => resolve({ port: server.address().port, close: () => server.close() }));
  });
}

const args = process.argv.slice(2);
const role = args.find((a) => !a.startsWith('--')) ?? 'settings';
const flag = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
};
// Headless Chrome will not go below roughly 500x300, so a small surface has to
// be shot in a bigger window and cropped by eye.
const [w, h] = flag('size', '560x900').split('x').map(Number);
const theme = flag('theme', 'dark');
const q = flag('q', '');
const step = flag('step', '');
// Anything else the mock reads, passed straight through: --params keys=none
const extra = args.filter((a, i) => args[i - 1] === '--params').join('&');
const name = flag('name', '');

if (!fs.existsSync(DIST)) {
  console.error('src-tauri/dist is missing — run `npm run build:renderer` first.');
  process.exit(1);
}

const { port, close } = await serve();
const url = `http://127.0.0.1:${port}/index.html?role=${role}&theme=${theme}${q ? `&q=${encodeURIComponent(q)}` : ''}${step ? `&step=${step}` : ''}${extra ? `&${extra}` : ''}`;

if (args.includes('--serve')) {
  console.log(`serving ${url}\npress Ctrl+C to stop`);
} else {
  const chrome = CHROME_CANDIDATES.find((p) => fs.existsSync(p));
  if (!chrome) { console.error('no Chrome or Edge found'); process.exit(1); }
  fs.mkdirSync(OUT, { recursive: true });
  const shot = path.join(OUT, `${name || role}-${theme}.png`);
  fs.rmSync(shot, { force: true });
  const profile = path.join(OUT, '.profile');
  await new Promise((done) => {
    const p = spawn(chrome, [
      '--headless=new', '--disable-gpu', '--hide-scrollbars',
      `--user-data-dir=${profile}`, `--window-size=${w},${h}`,
      `--force-device-scale-factor=${flag('scale', '2')}`, `--virtual-time-budget=${flag('after', '6000')}`,
      `--screenshot=${shot}`, url,
    ], { stdio: 'ignore' });
    p.on('close', done);
  });
  fs.rmSync(profile, { recursive: true, force: true });
  console.log(fs.existsSync(shot) ? `-> ${shot}` : 'screenshot failed');
  close();
}
