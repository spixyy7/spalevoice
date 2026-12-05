#!/usr/bin/env node
/**
 * What the recorder's signal processing must do.
 *
 *   node --test scripts/test-dsp.mjs
 *
 * The point of these is not that the maths is pretty. It is that "noise
 * suppression" is a claim, and a claim about audio can be measured: the noise
 * has to come down, and the speech has to still be there afterwards. Both are
 * asserted below with numbers.
 *
 * Signals are generated from a fixed seed, so a failure here is a real change
 * in behaviour and never yesterday's luck.
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  FFT, Biquad, SpeechBand, denoiseSegment, DENOISE_LIGHT, DENOISE_STRONG,
} from '../src/renderer/engine/dsp.ts';

const RATE = 16000;

/** Deterministic uniform noise in [-1, 1). */
function makeRng(seed = 12345) {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return (s / 0x100000000) * 2 - 1;
  };
}

function rms(a, from = 0, to = a.length) {
  let sum = 0;
  for (let i = from; i < to; i++) sum += a[i] * a[i];
  return Math.sqrt(sum / (to - from));
}

function tone(n, freq, amp = 1, rate = RATE) {
  const out = new Float32Array(n);
  for (let i = 0; i < n; i++) out[i] = amp * Math.sin((2 * Math.PI * freq * i) / rate);
  return out;
}

// ── FFT ─────────────────────────────────────────────────────────────────────

test('FFT round-trips to the signal it started from', () => {
  const n = 512;
  const fft = new FFT(n);
  const rng = makeRng(7);
  const re = new Float32Array(n);
  const im = new Float32Array(n);
  const original = new Float32Array(n);
  for (let i = 0; i < n; i++) { original[i] = rng() * 0.5; re[i] = original[i]; }

  fft.transform(re, im, false);
  fft.transform(re, im, true);

  let worst = 0;
  for (let i = 0; i < n; i++) worst = Math.max(worst, Math.abs(re[i] - original[i]));
  assert.ok(worst < 1e-4, `round-trip error ${worst}`);
});

test('FFT puts a pure tone in the bin it belongs to', () => {
  const n = 512;
  const fft = new FFT(n);
  const binWidth = RATE / n;                 // 31.25 Hz
  const target = 16;                          // 500 Hz — exactly on a bin
  const re = tone(n, target * binWidth, 1);
  const im = new Float32Array(n);
  fft.transform(re, im, false);

  let peak = -1;
  let peakBin = -1;
  for (let k = 1; k < n / 2; k++) {
    const m = Math.hypot(re[k], im[k]);
    if (m > peak) { peak = m; peakBin = k; }
  }
  assert.equal(peakBin, target);
});

test('FFT refuses a size it cannot do', () => {
  assert.throws(() => new FFT(500));
});

// ── Filters ─────────────────────────────────────────────────────────────────

test('the high-pass kills rumble and passes speech', () => {
  const n = RATE; // one second
  const lowIn = tone(n, 40, 0.5);
  const midIn = tone(n, 1000, 0.5);
  const low = Biquad.highpass(RATE, 80).process(lowIn, new Float32Array(n));
  const mid = Biquad.highpass(RATE, 80).process(midIn, new Float32Array(n));

  // Gain relative to the INPUT's own level, skipping the settling transient.
  const lowLevel = rms(low, 2000) / rms(lowIn, 2000);
  const midLevel = rms(mid, 2000) / rms(midIn, 2000);
  assert.ok(lowLevel < 0.35, `40 Hz should be well down, got ${lowLevel.toFixed(3)}`);
  assert.ok(midLevel > 0.95, `1 kHz should pass untouched, got ${midLevel.toFixed(3)}`);
});

test('the speech band ignores what is not speech', () => {
  const n = 4096;
  const hum = new SpeechBand(RATE, n).rms(tone(n, 50, 0.3));
  const voice = new SpeechBand(RATE, n).rms(tone(n, 900, 0.3));
  const hiss = new SpeechBand(RATE, n).rms(tone(n, 7000, 0.3));

  assert.ok(voice > 0.15, `900 Hz must register, got ${voice.toFixed(4)}`);
  assert.ok(hum < voice / 10, `50 Hz hum must not, got ${hum.toFixed(4)}`);
  assert.ok(hiss < voice / 5, `7 kHz hiss must not, got ${hiss.toFixed(4)}`);
});

