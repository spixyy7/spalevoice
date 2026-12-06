// ─── Which vendor a model name means ─────────────────────────────────────────
// Shared, because three places have to agree and they cannot import each other:
// the transcription client (main) picks the endpoint and the key, the config
// layer (main) decides whether this copy is ready to record at all, and the
// settings window (renderer) decides which key box to warn about.
//
// It used to be spelled out separately in each — a `startsWith('local-')` here,
// an `elevenModelId()` there, a `/^scribe/i` regex in the UI. Three spellings of
// one rule is three chances for them to disagree, and they did: the engine
// demanded an OpenAI key before it would open the microphone, so a person who
// had selected Scribe and pasted an ElevenLabs key was told they had no key at
// all, and somebody running a model entirely on their own machine was asked to
// pay a vendor to do it.

/** Where the audio for this model goes.
 *    local      — never leaves the machine. No key, no request, no cost.
 *    elevenlabs — a separate vendor with a separate key, selected by the MODEL
 *                 rather than the base URL.
 *    server     — the person's own server, at the address they entered. It
 *                 speaks OpenAI's transcription API; a key is optional.
 *    openai     — OpenAI, or whatever OPENAI_BASE_URL in .env names. */
export type ModelProvider = 'local' | 'elevenlabs' | 'server' | 'openai';

/** What a copy is still missing before the selected model could run, or null
 *  when it is ready. `'server'` is not a key: it means the person's own server
 *  has no address yet. */
export type MissingKey = 'openai' | 'elevenlabs' | 'server' | null;

/** The model id that means "my own server". Not a vendor's name for anything:
 *  the name the server is asked for is the `serverModel` setting. */
export const SERVER_MODEL = 'own-server';

/** What the person's own server is asked for when they named no model. */
export const SERVER_DEFAULT_MODEL = 'whisper-1';

/** A model kept on this computer. The `local-` prefix is assigned by the models
 *  panel, never by a vendor. */
export function isLocalModel(model: string): boolean {
  return (model || '').startsWith('local-');
}

export function isServerModel(model: string): boolean {
  return (model || '').trim() === SERVER_MODEL;
}

/** Model names that mean "send this to ElevenLabs". Written with either
 *  separator because their docs use `scribe_v2` and a settings list reads
 *  better as `scribe-v2`. Returns the id their API wants, or null. */
export function elevenModelId(model: string): string | null {
  const m = (model || '').trim().toLowerCase().replace(/-/g, '_');
  if (m === 'scribe_v2' || m === 'scribe_v1') return m;
  return null;
}

export function providerFor(model: string): ModelProvider {
  if (isLocalModel(model)) return 'local';
  if (isServerModel(model)) return 'server';
  if (elevenModelId(model)) return 'elevenlabs';
  return 'openai';
}

/** What this model still needs, given which keys are actually set and whether
 *  the person's own server has an address. */
export function missingKeyFor(
  model: string,
  hasOpenAiKey: boolean,
  hasElevenKey: boolean,
  hasServer: boolean,
): MissingKey {
  switch (providerFor(model)) {
    case 'local': return null;
    case 'elevenlabs': return hasElevenKey ? null : 'elevenlabs';
    case 'server': return hasServer ? null : 'server';
    default: return hasOpenAiKey ? null : 'openai';
  }
}

// ─── The address of the person's own server ──────────────────────────────────

/** What a pasted endpoint ends in. The request path is always added back, so a
 *  full URL copied out of a server's documentation works as an address. */
const TRANSCRIPTIONS_PATH = '/audio/transcriptions';

/** The base URL a typed address means; the request goes to
 *  `<base>/audio/transcriptions`. Empty when there is no address in it.
 *
 *  `server_base` in src-tauri/src/config.rs is the same function and is tested
 *  against the same addresses: the window shows what this returns, and the host
 *  sends the request to what that returns.
 *
 *    - surrounding space is dropped;
 *    - an address with no scheme is `http://` (a server on the local network
 *      rarely has a certificate);
 *    - trailing slashes are dropped;
 *    - a pasted `/audio/transcriptions` is dropped;
 *    - an address with no path gets `/v1`, where these servers keep the API. */
/** What a saved server is called on screen: its name, or the host of its
 *  address when it has none. */
export function serverLabel(s: { name: string; url: string }): string {
  const name = (s.name || '').trim();
  if (name) return name;
  const host = (s.url || '').replace(/^[a-z][a-z0-9+.-]*:\/\//i, '').split('/')[0];
  return host.replace(/:\d+$/, '') || s.url;
}

/** A fresh id for a saved server: short, lower-case letters and digits. */
export function newServerId(): string {
  return Math.random().toString(36).slice(2, 10) || 'srv';
}

export function serverBase(address: string): string {
  const typed = (address || '').trim();
  if (!typed) return '';
  const scheme = /^[a-z][a-z0-9+.-]*:\/\//i.exec(typed)?.[0] ?? '';
  let rest = typed.slice(scheme.length).replace(/\/+$/, '');
  if (rest.endsWith(TRANSCRIPTIONS_PATH)) {
    rest = rest.slice(0, -TRANSCRIPTIONS_PATH.length).replace(/\/+$/, '');
  }
  // Nothing left, or a path with no host in front of it.
  if (!rest || rest.startsWith('/')) return '';
  if (!rest.includes('/')) rest += '/v1';
  return (scheme || 'http://') + rest;
}
