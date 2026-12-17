#!/usr/bin/env node
/**
 * Hearing somebody while music plays.
 *
 *   node --test scripts/test-voice.mjs
 *
 * The complaint: "when music is playing, the listener keeps listening and does
 * not recognise my voice until the music stops". Loudness alone kept the gate
 * open for as long as the song lasted. Here the gate runs with the real voice
 * detector, over a voice and a tune that are both made up on the spot.
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import './test-support.mjs';

const { MicRecorder, canRemovePcSound } = await import('../src/renderer/engine/recorder.ts');
const { SpeechBand } = await import('../src/renderer/engine/dsp.ts');
const { VoiceDetector } = await import('../src/renderer/engine/vad.ts');

const RATE = 16000;
const FRAME = 1024;
const file = fs.readFileSync(new URL('../src/renderer/engine/silero-vad.bin', import.meta.url));
const weights = file.buffer.slice(file.byteOffset, file.byteOffset + file.length);

const rms = (x) => Math.sqrt(x.reduce((a, v) => a + v * v, 0) / x.length);
const scaled = (x, level) => { const g = level / rms(x); return x.map((v) => v * g); };
let seed = 7;
const noise = () => { seed = (seed * 1664525 + 1013904223) >>> 0; return seed / 0x80000000 - 1; };

/** Syllables: pulses of a throat through the formants of a-e-i-o-u. */
function voice(seconds) {
  const vowels = [[730, 1090, 2440], [530, 1840, 2480], [270, 2290, 3010], [570, 840, 2410], [300, 870, 2240]];
  const out = new Float32Array(seconds * RATE);
  const state = [0, 0, 0, 0, 0, 0];
  let next = 0;
  for (let i = 0; i < out.length; i++) {
    const t = i / RATE;
    const syllable = Math.floor(t * 4.5);
    const within = t * 4.5 - syllable;
    let source = 0.02 * noise();
    if (i >= next) { source += 1; next = i + RATE / (125 + 18 * Math.sin(t * 5) + 4 * noise()); }
    let v = 0;
    vowels[(syllable * 3) % 5].forEach((hz, k) => {
      const r = Math.exp((-Math.PI * (60 + 40 * k)) / RATE);
      const y = source + 2 * r * Math.cos((2 * Math.PI * hz) / RATE) * state[2 * k] - r * r * state[2 * k + 1];
      state[2 * k + 1] = state[2 * k];
      state[2 * k] = y;
      v += y / (k + 1);
    });
    out[i] = v * Math.sin(Math.PI * Math.min(1, within * 1.15)) ** 0.6;
  }
  return out;
}

/** Chords with a beat under them: steady, loud, and nobody speaking. */
function tune(seconds) {
  const chords = [[220, 277, 330], [196, 247, 294], [175, 220, 262], [196, 247, 330]];
  return Float32Array.from({ length: seconds * RATE }, (_, i) => {
    const t = i / RATE;
    const beat = (t * 2) % 1;
    const notes = chords[Math.floor(t / 2) % 4].reduce((a, hz) => a + Math.sin(2 * Math.PI * hz * t) + 0.5 * Math.sin(4 * Math.PI * hz * t) + 0.3 * Math.sin(6 * Math.PI * hz * t), 0);
    return notes * (0.6 + 0.4 * Math.exp(-beat * 4)) + 2 * noise() * Math.exp(-beat * 30);
  });
}

function scene(seconds, ...parts) {
  const out = Float32Array.from({ length: seconds * RATE }, () => 0.0005 * noise());
  for (const [at, x] of parts) x.forEach((v, i) => { out[at * RATE + i] += v; });
  return out;
}

function listen(x, detector = true, turnMs = 0) {
  const frame = turnMs ? 512 : FRAME;
  const segments = [];
  const turns = [];
  let now = 0;
  const rec = new MicRecorder({
    turnMs,
    onSegment: (s) => segments.push(s.length / RATE),
    onVoiceState: (on) => (on ? turns.push([now, Infinity]) : (turns[turns.length - 1][1] = now)),
  });
  rec.sampleRate = RATE;
  if (turnMs) rec.warmupLeftMs = 0;
  rec.frameMs = (frame / RATE) * 1000;
  rec.band = new SpeechBand(RATE, frame);
  rec.levels = new Float32Array(Math.round(2500 / rec.frameMs));
  if (detector) rec.voice = new VoiceDetector(weights);
  for (let i = 0; i + frame <= x.length; i += frame) { now = i / RATE; rec.onFrame(x.subarray(i, i + frame)); }
  return { segments, turns };
}