test('a filter left running on silence does not drift', () => {
  const hp = Biquad.highpass(RATE, 80);
  const quiet = new Float32Array(8192);
  const out = hp.process(quiet, new Float32Array(8192));
  for (const v of out) assert.ok(Number.isFinite(v) && Math.abs(v) < 1e-6);
});

// ── The claim: noise down, speech intact ────────────────────────────────────

/** A speech-shaped test signal: bursts of a two-harmonic tone with gaps, the
 *  way a sentence has words and pauses, buried in steady broadband noise. */
function speechInNoise(noiseAmp) {
  const seconds = 3;
  const n = RATE * seconds;
  const rng = makeRng(99);
  const sig = new Float32Array(n);
  const burst = 0.25 * RATE;   // 250 ms on
  const gap = 0.25 * RATE;     // 250 ms off
  const period = burst + gap;
  const active = [];
  const silent = [];
  for (let i = 0; i < n; i++) {
    const phase = i % period;
    const on = phase < burst;
    const speech = on
      ? 0.35 * Math.sin((2 * Math.PI * 220 * i) / RATE) + 0.18 * Math.sin((2 * Math.PI * 660 * i) / RATE)
      : 0;
    sig[i] = speech + noiseAmp * rng();
  }
  // Middle of the third burst / third gap — clear of the edges.
  const b = 2 * period;
  active.push(b + 1000, b + burst - 1000);
  silent.push(b + burst + 1000, b + period - 1000);
  return { sig, active, silent };
}

test('strong suppression cuts the noise in the gaps by more than half', () => {
  const { sig, silent } = speechInNoise(0.05);
  const before = rms(sig, silent[0], silent[1]);
  const after = rms(denoiseSegment(sig, DENOISE_STRONG), silent[0], silent[1]);
  assert.ok(after < before * 0.5, `noise ${before.toFixed(4)} -> ${after.toFixed(4)}`);
});

test('…and the speech is still there afterwards', () => {
  const { sig, active } = speechInNoise(0.05);
  const before = rms(sig, active[0], active[1]);
  const after = rms(denoiseSegment(sig, DENOISE_STRONG), active[0], active[1]);
  assert.ok(after > before * 0.6, `speech ${before.toFixed(4)} -> ${after.toFixed(4)}`);
});

test('the signal-to-noise ratio genuinely improves', () => {
  const { sig, active, silent } = speechInNoise(0.05);
  const out = denoiseSegment(sig, DENOISE_STRONG);
  const snrBefore = rms(sig, active[0], active[1]) / rms(sig, silent[0], silent[1]);
  const snrAfter = rms(out, active[0], active[1]) / rms(out, silent[0], silent[1]);
  assert.ok(snrAfter > snrBefore * 1.5, `SNR ${snrBefore.toFixed(2)} -> ${snrAfter.toFixed(2)}`);
});

test('light suppression barely touches a clean recording', () => {
  const { sig, active } = speechInNoise(0.0005);   // near-silent room
  const out = denoiseSegment(sig, DENOISE_LIGHT);
  const before = rms(sig, active[0], active[1]);
  const after = rms(out, active[0], active[1]);
  const change = Math.abs(after - before) / before;
  assert.ok(change < 0.12, `clean audio changed by ${(change * 100).toFixed(1)}%`);
});

// ── Shape and safety ────────────────────────────────────────────────────────

test('denoise preserves length and produces finite samples', () => {
  const { sig } = speechInNoise(0.03);
  const out = denoiseSegment(sig, DENOISE_STRONG);
  assert.equal(out.length, sig.length);
  for (let i = 0; i < out.length; i += 97) {
    assert.ok(Number.isFinite(out[i]), `sample ${i} is ${out[i]}`);
    assert.ok(Math.abs(out[i]) <= 2, `sample ${i} blew up: ${out[i]}`);
  }
});

test('denoise does not modify its input', () => {
  const { sig } = speechInNoise(0.03);
  const copy = sig.slice();
  denoiseSegment(sig, DENOISE_STRONG);
  assert.deepEqual(Array.from(sig.subarray(0, 200)), Array.from(copy.subarray(0, 200)));
});

test('audio too short to analyse comes back untouched', () => {
  const tiny = tone(300, 440, 0.2);
  assert.equal(denoiseSegment(tiny, DENOISE_STRONG), tiny);
});

test('digital silence stays silent and finite', () => {
  const quiet = new Float32Array(RATE);
  const out = denoiseSegment(quiet, DENOISE_STRONG);
  for (const v of out) assert.ok(Number.isFinite(v) && Math.abs(v) < 1e-6);
});
