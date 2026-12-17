#!/usr/bin/env node
/**
 * What the recorder's resampler must do.
 *
 *   node --test scripts/test-recorder.mjs
 *
 * This path only runs when the runtime refuses a 16 kHz AudioContext and hands
 * back the device's native rate instead — but when it does run, everything the
 * model hears has been through it. The old version evaluated the filter at
 * `Math.round(i * ratio)`, which is exact when the ratio is a whole number
 * (48 kHz) and half a sample out when it is not (44.1 kHz). The numbers below
 * are what tells the two apart.
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import './test-support.mjs';

const { resample, MicRecorder } = await import('../src/renderer/engine/recorder.ts');
const { VoiceTurns } = await import('../src/renderer/engine/voiceTurns.ts');

/** Signal-to-noise of a resampled pure tone, in dB: project the output onto the
 *  tone it should be and call everything left over noise. Filter edges are
 *  skipped — they are transient, not error. */
function toneSnrDb(freq, inputRate, targetRate = 16000, seconds = 0.5) {
  const n = Math.round(inputRate * seconds);
  const x = new Float32Array(n);
  for (let i = 0; i < n; i++) x[i] = Math.sin((2 * Math.PI * freq * i) / inputRate);

  const y = resample(x, inputRate, targetRate);
  const from = 64;
  const to = y.length - 64;
  const m = to - from;

  let a = 0, b = 0, total = 0;
  for (let i = from; i < to; i++) {
    const phase = (2 * Math.PI * freq * i) / targetRate;
    a += y[i] * Math.cos(phase);
    b += y[i] * Math.sin(phase);
    total += y[i] * y[i];
  }
  a = (2 * a) / m;
  b = (2 * b) / m;
  const signal = (a * a + b * b) / 2;
  const noise = Math.max(total / m - signal, 1e-20);
  return 10 * Math.log10(signal / noise);
}

test('48 kHz — a whole-number ratio, and it had better stay perfect', () => {
  for (const f of [300, 1000, 3000, 3400]) {
    const snr = toneSnrDb(f, 48000);
    assert.ok(snr > 60, `${f} Hz: ${snr.toFixed(1)} dB`);
  }
});

test('44.1 kHz — the fractional ratio that used to warble', () => {
  // The half-sample jitter measured 38 dB at 300 Hz falling to 17 dB at 3.4 kHz,
  // which lands squarely on the fricatives Serbian needs kept apart (s/š, č/ć).
  for (const f of [300, 1000, 3000, 3400]) {
    const snr = toneSnrDb(f, 44100);
    assert.ok(snr > 55, `${f} Hz: ${snr.toFixed(1)} dB`);
  }
});

test('other real device rates are clean too', () => {
  for (const rate of [32000, 22050, 96000]) {
    const snr = toneSnrDb(1000, rate);
    assert.ok(snr > 55, `${rate} Hz -> 16 kHz at 1 kHz: ${snr.toFixed(1)} dB`);
  }
});

test('content above the new Nyquist is rejected, not folded back', () => {
  // 10 kHz cannot exist at 16 kHz. It must be attenuated, not aliased down to
  // 6 kHz where it would sit in the middle of the speech the model is reading.
  const n = 44100;
  const x = new Float32Array(n);
  for (let i = 0; i < n; i++) x[i] = Math.sin((2 * Math.PI * 10000 * i) / 44100);
  const y = resample(x, 44100, 16000);
  let sum = 0;
  for (let i = 64; i < y.length - 64; i++) sum += y[i] * y[i];
  const rms = Math.sqrt(sum / (y.length - 128));
  assert.ok(rms < 0.02, `10 kHz survived at rms ${rms.toFixed(4)}`);
});

/** A recorder without a microphone: the frames are handed to it. */
function listener(opts = {}) {
  const heard = { segments: 0, voice: [] };
  const rec = new MicRecorder({
    onSegment: () => { heard.segments++; },
    onVoiceState: (on, silentMs) => heard.voice.push(on ? 'on' : `off ${Math.round(silentMs)}`),
    ...opts,
  });
  rec.sampleRate = 16000;
  rec.frameMs = 64;
  rec.warmupLeftMs = 0;
  rec.levels = new Float32Array(39);
  const play = (level, ms) => {
    for (let t = 0; t < ms; t += 64) {
      rec.onFrame(Float32Array.from({ length: 1024 }, (_, i) => level * Math.sin((2 * Math.PI * 300 * i) / 16000)));
    }
  };
  return { rec, heard, play };
}