test('music alone is nobody speaking', () => {
  const { segments, turns } = listen(scene(20, [0, scaled(tune(20), 0.05)]));
  assert.deepEqual(segments, []);
  assert.deepEqual(turns, []);
});

test('a voice over music as loud as itself is a turn that ends when the voice does', () => {
  const x = scene(16, [0, scaled(tune(16), 0.05)], [4, scaled(voice(2), 0.05)], [10, scaled(voice(1.5), 0.05)]);
  const { segments, turns } = listen(x);
  assert.equal(segments.length, 2);
  assert.ok(Math.abs(turns[0][0] - 4) < 0.4 && turns[0][1] < 7.5, `first turn: ${turns[0]}`);
  assert.ok(Math.abs(turns[1][0] - 10) < 0.4 && turns[1][1] < 13, `second turn: ${turns[1]}`);

  const before = listen(x, false);
  assert.ok(before.turns[0][1] > 15, 'loudness alone does not find the end of either: that is what this is for');
});

test('in a quiet room both ways of listening hear the same', () => {
  const x = scene(9, [2, scaled(voice(2), 0.05)]);
  const [a, b] = [listen(x), listen(x, false)];
  assert.equal(a.segments.length, 1);
  assert.equal(b.segments.length, 1);
  assert.ok(Math.abs(a.segments[0] - b.segments[0]) < 0.3, `${a.segments} against ${b.segments}`);
});

test('a short word is heard', () => {
  const { segments } = listen(scene(6, [3, scaled(voice(0.3), 0.04)]));
  assert.equal(segments.length, 1);
});

test('live mode picks up the first word and a correction through the real voice detector', () => {
  const x = scene(6, [0, scaled(voice(0.6), 0.05)], [1.4, scaled(voice(1), 0.05)]);
  const { segments, turns } = listen(x, true, 320);
  assert.equal(segments.length, 2, JSON.stringify(turns));
  assert.ok(turns[0][1] < 1.4 && turns[1][1] < 3.2, JSON.stringify(turns));
  assert.deepEqual(listen(scene(5, [0, scaled(tune(5), 0.05)]), true, 320).segments, []);
});

test('the detector takes the sound in pieces of any size', () => {
  const x = voice(1);
  const whole = new VoiceDetector(weights);
  const pieces = new VoiceDetector(weights);
  let a = 0;
  let b = 0;
  for (let i = 0; i + 1024 <= x.length; i += 1024) a = Math.max(a, whole.feed(x.subarray(i, i + 1024)));
  for (let i = 0; i < x.length; i += 333) b = Math.max(b, pieces.feed(x.subarray(i, i + 333)) ?? 0);
  assert.ok(a > 0.6 && Math.abs(a - b) < 0.05, `${a} against ${b}`);
  assert.throws(() => new VoiceDetector(weights.slice(0, 4000)), /weights/);
});

test('the computer\'s own sound is only taken out where the engine can and the input is not that sound', async () => {
  const media = { listeners: [], asked: 0, list: [], addEventListener(_, f) { this.listeners.push(f); }, async enumerateDevices() { this.asked++; return this.list; } };
  Object.defineProperty(globalThis, 'navigator', { value: { mediaDevices: media }, configurable: true });
  const mic = (deviceId, label, echoCancellation) => ({ kind: 'audioinput', deviceId, label, getCapabilities: () => ({ echoCancellation }) });
  const changed = () => media.listeners.splice(0).forEach((f) => f());
  const all = [true, false, 'all'];

  media.list = [mic('default', '', all)];
  assert.equal(await canRemovePcSound(), false, 'no names yet: no right to the microphone');
  media.list = [mic('default', 'Default - Microphone', all), mic('a', 'Stereo Mix (Realtek)', all), mic('b', 'USB microphone', [true, false])];
  assert.equal(await canRemovePcSound(), true, 'and it asked again');
  assert.equal(await canRemovePcSound('a'), false, 'that input is what the computer plays');
  assert.equal(await canRemovePcSound('b'), false);
  assert.equal(media.asked, 2, 'the list is kept');
  media.list = [mic('default', 'Default - Microphone', [true, false])];
  changed();
  assert.equal(await canRemovePcSound(), false);
});
