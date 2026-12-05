#!/usr/bin/env node
/**
 * Compare transcription models on YOUR audio, in YOUR language.
 *
 *   node scripts/bench-stt.mjs <file.wav|dir> [options]
 *   npm run bench:stt -- <file.wav|dir> [options]
 *
 * Options
 *   --truth "<text>"      Ground truth for a single file → prints WER and CER.
 *   --truth-file <path>   Same, read from a file (one line per audio file when
 *                         benchmarking a directory, in sorted filename order).
 *   --lang sr|en|auto     Language hint. Default: sr.
 *   --models a,b,c        Override the model set (bare names or OR slugs).
 *   --prompt "<text>"     Vocabulary biasing to send with every request.
 *   --repeat N            Run each model N times (default 1) and average latency.
 *
 * Why this exists: published speech-to-text leaderboards are English-only. The
 * models that win them are not necessarily the ones that hear Serbian best —
 * and some (MAI-Transcribe, Nova-3) don't support Serbian at all. The only
 * measurement that settles it is your own voice through your own mic.
 *
 * Getting real audio: run the app with SPALEVOICE_DUMP_AUDIO=1, dictate a few
 * sentences, then point this script at <userData>/debug-audio. Those files are
 * exactly what the model receives — same resampling, same normalization, same
 * VAD boundaries.
 *
 * Cost: each run transcribes every clip once per model. A handful of short
 * clips is a fraction of a cent; a directory of long ones is not free.
 */

import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

// Serbian-capable models only. gpt-transcribe first (current default).
const DEFAULT_MODELS = [
  'gpt-transcribe',
  'gpt-4o-transcribe',
  'gpt-4o-mini-transcribe',
  'whisper-large-v3',
  'chirp-3',
];

const OPENROUTER_SLUGS = {
  'gpt-transcribe': 'openai/gpt-transcribe',
  'gpt-4o-transcribe': 'openai/gpt-4o-transcribe',
  'gpt-4o-mini-transcribe': 'openai/gpt-4o-mini-transcribe',
  'whisper-1': 'openai/whisper-1',
  'whisper-large-v3': 'openai/whisper-large-v3',
  'whisper-large-v3-turbo': 'openai/whisper-large-v3-turbo',
  'chirp-3': 'google/chirp-3',
  'voxtral-mini-transcribe': 'mistralai/voxtral-mini-transcribe',
};

// ─── args ─────────────────────────────────────────────────────────────────────
function parseArgs(argv) {
  const out = { positional: [], lang: 'sr', repeat: 1 };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--truth') out.truth = argv[++i];
    else if (a === '--truth-file') out.truthFile = argv[++i];
    else if (a === '--lang') out.lang = argv[++i];
    else if (a === '--models') out.models = argv[++i].split(',').map((s) => s.trim()).filter(Boolean);
    else if (a === '--prompt') out.prompt = argv[++i];
    else if (a === '--repeat') out.repeat = Math.max(1, parseInt(argv[++i], 10) || 1);
    else if (a.startsWith('--')) { console.error(`Unknown option: ${a}`); process.exit(1); }
    else out.positional.push(a);
  }
  return out;
}

// ─── env (same precedence the app uses) ───────────────────────────────────────
function parseEnv(file) {
  const out = {};
  if (!fs.existsSync(file)) return out;
  for (const raw of fs.readFileSync(file, 'utf8').split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    const eq = line.indexOf('=');
    if (eq <= 0) continue;
    let v = line.slice(eq + 1).trim();
    if ((v.startsWith('"') && v.endsWith('"')) || (v.startsWith("'") && v.endsWith("'"))) v = v.slice(1, -1);
    out[line.slice(0, eq).trim()] = v;
  }
  return out;
}

/** <userData> for an unpackaged Electron app is %APPDATA%\Electron (Windows) /
 *  ~/.config/Electron (Linux) / ~/Library/Application Support/Electron (macOS). */
function userDataDir() {
  if (process.platform === 'win32') return path.join(process.env.APPDATA || '', 'Electron');
  if (process.platform === 'darwin') return path.join(os.homedir(), 'Library', 'Application Support', 'Electron');
  return path.join(os.homedir(), '.config', 'Electron');
}

