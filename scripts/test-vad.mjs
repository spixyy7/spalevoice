#!/usr/bin/env node
/**
 * What the voice-activity detector must and must not open a segment for.
 *
 *   node --test scripts/test-vad.mjs
 *
 * Every case here was a real complaint about "noise suppression not working",
 * and each one is really a question about the gate: what gets recorded, what
 * gets uploaded, and what happens to the microphone afterwards.
 *
 * The frame handler is driven directly rather than through `start()`, because
 * the alternative is an actual microphone in an actual room — and because the
 * failures being pinned down here (a cough deafening the gate, a fan making it
 * deaf from the outset) take minutes of real audio to reproduce and four lines
 * of synthetic audio to prove.
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import './test-support.mjs';

const { MicRecorder } = await import('../src/renderer/engine/recorder.ts');
const { SpeechBand } = await import('../src/renderer/engine/dsp.ts');

const RATE = 16000;
const FRAME = 1024;
const FRAME_MS = (FRAME / RATE) * 1000;   // 64

/** A recorder wired up as `start()` would have left it, minus the microphone. */
function makeRecorder(opts = {}) {
  const segments = [];
  const rec = new MicRecorder({ onSegment: (s) => segments.push(s), ...opts });
  rec.sampleRate = RATE;
  rec.frameMs = FRAME_MS;
  rec.band = new SpeechBand(RATE, FRAME);
  rec.levels = new Float32Array(Math.max(8, Math.round(2500 / FRAME_MS)));
  rec.levelAt = 0;
  rec.levelCount = 0;
  rec.warmupLeftMs = 450;
  return { rec, segments };
}

function makeRng(seed = 4242) {
  let s = seed >>> 0;
  return () => { s = (s * 1664525 + 1013904223) >>> 0; return (s / 0x100000000) * 2 - 1; };
}
const rng = makeRng();

/** Broadband room tone — a fan, a computer, a street through a window. */
function room(amp) {
  const f = new Float32Array(FRAME);
  for (let i = 0; i < FRAME; i++) f[i] = amp * rng();
  return f;
}

/** Something in the band a voice lives in. Two harmonics so it is not a bare
 *  sine, plus a little breath. */
let phase = 0;
function speech(amp) {
  const f = new Float32Array(FRAME);
  for (let i = 0; i < FRAME; i++, phase++) {
    f[i] = amp * (Math.sin((2 * Math.PI * 210 * phase) / RATE) + 0.5 * Math.sin((2 * Math.PI * 630 * phase) / RATE))
      + amp * 0.08 * rng();
  }
  return f;
}

/** Rumble and mains hum: loud, and none of it above 100 Hz. */
function rumble(amp) {
  const f = new Float32Array(FRAME);
  for (let i = 0; i < FRAME; i++, phase++) {
    f[i] = amp * (Math.sin((2 * Math.PI * 50 * phase) / RATE) + Math.sin((2 * Math.PI * 38 * phase) / RATE));
  }
  return f;
}

/** One frame with a sharp transient in it — a key, a mouse, a knock. */
function click(amp) {
  const f = room(0.002);
  for (let i = 400; i < 460; i++) f[i] += amp * Math.exp(-(i - 400) / 12) * (i % 2 ? 1 : -1);
  return f;
}

const feed = (rec, make, ms) => {
  for (let t = 0; t < ms; t += FRAME_MS) rec.onFrame(make());
};

// ── What must never be recorded ─────────────────────────────────────────────

test('an empty room produces nothing at all', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 6000);
  rec.stop();
  assert.equal(segments.length, 0);
});

test('a keyboard click is not an utterance', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 2000);
  rec.onFrame(click(0.6));
  feed(rec, () => room(0.003), 3000);
  rec.stop();
  assert.equal(segments.length, 0, 'a 5 ms transient must not be uploaded as speech');
});

test('rumble and mains hum do not open the gate however loud they are', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => rumble(0.25), 6000);
  rec.stop();
  assert.equal(segments.length, 0, '50 Hz is not speech at any level');
});

// ── What must always be recorded ────────────────────────────────────────────