test('the end of speech says how long it has been quiet', () => {
  const { heard, play } = listener();
  play(0.0002, 600);
  play(0.2, 700);
  play(0.0002, 1500);
  assert.equal(heard.segments, 1);
  assert.deepEqual(heard.voice, ['on', 'off 832']);
});

test('real-time speech closes at 320 ms, stays quiet, then catches the next command', () => {
  const events = [];
  const { play } = listener({
    turnMs: 320,
    onSegment: () => events.push('speech'),
    onVoiceState: (on, ms) => events.push(on ? 'on' : ms),
  });
  play(0, 2200);
  assert.deepEqual(events, []);
  play(0.2, 700);
  play(0, 256);
  assert.deepEqual(events, ['on']);
  play(0, 64);
  assert.deepEqual(events, ['on', 'speech', 320]);
  play(0, 3000);
  play(0.2, 510);
  play(0, 1000);
  assert.deepEqual(events, ['on', 'speech', 320, 'on', 'speech', 320]);
});

test('recognition overlaps without merging or reversing two commands', async () => {
  const turns = new VoiceTurns();
  const first = Promise.withResolvers();
  const second = Promise.withResolvers();
  const log = [];
  const accept = (s) => log.push(s);
  turns.segment(() => first.promise, accept, assert.fail);
  turns.end(async () => { log.push('end'); });
  turns.segment(async () => { second.resolve(); return 'second'; }, accept, assert.fail);
  const done = turns.end(async () => { log.push('end'); });
  await second.promise;
  assert.deepEqual(log, []);
  first.resolve('first');
  await done;
  assert.deepEqual(log, ['first', 'end', 'second', 'end']);
});

test('failed recognition does not block the next command', async () => {
  const turns = new VoiceTurns();
  const log = [];
  turns.segment(async () => { throw Error('offline'); }, assert.fail, (err) => log.push(err.message));
  turns.end(async () => { log.push('end'); });
  turns.segment(async () => 'next', (s) => log.push(s), assert.fail);
  await turns.end(async () => { log.push('end'); });
  assert.deepEqual(log, ['offline', 'end', 'next', 'end']);
});

test('muted, nothing is heard, and what was said before is still handed on', () => {
  const { rec, heard, play } = listener();
  play(0.0002, 600);
  play(0.2, 700);
  rec.setMuted(true);
  assert.equal(heard.segments, 1);
  assert.deepEqual(heard.voice, ['on', 'off Infinity'], 'nothing more can come, so there is no pause to wait for');
  play(0.2, 2000);
  play(0, 4000);
  assert.equal(heard.segments, 1);
  rec.setMuted(false);
  // The room is as it was, not the silence of a muted track: no noise opens it.
  play(0.0002, 1000);
  assert.equal(heard.voice.length, 2);
  play(0.2, 700);
  play(0.0002, 1500);
  assert.equal(heard.segments, 2);
});

test('the same rate in is the same samples out', () => {
  const x = new Float32Array([0.1, -0.2, 0.3, -0.4]);
  assert.equal(resample(x, 16000, 16000), x);
});

test('output length matches the rate change', () => {
  const x = new Float32Array(48000);
  assert.equal(resample(x, 48000, 16000).length, 16000);
  assert.equal(resample(new Float32Array(44100), 44100, 16000).length, 16000);
});

test('a level is not invented or lost', () => {
  const n = 44100;
  const x = new Float32Array(n);
  for (let i = 0; i < n; i++) x[i] = 0.5 * Math.sin((2 * Math.PI * 440 * i) / 44100);
  const y = resample(x, 44100, 16000);
  let sum = 0;
  for (let i = 64; i < y.length - 64; i++) sum += y[i] * y[i];
  const rms = Math.sqrt(sum / (y.length - 128));
  const expected = 0.5 / Math.SQRT2;
  assert.ok(Math.abs(rms - expected) / expected < 0.02, `rms ${rms.toFixed(4)} vs ${expected.toFixed(4)}`);
});

test('short and empty input do not throw', () => {
  for (const len of [0, 1, 5, 47]) {
    const out = resample(new Float32Array(len), 44100, 16000);
    for (const v of out) assert.ok(Number.isFinite(v));
  }
});
