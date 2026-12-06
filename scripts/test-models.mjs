#!/usr/bin/env node
/**
 * Which vendor a model name means, and which key it therefore needs.
 *
 *   node --test scripts/test-models.mjs
 *
 * Three places act on this answer — the transcription client picks an endpoint
 * and a key, the config layer decides whether the microphone may open at all,
 * and the settings window decides which key box to warn about. They used to
 * work it out separately and they disagreed: the engine asked "is there an
 * OpenAI key" for every model, so Scribe was unreachable for anyone who had
 * pasted an ElevenLabs key, and a model running on the person's own computer
 * was gated behind paying a vendor.
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { providerFor, missingKeyFor, elevenModelId, isLocalModel, isServerModel, serverBase, SERVER_MODEL } from '../src/shared/models.ts';

// ── Routing ─────────────────────────────────────────────────────────────────

test('OpenAI models route to OpenAI', () => {
  for (const m of ['gpt-transcribe', 'gpt-4o-transcribe', 'gpt-4o-mini-transcribe', 'whisper-1']) {
    assert.equal(providerFor(m), 'openai', m);
  }
});

test('Scribe routes to ElevenLabs, however it is spelled', () => {
  for (const m of ['scribe-v2', 'scribe_v2', 'Scribe-V2', 'SCRIBE_V1', 'scribe-v1']) {
    assert.equal(providerFor(m), 'elevenlabs', m);
    assert.ok(elevenModelId(m), `${m} must resolve to an ElevenLabs id`);
  }
});

test('the ElevenLabs id uses the separator their API wants', () => {
  assert.equal(elevenModelId('scribe-v2'), 'scribe_v2');
  assert.equal(elevenModelId('scribe_v1'), 'scribe_v1');
  assert.equal(elevenModelId('gpt-transcribe'), null);
});

test('a model kept on this computer routes nowhere', () => {
  for (const m of ['local-small', 'local-medium', 'local-large-v3']) {
    assert.equal(providerFor(m), 'local', m);
    assert.ok(isLocalModel(m), m);
  }
  assert.ok(!isLocalModel('gpt-transcribe'));
});

test('an unknown model is treated as OpenAI-compatible, not as broken', () => {
  // OPENAI_BASE_URL can point at anything that speaks the same API.
  assert.equal(providerFor('some-other-model'), 'openai');
  assert.equal(providerFor(''), 'openai');
});

test('the own-server id routes to your own server and nothing else does', () => {
  assert.equal(SERVER_MODEL, 'own-server');
  assert.equal(providerFor('own-server'), 'server');
  assert.ok(isServerModel(' own-server '));
  // The name the server is asked for is a setting; it never decides the route.
  for (const m of ['whisper-1', 'own-server-2', 'local-own-server', 'server']) {
    assert.notEqual(providerFor(m), 'server', m);
  }
});

// ── The gate the engine actually asks ───────────────────────────────────────

test('an OpenAI model needs the OpenAI key and nothing else', () => {
  assert.equal(missingKeyFor('gpt-transcribe', false, false, false), 'openai');
  assert.equal(missingKeyFor('gpt-transcribe', false, true, true), 'openai', 'neither an ElevenLabs key nor a server stands in');
  assert.equal(missingKeyFor('gpt-transcribe', true, false, false), null);
});

test('Scribe needs the ElevenLabs key — and an OpenAI key does not unlock it', () => {
  assert.equal(missingKeyFor('scribe-v2', true, false, false), 'elevenlabs');
  assert.equal(missingKeyFor('scribe-v2', false, false, false), 'elevenlabs');
});

test('Scribe with only an ElevenLabs key can start — this was the bug', () => {
  assert.equal(missingKeyFor('scribe-v2', false, true, false), null);
  assert.equal(missingKeyFor('scribe_v1', false, true, false), null);
});

test('a local model needs no key at all — this was the other half of it', () => {
  assert.equal(missingKeyFor('local-small', false, false, false), null);
  assert.equal(missingKeyFor('local-large-v3', false, false, false), null);
});

test('your own server needs an address, and no key of any vendor', () => {
  assert.equal(missingKeyFor('own-server', true, true, false), 'server', 'a key from another vendor does not stand in for an address');
  assert.equal(missingKeyFor('own-server', false, false, true), null, 'a key is optional');
});

test('having everything never blocks anything', () => {
  for (const m of ['gpt-transcribe', 'scribe-v2', 'local-small', 'own-server', 'anything']) {
    assert.equal(missingKeyFor(m, true, true, true), null, m);
  }
});

// ── The address of your own server ──────────────────────────────────────────
// The same list `server_base` in src-tauri/src/config.rs is tested against: the
// window shows one and the host sends the request to the other.

const ADDRESSES = JSON.parse(fs.readFileSync(new URL('./server-addresses.json', import.meta.url), 'utf8'));

test('a typed address becomes the base URL the request is sent under', () => {
  assert.ok(ADDRESSES.length > 10);
  for (const [typed, base] of ADDRESSES) {
    assert.equal(serverBase(typed), base, JSON.stringify(typed));
  }
});

test('a saved address reads back as itself', () => {
  // The window saves the base, and the host works it out again from what was
  // saved. A second pass that moved it would send the request somewhere else.
  for (const [, base] of ADDRESSES) {
    assert.equal(serverBase(base), base, base);
  }
});

test('something that is not an address at all is no address', () => {
  assert.equal(serverBase(undefined), '');
  assert.equal(serverBase(null), '');
});
