#!/usr/bin/env node
/**
 * Smoke-test the configured transcription provider WITHOUT launching Electron.
 *
 *   node scripts/probe-transcribe.mjs
 *
 * Reads OPENAI_API_KEY / OPENAI_BASE_URL / SPALEVOICE_MODEL from .env (same
 * resolution the app uses for the repo file), synthesizes ~1s of quiet 16kHz
 * mono PCM, and sends ONE transcription request using the exact same request
 * shape as src/main/transcribe-openai.ts. Prints the HTTP status + body.
 *
 * A 200 + JSON (even with empty text) means endpoint + key + request format all
 * work. A 4xx prints the provider's error so you can see what's wrong.
 */

import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** <userData> for an unpackaged Electron app. The app reads this file at HIGHER
 *  precedence than the repo .env — Settings writes the key here — so a probe
 *  that ignores it can report a state the app never sees. */
function userDataDir() {
  if (process.platform === 'win32') return path.join(process.env.APPDATA || '', 'Electron');
  if (process.platform === 'darwin') return path.join(os.homedir(), 'Library', 'Application Support', 'Electron');
  return path.join(os.homedir(), '.config', 'Electron');
}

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

/** Minimal valid 16kHz mono 16-bit PCM WAV with low-amplitude noise (~1s). */
function makeWavBase64(seconds = 1) {
  const sr = 16000, n = sr * seconds;
  const data = Buffer.alloc(n * 2);
  for (let i = 0; i < n; i++) data.writeInt16LE(Math.floor((Math.random() - 0.5) * 600), i * 2);
  const head = Buffer.alloc(44);
  head.write('RIFF', 0); head.writeUInt32LE(36 + data.length, 4); head.write('WAVE', 8);
  head.write('fmt ', 12); head.writeUInt32LE(16, 16); head.writeUInt16LE(1, 20);
  head.writeUInt16LE(1, 22); head.writeUInt32LE(sr, 24); head.writeUInt32LE(sr * 2, 28);
  head.writeUInt16LE(2, 32); head.writeUInt16LE(16, 34);
  head.write('data', 36); head.writeUInt32LE(data.length, 40);
  return Buffer.concat([head, data]).toString('base64');
}

// Lowest precedence first, so later files win — mirrors config.ts.
const env = { ...process.env, ...parseEnv(path.join(ROOT, '.env')), ...parseEnv(path.join(userDataDir(), '.env')) };
const key = env.OPENAI_API_KEY;
const rawBase = (env.OPENAI_BASE_URL || 'https://api.openai.com/v1').replace(/\/+$/, '');
// A sk-or- key forces OpenRouter, exactly as the app does.
const baseUrl = (key?.startsWith('sk-or-') && !/openrouter\.ai/i.test(rawBase))
  ? 'https://openrouter.ai/api/v1'
  : rawBase;
const isOpenRouter = /openrouter\.ai/i.test(baseUrl);
let model = env.SPALEVOICE_MODEL || 'gpt-transcribe';
if (isOpenRouter && !model.includes('/')) model = `openai/${model}`;

if (!key || key === 'sk-...') {
  console.error('✗ No OPENAI_API_KEY in .env — set it first.');
  process.exit(1);
}
console.log(`Provider : ${isOpenRouter ? 'OpenRouter' : 'OpenAI'}`);
console.log(`Base URL : ${baseUrl}`);
console.log(`Model    : ${model}`);
console.log(`Key      : ${key.slice(0, 6)}…${key.slice(-4)}`);
console.log('Sending 1s probe WAV …\n');

const wav = makeWavBase64(1);
const url = `${baseUrl}/audio/transcriptions`;

let res;
if (isOpenRouter) {
  res = await fetch(url, {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${key}`,
      'Content-Type': 'application/json',
      'HTTP-Referer': 'https://github.com/spixyy7/spalevoice',
      'X-Title': 'SpaleVoice',
    },
    body: JSON.stringify({ model, input_audio: { data: wav, format: 'wav' } }),
  });
} else {
  const form = new FormData();
  form.append('model', model);
  form.append('response_format', 'json');
  form.append('temperature', '0');
  form.append('file', new Blob([Buffer.from(wav, 'base64')], { type: 'audio/wav' }), 'speech.wav');
  res = await fetch(url, { method: 'POST', headers: { Authorization: `Bearer ${key}` }, body: form });
}

const text = await res.text();
let body; try { body = JSON.parse(text); } catch { body = text; }
console.log(`HTTP ${res.status} ${res.statusText}`);
console.log(typeof body === 'string' ? body.slice(0, 600) : JSON.stringify(body, null, 2).slice(0, 800));

if (res.ok && body && typeof body === 'object' && 'text' in body) {
  console.log(`\n✓ SUCCESS — provider accepted the request format. Transcribed text: ${JSON.stringify(body.text)}`);
  process.exitCode = 0;
} else {
  console.log(`\n✗ Request failed — see status/body above.`);
  process.exitCode = 2;
}
