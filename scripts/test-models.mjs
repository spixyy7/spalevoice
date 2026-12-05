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
import { providerFor, missingKeyFor, elevenModelId, isLocalModel } from '../src/shared/models.ts';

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

// ── The gate the engine actually asks ───────────────────────────────────────

test('an OpenAI model needs the OpenAI key and nothing else', () => {
  assert.equal(missingKeyFor('gpt-transcribe', false, false), 'openai');
  assert.equal(missingKeyFor('gpt-transcribe', false, true), 'openai', 'an ElevenLabs key does not stand in');
  assert.equal(missingKeyFor('gpt-transcribe', true, false), null);
});

test('Scribe needs the ElevenLabs key — and an OpenAI key does not unlock it', () => {
  assert.equal(missingKeyFor('scribe-v2', true, false), 'elevenlabs');
  assert.equal(missingKeyFor('scribe-v2', false, false), 'elevenlabs');
});

test('Scribe with only an ElevenLabs key can start — this was the bug', () => {
  assert.equal(missingKeyFor('scribe-v2', false, true), null);
  assert.equal(missingKeyFor('scribe_v1', false, true), null);
});

test('a local model needs no key at all — this was the other half of it', () => {
  assert.equal(missingKeyFor('local-small', false, false), null);
  assert.equal(missingKeyFor('local-large-v3', false, false), null);
});

test('having every key never blocks anything', () => {
  for (const m of ['gpt-transcribe', 'scribe-v2', 'local-small', 'anything']) {
    assert.equal(missingKeyFor(m, true, true), null, m);
  }
});