test('somebody speaking produces exactly one segment', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 1000);
  feed(rec, () => speech(0.09), 1500);
  feed(rec, () => room(0.003), 1500);
  rec.stop();
  assert.equal(segments.length, 1);
  // Pre-roll + the speech + the silence hang, give or take a frame.
  const seconds = segments[0].length / RATE;
  assert.ok(seconds > 1.5 && seconds < 3.5, `segment was ${seconds.toFixed(2)}s`);
});

/** How many frames of a segment are speech rather than room. */
function speechFrames(segment) {
  const rms = [];
  for (let at = 0; at + FRAME <= segment.length; at += FRAME) {
    let sum = 0;
    for (let i = at; i < at + FRAME; i++) sum += segment[i] * segment[i];
    rms.push(Math.sqrt(sum / FRAME));
  }
  const loudest = Math.max(...rms);
  return rms.filter((v) => v > loudest * 0.3).length;
}

// The pill says "listening" at the key press, so people start talking at once.
// The warm-up used to throw its audio away, and with it the front of the first
// word of every dictation.
test('a sentence begun during the warm-up keeps its beginning', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 128);
  const spoken = Math.round(1500 / FRAME_MS);
  feed(rec, () => speech(0.09), 1500);       // starts 128 ms in; the warm-up is 450 ms
  feed(rec, () => room(0.003), 1500);
  rec.stop();
  assert.equal(segments.length, 1);
  const kept = speechFrames(segments[0]);
  assert.ok(kept >= spoken - 1, `${kept} of ${spoken} frames of speech survived`);
});

// What the warm-up is for has not changed: nothing heard during it may open a
// segment by itself — the start chime through a loudspeaker is the usual case.
test('a sound that begins and ends inside the warm-up opens nothing', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => speech(0.09), 320);
  feed(rec, () => room(0.003), 3000);
  rec.stop();
  assert.equal(segments.length, 0);
});

test('two sentences with a pause between them are two segments', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 800);
  feed(rec, () => speech(0.09), 1200);
  feed(rec, () => room(0.003), 1600);
  feed(rec, () => speech(0.09), 1200);
  feed(rec, () => room(0.003), 1600);
  rec.stop();
  assert.equal(segments.length, 2);
});

// ── Where a long sentence is cut ────────────────────────────────────────────

test('a one-word answer is an utterance', () => {
  // "Da." — about a fifth of a second of vowel. It sat exactly on the old
  // 220 ms line, so whether it was typed depended on where a frame fell.
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 1000);
  feed(rec, () => speech(0.09), 3 * FRAME_MS);
  feed(rec, () => room(0.003), 1500);
  rec.stop();
  assert.equal(segments.length, 1, 'three frames of speech is a word, not a click');
});

test('somebody who does not pause is cut at a breath, not in the middle of a word', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 800);
  // Thirteen seconds of talking with only short gaps between clauses — none of
  // them long enough to end an utterance on its own.
  feed(rec, () => speech(0.09), 13000);
  feed(rec, () => room(0.003), 400);        // a breath
  feed(rec, () => speech(0.09), 3000);
  feed(rec, () => room(0.003), 1600);
  rec.stop();
  assert.equal(segments.length, 2, 'the breath after twelve seconds is where it splits');
  const first = segments[0].length / RATE;
  assert.ok(first > 13 && first < 14.5, `first part was ${first.toFixed(2)}s — it must run to the breath`);
});

test('a short gap early in a sentence does not split it', () => {
  // The same 400 ms breath, four seconds in: one thought, one segment.
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 800);
  feed(rec, () => speech(0.09), 4000);
  feed(rec, () => room(0.003), 400);
  feed(rec, () => speech(0.09), 3000);
  feed(rec, () => room(0.003), 1600);
  rec.stop();
  assert.equal(segments.length, 1);
});

