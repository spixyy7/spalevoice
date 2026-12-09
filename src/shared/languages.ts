// ─── Which languages the selected model hears ────────────────────────────────
// The dictation language used to be one of four — auto, Serbian, English,
// Chinese — whatever the model. That offered Serbian to Parakeet, which knows
// only English, and kept German from Whisper, which knows a hundred languages.
// Now every model answers for itself: the picker lists what the selected model
// hears and nothing else.
//
// The lists are languages.json, which the host compiles in as well, so the
// list somebody picks from and the list the host accepts are one list. The
// rules below that choose a list for a model are `support_for` in
// src-tauri/src/langs.rs, written a second time; its tests pin the cases.
//
// `sr-en` is the value that means auto-detect. Every config.json written so
// far spells it that way.

import data from './languages.json';
import type { UiLang } from './i18n';

export const AUTO = 'sr-en';

export type LangSet =
  | 'whisper' | 'whisper-v3' | 'openai' | 'scribe' | 'cohere' | 'parakeet-v3' | 'english' | 'serbian';

/** A list, and whether the model can also be left to work the language out. */
export interface LangSupport { set: LangSet; auto: boolean }

const SETS = data.sets as Record<string, string[]>;
const ENGLISH_NAMES = data.names as Record<string, string>;

const detects = (set: LangSet): LangSupport => ({ set, auto: true });
const toldOnly = (set: LangSet): LangSupport => ({ set, auto: false });

/** A set's languages, in the order the JSON gives them. The first is the one
 *  a model that cannot detect is run in when nothing else applies. */
export function codesOf(set: LangSet): string[] {
  if (set === 'whisper-v3') return [...SETS.whisper, ...SETS['whisper-v3-adds']];
  return SETS[set] ?? [];
}

export const isKnownLang = (code: string): boolean =>
  Object.prototype.hasOwnProperty.call(ENGLISH_NAMES, code);

/** Whisper's `.en` models, by name: `medium.en`, `faster-whisper-base.en`. */
const englishOnlyName = (n: string) => /\.en(?![a-z0-9])/.test(n);

/** A model known only by its name — on the person's own server, or behind an
 *  OpenAI-compatible address. A name that says nothing else is Whisper. */
function byName(name: string): LangSupport {
  const n = name.trim().toLowerCase();
  if (n.includes('parakeet')) return n.includes('v3') ? detects('parakeet-v3') : toldOnly('english');
  if (n.includes('cohere')) return toldOnly('cohere');
  if (n.includes('scribe')) return detects('scribe');
  if (n.startsWith('gpt-') || n.startsWith('openai/gpt-')) return detects('openai');
  if (n.includes('distil') || englishOnlyName(n)) return toldOnly('english');
  if (n.includes('large-v3') || n.includes('turbo')) return detects('whisper-v3');
  return detects('whisper');
}

function local(id: string): LangSupport {
  switch (id) {
    case 'parakeet-v2': return toldOnly('english');
    case 'cohere-transcribe': return toldOnly('cohere');
    case 'small-sr':
    case 'large-v3-sr': return toldOnly('serbian');
    default: {
      const n = id.toLowerCase();
      if (englishOnlyName(n)) return toldOnly('english');
      return n.includes('large-v3') ? detects('whisper-v3') : detects('whisper');
    }
  }
}

/** What the selected model hears. `serverModel` is the name the person's own
 *  server is asked for; it only matters while the model is `own-server`. */
export function supportFor(model: string, serverModel: string): LangSupport {
  const m = (model || '').trim();
  if (m.startsWith('local-')) return local(m.slice('local-'.length));
  if (m === 'own-server') return byName(serverModel.trim() || 'whisper');
  const n = m.toLowerCase();
  if (n.replace(/_/g, '-').startsWith('scribe-')) return detects('scribe');
  // OpenAI's own names, whisper-1 included: OpenAI's list, not Whisper's.
  if (n.startsWith('gpt-') || n.startsWith('openai/') || n === 'whisper-1') return detects('openai');
  return byName(n);
}

/** The language the next sentence is sent in: the one saved when the model
 *  hears it; otherwise auto-detect, or — for a model that cannot detect — its
 *  first language. What the host does, so the picker shows the truth. */
export function effectiveLang(model: string, serverModel: string, saved: string): string {
  const s = supportFor(model, serverModel);
  const codes = codesOf(s.set);
  const fallback = s.auto ? AUTO : (codes[0] ?? 'en');
  if (saved === AUTO || !isKnownLang(saved)) return fallback;
  return codes.includes(saved) ? saved : fallback;
}

// ─── Names ───────────────────────────────────────────────────────────────────
// A hundred languages cannot be written into three catalogues by hand, so the
// names come from the browser's own data, in the INTERFACE language: "German"
// for an English reader, "nemački" for a Serbian one, 德语 for a Chinese one.
// The catalogue's English name stands in where the browser has none.

/** Serbian is read in Latin here, as everywhere else in the app. */
const UI_LOCALE: Record<UiLang, string> = { en: 'en', sr: 'sr-Latn', zh: 'zh-Hans' };
export const uiLocale = (ui: UiLang): string => UI_LOCALE[ui] ?? 'en';

const namers = new Map<string, Intl.DisplayNames | null>();
function namer(locale: string): Intl.DisplayNames | null {
  if (!namers.has(locale)) {
    let n: Intl.DisplayNames | null = null;
    try { n = new Intl.DisplayNames([locale], { type: 'language', fallback: 'none' }); } catch { /* no data */ }
    namers.set(locale, n);
  }
  return namers.get(locale) ?? null;
}

const capital = (s: string, locale: string) => (s ? s.charAt(0).toLocaleUpperCase(locale) + s.slice(1) : s);

/** A language's name as the interface writes it. `inSentence` keeps the
 *  case the language uses mid-sentence ("samo engleski"); a list label is
 *  capitalised. */
export function langName(ui: UiLang, code: string, inSentence = false): string {
  const locale = uiLocale(ui);
  let name: string | undefined;
  try { name = namer(locale)?.of(code) ?? undefined; } catch { name = undefined; }
  if (!name || name === code) name = ENGLISH_NAMES[code] ?? code;
  return inSentence ? name : capital(name, locale);
}

/** How a language names itself — Deutsch, Русский, 日本語 — or '' when the
 *  browser does not know. Serbian names itself in Latin. */
export function langEndonym(code: string): string {
  const locale = code === 'sr' ? 'sr-Latn' : code;
  try {
    const n = namer(locale)?.of(code);
    return n && n !== code ? capital(n, locale) : '';
  } catch {
    return '';
  }
}

export const englishLangName = (code: string): string => ENGLISH_NAMES[code] ?? code;

/** Lowercase with the accents taken off, so "srp" finds Srpski and "nem"
 *  finds nemački. */
export const foldForSearch = (s: string): string =>
  s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