// Lowest precedence first, so later files win — mirrors config.ts.
const env = {
  ...process.env,
  ...parseEnv(path.join(ROOT, '.env')),
  ...parseEnv(path.join(userDataDir(), '.env')),
};

// ─── scoring ──────────────────────────────────────────────────────────────────
/** Levenshtein distance over an array of tokens (words) or characters. */
function editDistance(a, b) {
  if (!a.length) return b.length;
  if (!b.length) return a.length;
  let prev = new Array(b.length + 1);
  for (let j = 0; j <= b.length; j++) prev[j] = j;
  for (let i = 1; i <= a.length; i++) {
    const cur = new Array(b.length + 1);
    cur[0] = i;
    for (let j = 1; j <= b.length; j++) {
      cur[j] = Math.min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    }
    prev = cur;
  }
  return prev[b.length];
}

/** Normalize for scoring: lowercase, drop punctuation, collapse whitespace.
 *  Diacritics are KEPT — "ne moze" vs "ne može" is a real error for dictation. */
function normalizeForScore(s) {
  return (s || '')
    .toLowerCase()
    .replace(/[.,!?;:…"“”„'’()\[\]{}]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

function score(hyp, ref) {
  const h = normalizeForScore(hyp);
  const r = normalizeForScore(ref);
  if (!r) return null;
  const hw = h ? h.split(' ') : [];
  const rw = r.split(' ');
  return {
    wer: editDistance(hw, rw) / rw.length,
    cer: editDistance([...h], [...r]) / r.length,
  };
}

// ─── request ──────────────────────────────────────────────────────────────────
function resolveModel(bare, isOpenRouter) {
  const m = bare.trim();
  if (isOpenRouter) return m.includes('/') ? m : (OPENROUTER_SLUGS[m] || `openai/${m}`);
  return m.startsWith('openai/') ? m.slice('openai/'.length) : m;
}

async function transcribe({ url, key, isOpenRouter, model, wav, lang, prompt }) {
  const hint = lang === 'auto' ? null : lang;
  const started = Date.now();
  let res;
  if (isOpenRouter) {
    const body = {
      model,
      input_audio: { data: wav.toString('base64'), format: 'wav' },
      temperature: 0,
      response_format: 'json',
    };
    if (hint) body.language = hint;
    if (prompt) body.provider = { options: { openai: { prompt }, azure: { prompt }, groq: { prompt } } };
    res = await fetch(url, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${key}`,
        'Content-Type': 'application/json',
        'HTTP-Referer': 'https://github.com/spixyy7/spalevoice',
        'X-Title': 'SpaleVoice',
      },
      body: JSON.stringify(body),
    });
  } else {
    const form = new FormData();
    form.append('model', model);
    form.append('response_format', 'json');
    form.append('temperature', '0');
    if (hint) form.append('language', hint);
    if (prompt) form.append('prompt', prompt);
    form.append('file', new Blob([wav], { type: 'audio/wav' }), 'speech.wav');
    res = await fetch(url, { method: 'POST', headers: { Authorization: `Bearer ${key}` }, body: form });
  }
  const ms = Date.now() - started;
  const raw = await res.text();
  let body;
  try { body = JSON.parse(raw); } catch { body = null; }
  if (!res.ok) {
    return { ms, error: `HTTP ${res.status}: ${body?.error?.message || raw.slice(0, 160)}` };
  }
  return { ms, text: (body?.text || '').toString().trim(), cost: body?.usage?.cost };
}

// ─── main ─────────────────────────────────────────────────────────────────────
const args = parseArgs(process.argv.slice(2));
if (!args.positional.length) {
  console.error('Usage: node scripts/bench-stt.mjs <file.wav|dir> [--truth "..."] [--lang sr] [--models a,b] [--prompt "..."] [--repeat N]');
  process.exit(1);
}

const target = path.resolve(args.positional[0]);
if (!fs.existsSync(target)) { console.error(`Not found: ${target}`); process.exit(1); }
const files = fs.statSync(target).isDirectory()
  ? fs.readdirSync(target).filter((f) => f.toLowerCase().endsWith('.wav')).sort().map((f) => path.join(target, f))
  : [target];
if (!files.length) { console.error(`No .wav files in ${target}`); process.exit(1); }

let truths = [];
if (args.truthFile) truths = fs.readFileSync(path.resolve(args.truthFile), 'utf8').split(/\r?\n/);
else if (args.truth) truths = [args.truth];

const key = env.OPENAI_API_KEY;
if (!key || key === 'sk-...') { console.error('✗ No OPENAI_API_KEY — set it in .env first.'); process.exit(1); }
const rawBase = (env.OPENAI_BASE_URL || 'https://api.openai.com/v1').replace(/\/+$/, '');
const baseUrl = (key.startsWith('sk-or-') && !/openrouter\.ai/i.test(rawBase))
  ? 'https://openrouter.ai/api/v1'
  : rawBase;
const isOpenRouter = /openrouter\.ai/i.test(baseUrl);
const url = `${baseUrl}/audio/transcriptions`;
const models = args.models || DEFAULT_MODELS;

console.log(`Provider : ${isOpenRouter ? 'OpenRouter' : 'OpenAI'} (${baseUrl})`);
console.log(`Key      : ${key.slice(0, 6)}…${key.slice(-4)}`);
console.log(`Language : ${args.lang}`);
console.log(`Clips    : ${files.length}${args.repeat > 1 ? ` × ${args.repeat} runs` : ''}`);
console.log(`Models   : ${models.join(', ')}`);
if (args.prompt) console.log(`Prompt   : ${JSON.stringify(args.prompt)}`);
console.log('');

const summary = [];

for (const bare of models) {
  const model = resolveModel(bare, isOpenRouter);
  console.log(`── ${bare}${model !== bare ? `  (${model})` : ''} ─────────────────────────`);
  let totalMs = 0;
  let totalCost = 0;
  let costKnown = false;
  const werList = [];
  const cerList = [];
  let failed = 0;

  for (let i = 0; i < files.length; i++) {
    const wav = fs.readFileSync(files[i]);
    const truth = truths[i]?.trim();
    let last = null;
    for (let r = 0; r < args.repeat; r++) {
      last = await transcribe({ url, key, isOpenRouter, model, wav, lang: args.lang, prompt: args.prompt });
      totalMs += last.ms;
      if (typeof last.cost === 'number') { totalCost += last.cost; costKnown = true; }
      if (last.error) break;
    }
    const name = path.basename(files[i]);
    if (last.error) {
      failed++;
      console.log(`  ${name}: ✗ ${last.error}`);
      continue;
    }
    const s = truth ? score(last.text, truth) : null;
    if (s) { werList.push(s.wer); cerList.push(s.cer); }
    const tag = s ? `  [WER ${(s.wer * 100).toFixed(1)}%  CER ${(s.cer * 100).toFixed(1)}%]` : '';
    console.log(`  ${name} (${last.ms} ms)${tag}`);
    console.log(`    ${last.text || '(empty)'}`);
    if (truth) console.log(`    ref: ${truth}`);
  }

  const runs = files.length * args.repeat;
  const avgMs = Math.round(totalMs / Math.max(1, runs));
  const wer = werList.length ? werList.reduce((a, b) => a + b, 0) / werList.length : null;
  const cer = cerList.length ? cerList.reduce((a, b) => a + b, 0) / cerList.length : null;
  summary.push({ bare, avgMs, wer, cer, cost: costKnown ? totalCost : null, failed });
  console.log('');
}

console.log('── Summary ───────────────────────────────────────────');
const rank = summary.slice().sort((a, b) => {
  if (a.wer == null && b.wer == null) return a.avgMs - b.avgMs;
  if (a.wer == null) return 1;
  if (b.wer == null) return -1;
  return a.wer - b.wer;
});
for (const r of rank) {
  const parts = [
    r.bare.padEnd(24),
    `${String(r.avgMs).padStart(6)} ms`,
    r.wer != null ? `WER ${(r.wer * 100).toFixed(1).padStart(5)}%` : 'WER     —',
    r.cer != null ? `CER ${(r.cer * 100).toFixed(1).padStart(5)}%` : 'CER     —',
    r.cost != null ? `$${r.cost.toFixed(5)}` : '',
    r.failed ? `(${r.failed} failed)` : '',
  ];
  console.log('  ' + parts.join('  ').trimEnd());
}
if (!truths.length) {
  console.log('\n  No --truth given, so WER/CER are blank — read the transcripts above and judge by eye,');
  console.log('  or re-run with --truth "what you actually said" for real numbers.');
}