test('speech with no gap at all is still cut, and none of it is lost', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 800);
  feed(rec, () => speech(0.09), 40000);
  feed(rec, () => room(0.003), 1600);
  rec.stop();
  assert.equal(segments.length, 2);
  for (const s of segments) {
    assert.ok(s.length / RATE <= 26.6, `a segment ran to ${(s.length / RATE).toFixed(1)}s`);
  }
  // Everything said is in one of the two: 40 s of speech, plus lead-in and tail.
  const total = segments.reduce((n, s) => n + s.length, 0) / RATE;
  assert.ok(total >= 40, `only ${total.toFixed(1)}s of 40 s survived the cut`);
});

// ── The failures this was rewritten for ─────────────────────────────────────

test('a cough does not leave the microphone deaf', () => {
  // The old estimator averaged every non-speech frame into the floor and only
  // moved while the gate was shut, so one loud noise raised the bar and there
  // was no way back down. This is that scenario, and the speech afterwards has
  // to be heard.
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 1500);
  feed(rec, () => speech(0.5), 400);        // the cough: loud, and over quickly
  feed(rec, () => room(0.003), 3000);       // long enough to recover in
  const before = segments.length;
  feed(rec, () => speech(0.09), 1200);      // an ordinary sentence
  feed(rec, () => room(0.003), 1500);
  rec.stop();
  assert.ok(segments.length > before, 'the sentence after the cough was never heard');
});

test('a fan running from the very start does not make the app deaf', () => {
  // Steady broadband noise loud enough that "speech must clear the room by
  // 9 dB" would price the speaker out of being heard at all. The threshold
  // ceiling is what stops that, and anything it lets through that is NOT
  // speech is dropped later by the voiced-content check.
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.02), 2000);
  feed(rec, () => speech(0.12), 1500);
  feed(rec, () => room(0.02), 1500);
  rec.stop();
  assert.ok(segments.length >= 1, 'spoke over a fan and nothing was recorded');
});

test('the noise floor follows a room that gets louder without locking up', () => {
  const { rec } = makeRecorder();
  feed(rec, () => room(0.002), 3000);
  const quiet = rec.noiseFloor;
  feed(rec, () => room(0.02), 4000);
  const loud = rec.noiseFloor;
  feed(rec, () => room(0.002), 4000);
  const again = rec.noiseFloor;

  assert.ok(loud > quiet * 2, `floor did not rise with the room: ${quiet} -> ${loud}`);
  assert.ok(again < loud / 2, `floor did not come back down: ${loud} -> ${again}`);
  assert.ok(rec.noiseFloor <= 0.05, 'the floor must stay under its ceiling');
});

// ── Lifecycle ───────────────────────────────────────────────────────────────

test('stopping mid-sentence keeps the words already spoken', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 800);
  feed(rec, () => speech(0.09), 1200);
  rec.stop();                               // no trailing silence at all
  assert.equal(segments.length, 1, 'the last thing said must not be thrown away');
});

test('stop is safe to call twice, and on a recorder that never started', () => {
  const { rec, segments } = makeRecorder();
  rec.stop();
  rec.stop();
  assert.equal(segments.length, 0);
  const fresh = new MicRecorder({ onSegment: () => {} });
  fresh.stop();
});

test('the denoiser setting can be changed without restarting', () => {
  const { rec, segments } = makeRecorder({ noiseSuppression: 'off' });
  rec.setNoiseSuppression('strong');
  feed(rec, () => room(0.004), 800);
  feed(rec, () => speech(0.09), 1200);
  feed(rec, () => room(0.004), 1500);
  rec.stop();
  assert.equal(segments.length, 1);
  for (let i = 0; i < segments[0].length; i += 101) {
    assert.ok(Number.isFinite(segments[0][i]), 'denoised output must be finite');
  }
});

test('what comes out is normalised to a sane level, and never clipped', () => {
  const { rec, segments } = makeRecorder();
  feed(rec, () => room(0.003), 800);
  feed(rec, () => speech(0.02), 1500);       // a quiet speaker
  feed(rec, () => room(0.003), 1500);
  rec.stop();
  assert.equal(segments.length, 1);
  let peak = 0;
  for (const v of segments[0]) peak = Math.max(peak, Math.abs(v));
  assert.ok(peak <= 1, `clipped at ${peak}`);
  assert.ok(peak > 0.05, `a quiet speaker was left too quiet: peak ${peak.toFixed(3)}`);
});
