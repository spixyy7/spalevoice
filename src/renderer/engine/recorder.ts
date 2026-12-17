/**
 * MicRecorder — captures microphone audio in the (hidden) engine renderer,
 * performs voice-activity detection (VAD), and emits 16 kHz mono Float32 speech
 * segments. Each segment is one silence-delimited utterance, which the engine
 * encodes to a WAV and uploads to the transcription model.
 *
 * Uses a ScriptProcessorNode (inline, no separate worklet module) — deprecated
 * but fully functional in the Electron/Chromium runtime we ship, and the page's
 * CSP has no `blob:` in script-src, so an AudioWorklet would need a real module
 * file for no measurable gain at a 64 ms buffer.
 *
 * ── What matters for recognition accuracy ───────────────────────────────────
 * 1. SAMPLE RATE. We ask the AudioContext for 16 kHz directly so Chromium's
 *    high-quality resampler does the 48k→16k conversion. Only if the runtime
 *    refuses do we resample ourselves — and then through an anti-aliasing FIR,
 *    because plain linear interpolation folds 8–24 kHz energy back into the
 *    speech band and smears consonants (the old behavior).
 * 2. BROWSER DSP. noiseSuppression / autoGainControl are tuned for telephony
 *    intelligibility, not for ASR — they gate quiet speech and distort spectra.
 *    They are OFF unconditionally, and the setting that used to switch them on
 *    drives our own denoiser instead (see dsp.ts). Echo cancelling is the one
 *    exception, in its form that takes out everything this computer plays:
 *    nothing downstream can tell a song's singer from the person speaking.
 * 3. LEVEL. With AGC off we do our own DC removal + gentle RMS normalization,
 *    so a quiet mic doesn't hand the model a whisper. It is measured over the
 *    part of the utterance that was actually speech, so a segment of room tone
 *    is never amplified up to speaking volume.
 * 4. SEGMENTATION. Hysteresis on the VAD threshold keeps trailing unstressed
 *    syllables inside the utterance instead of clipping them off.
 * 5. MUSIC. Loudness cannot tell a song from a sentence: while music played the
 *    gate stayed open, no pause was ever found, and nothing was recognised
 *    until it stopped. A small network answers "is that a voice" (vad.ts), and
 *    the gate follows it. Without its weights the gate goes by loudness alone.
 *
 * ── What "noise suppression" actually means here ────────────────────────────
 * Three of the four pieces are unconditional, because they are strictly better
 * than not having them:
 *
 *   · an 80 Hz high-pass in the graph, so desk bumps, footsteps, HVAC and mains
 *     hum never reach the detector OR the model;
 *   · a detector that measures energy in the 300–3800 Hz speech band instead of
 *     across the whole spectrum, so a door slam is no longer indistinguishable
 *     from a sentence;
 *   · a noise floor that drops fast and rises slowly, so a cough cannot deafen
 *     the microphone for the next ten seconds, plus a segment-level check that
 *     throws away an "utterance" containing no sustained speech BEFORE it is
 *     uploaded. That last one is why a fan no longer produces "Hvala na
 *     gledanju" in the middle of a document — and it is free, because the audio
 *     never leaves the machine and never gets billed.
 *
 * The fourth, spectral subtraction over the finished utterance, is the part
 * with a cost as well as a benefit, so it stays behind the setting.
 */

import type { MicSensitivity, NoiseSuppression } from '../../shared/types';
import { DENOISE_LIGHT, DENOISE_STRONG, SpeechBand, denoiseSegment } from './dsp';
import { VoiceDetector } from './vad';

export interface MicOptions {
  deviceId?: string;
  /** How hard to clean the room out of each utterance before it is uploaded. */
  noiseSuppression?: NoiseSuppression;
  /** How much energy it takes to open a segment. */
  sensitivity?: MicSensitivity;
  /** Weights of the voice detector. Without them loudness alone decides. */
  voiceModel?: ArrayBuffer | null;
  /** Take what this computer plays out of the microphone, where that is possible. */
  removePcSound?: boolean;
  /** Stop the session after this many ms of unbroken silence. 0 = never. */
  autoStopMs?: number;
  /** In a live conversation the speech gate can end the turn itself. */
  turnMs?: number;
  onSegment: (samples: Float32Array) => void;
  onError?: (err: Error) => void;
  /** Speech began, or it ended `silentMs` ago (Infinity: nothing more can come). */
  onVoiceState?: (speaking: boolean, silentMs?: number) => void;
  onMicLevel?: (level: number) => void;
  /** Fired once when autoStopMs of silence has passed. */
  onAutoStop?: () => void;
}

/** Sensitivity → multiplier on the VAD floor. Lower threshold = more sensitive,
 *  so 'high' scales DOWN. */
const SENSITIVITY_SCALE: Record<MicSensitivity, number> = {
  low: 1.9,     // noisy room: only clear, close speech opens a segment
  medium: 1,
  high: 0.55,   // quiet voice or a distant mic
};

const TARGET_RATE = 16000;
// Tuned for accuracy: longer silence-hang keeps whole phrases in one segment (more
// context for the model = better recognition); larger pre-roll captures the onset
// of each phrase so the first phonemes aren't clipped (a common cause of misreads).
const SILENCE_HANG_MS = 800;
/** Somebody who talks without pausing still has to be cut somewhere, and WHERE
 *  decides whether the cut costs anything.
 *
 *  It used to be a wall at fourteen seconds, wherever that fell — usually in
 *  the middle of a word. The model then got half of it at the end of one clip
 *  and the other half at the start of the next, and wrote two wrong words where
 *  one right one had been said; in Serbian, where the ending carries the case,
 *  that also bent the words on either side of it.
 *
 *  Past SOFT_SEGMENT_MS the recorder stops waiting for a full pause and takes
 *  the first short gap instead — the breath between two clauses, which is where
 *  a person listening would have split it too. MAX_SEGMENT_MS is only the
 *  backstop for speech with no gap in it at all, and it stays under the thirty
 *  seconds a Whisper model reads in one go. */
const SOFT_SEGMENT_MS = 12000;
const SOFT_HANG_MS = 260;
const MAX_SEGMENT_MS = 26000;
export const PREROLL_MS = 500;
/** The absolute floor, in speech-band RMS. Sensitivity scales it, and the
 *  measured room noise can push the working threshold above it but never below.
 *  Lower than the old full-band number because rumble no longer counts. */
const BASE_THRESHOLD = 0.005;
/** Once speaking, stay speaking down to this fraction of the start threshold —
 *  otherwise quiet sentence endings ("…mogao bih") get cut mid-word. */
const RELEASE_RATIO = 0.55;
/** How far above the measured room noise speech has to be before a segment
 *  opens. ~9 dB: comfortably above a fan, below a normal speaking voice. */
const OPEN_SNR = 2.8;
/** …but never more than this many times the sensitivity floor, however loud the
 *  room gets.
 *
 *  Without a ceiling the gate can price itself out of hearing anybody: a fan at
 *  the same level as the speaker's voice pushes the threshold above the voice,
 *  the app records nothing for as long as the fan runs, and the level meter
 *  shows a healthy signal the whole time because it is scaled by the very
 *  threshold that has run away. Capping it means a very loud room opens
 *  segments it should not — and those are then thrown out by the voiced-content
 *  check in flush(), before anything is uploaded. Recording noise and
 *  discarding it is a much better failure than going quietly deaf.
 *
 *  Tying the ceiling to the sensitivity floor is also what finally makes
 *  Microphone sensitivity mean something in a noisy room. It used to lose the
 *  max() to the noise term in every room above about -50 dBFS, which is every
 *  real room — so the control the settings page offers for a noisy room did
 *  nothing in exactly that case. */
const THRESHOLD_CEILING = 8;
/** Ignore the first moments after the stream opens: mic ramp-up, driver noise
 *  and our own start chime all live here and only produce hallucinations. */
const WARMUP_MS = 450;
/** How far back the noise floor looks for the quietest thing it has heard.
 *  Long enough to span a sentence, short enough to follow a room that changes. */
const FLOOR_WINDOW_MS = 2500;
/** The quietest frame in the window is an optimistic estimate of the room —
 *  it is the bottom of the noise, not its level. This lifts it to something
 *  closer to the average. (Standard minimum-statistics bias compensation.) */
const FLOOR_BIAS = 1.4;
/** A segment must contain at least this much genuinely voiced audio, measured
 *  at the strict (non-hysteresis) threshold. Below it, whatever opened the gate
 *  was a click, a bump or a breath — never a word.
 *
 *  Three frames at 16 kHz (192 ms), not four. At 220 the shortest real answers
 *  — "Da.", "Ne.", "OK." — sat right on the line: their vowel is about two
 *  hundred milliseconds, and whether it filled a fourth frame was luck, so the
 *  app sometimes heard a clear "da" and typed nothing. A click is one frame and
 *  a bump is two; neither reaches three. */
const MIN_VOICED_MS = 180;
/** …and the loudest part of it must stand this far above the room. */
const MIN_SEGMENT_SNR = 2.0;
/** How sure the voice detector has to be. Sure of a voice, it opens the gate
 *  however loud the room is, once the sound clears half the sensitivity floor;
 *  half sure, the loudness has to agree. Measured on English, Serbian and
 *  Chinese, spoken and whispered, alone and under music up to 5 dB louder, and
 *  on the music alone. */
const VOICE_SURE = 0.6;
const VOICE_MAYBE = 0.4;
/** The part of the sensitivity floor that a sure voice has to clear. Taking the
 *  computer's music out takes up to 15 dB of the voice over it along, and the
 *  full floor then cut off the beginnings of sentences. */
const VOICE_FLOOR = 0.5;
/** What a segment needs of it: two frames, so that one stray moment in a song
 *  does not go to the model, and the shortest "ne" does. */
const MIN_DETECTED_MS = 120;
/** Target RMS for the normalizer (~-23 dBFS) — comfortable speech level. */
const TARGET_RMS = 0.07;
const MAX_GAIN = 8;
const PEAK_CEILING = 0.97;
/** Rumble, handling noise and mains hum live below this and speech does not.
 *  80 Hz is the broadcast convention and sits under even a deep male F0. */
const HIGHPASS_HZ = 80;

const TAPS = 48;
const HALF = TAPS / 2;
/** How finely the fractional sample position is resolved.
 *
 *  The filter used to be built once and applied at `Math.round(i * ratio)` —
 *  which throws the fraction away. At 48 kHz that costs nothing, because the
 *  ratio is exactly 3 and there is never a fraction; at 44.1 kHz the ratio is
 *  2.75625 and the discarded half-sample of jitter measured out at 18 dB SNR
 *  across the consonant band. Eighteen decibels of warble is audible, and it
 *  lands on exactly the fricatives and affricates Serbian needs kept apart
 *  (s/š, č/ć). The bank is built once per session and reused, so the phase
 *  count costs nothing per utterance and there is no reason to be stingy. */
const PHASES = 128;

/** The filter bank for one rate pair. Building it is ~6000 sin/cos calls, and
 *  the rate does not change while a stream is open — so it is built on the
 *  first segment and reused for every one after it. */
let bankCache: { key: string; bank: Float32Array } | null = null;

function filterBank(inputRate: number, targetRate: number): Float32Array {
  const key = `${inputRate}>${targetRate}`;
  if (bankCache && bankCache.key === key) return bankCache.bank;

  // Cutoff at 0.45 × target rate (7.2 kHz), expressed relative to the INPUT rate.
  const fc = (targetRate * 0.45) / inputRate;
  // One filter per fractional position. Hamming, expressed symmetrically about
  // the sinc's centre so the window follows the fraction instead of staying
  // pinned to the tap index.
  const bank = new Float32Array(PHASES * TAPS);
  for (let p = 0; p < PHASES; p++) {
    const frac = p / PHASES;
    let sum = 0;
    for (let n = 0; n < TAPS; n++) {
      const d = n - HALF - frac;
      const sinc = d === 0 ? 2 * fc : Math.sin(2 * Math.PI * fc * d) / (Math.PI * d);
      const w = Math.abs(d) > HALF ? 0 : 0.54 + 0.46 * Math.cos((Math.PI * d) / HALF);
      const v = sinc * w;
      bank[p * TAPS + n] = v;
      sum += v;
    }
    if (sum) for (let n = 0; n < TAPS; n++) bank[p * TAPS + n] /= sum; // unity DC gain
  }
  bankCache = { key, bank };
  return bank;
}

/** Anti-aliased resample of mono Float32 PCM down to `targetRate`.
 *  Polyphase windowed-sinc FIR, evaluated only at the output positions (cheaper
 *  than filtering the whole signal, and now correct at any input rate).
 *
 *  Exported for the tests: "the resampler is clean" is a claim with a number
 *  behind it, and the number is the only way to know the fraction is not being
 *  thrown away again. */
export function resample(input: Float32Array, inputRate: number, targetRate = TARGET_RATE): Float32Array {
  if (inputRate === targetRate) return input;
  const ratio = inputRate / targetRate;
  const outLen = Math.max(1, Math.floor(input.length / ratio));
  if (ratio < 1) {
    // Upsampling (unusual) — no aliasing to guard against, linear is fine.
    const up = new Float32Array(outLen);
    for (let i = 0; i < outLen; i++) {
      const idx = i * ratio;
      const i0 = Math.floor(idx);
      const i1 = Math.min(i0 + 1, input.length - 1);
      up[i] = input[i0] * (1 - (idx - i0)) + input[i1] * (idx - i0);
    }
    return up;
  }

  const bank = filterBank(inputRate, targetRate);
  const out = new Float32Array(outLen);
  const len = input.length;
  for (let i = 0; i < outLen; i++) {
    const pos = i * ratio;
    let center = Math.floor(pos);
    let p = Math.round((pos - center) * PHASES);
    if (p >= PHASES) { p -= PHASES; center += 1; }
    const base = p * TAPS;
    // Clamp the tap window once instead of testing every tap — the branch was
    // the inner loop's whole cost for all but the first and last 24 samples.
    const from = Math.max(0, HALF - center);
    const to = Math.min(TAPS, len - center + HALF);
    let acc = 0;
    for (let n = from; n < to; n++) acc += input[center + n - HALF] * bank[base + n];
    out[i] = acc;
  }
  return out;
}

/** Remove DC offset and bring the utterance to a consistent speech level.
 *  Mutates and returns `samples`.
 *
 *  `referenceRms` is the level of the part that was actually speech. Scaling by
 *  the whole segment's RMS was how a mostly-silent utterance got its handful of
 *  quiet words multiplied by eight along with all the room tone between them. */
function normalize(samples: Float32Array, referenceRms: number): Float32Array {
  const n = samples.length;
  if (!n) return samples;

  let mean = 0;
  for (let i = 0; i < n; i++) mean += samples[i];
  mean /= n;

  let peak = 0;
  let sumSq = 0;
  for (let i = 0; i < n; i++) {
    const v = samples[i] - mean;
    samples[i] = v;
    const a = v < 0 ? -v : v;
    if (a > peak) peak = a;
    sumSq += v * v;
  }
  const rms = Math.sqrt(sumSq / n);
  if (rms < 1e-6 || peak < 1e-6) return samples; // silence — nothing to scale

  // Prefer the speech-only level; fall back to the whole segment when the
  // detector never gave us one.
  const level = referenceRms > 1e-6 ? referenceRms : rms;
  let gain = TARGET_RMS / level;
  if (gain > MAX_GAIN) gain = MAX_GAIN;
  if (gain < 0.5) gain = 0.5;
  if (peak * gain > PEAK_CEILING) gain = PEAK_CEILING / peak;
  if (Math.abs(gain - 1) < 0.02) return samples;

  for (let i = 0; i < n; i++) samples[i] *= gain;
  return samples;
}

/** Encode 16 kHz mono Float32 PCM as a 16-bit PCM WAV, base64-encoded. */
export function encodeWavBase64(samples: Float32Array, sampleRate = TARGET_RATE): string {
  const numSamples = samples.length;
  const buffer = new ArrayBuffer(44 + numSamples * 2);
  const view = new DataView(buffer);
  const writeStr = (off: number, s: string) => { for (let i = 0; i < s.length; i++) view.setUint8(off + i, s.charCodeAt(i)); };

  writeStr(0, 'RIFF');
  view.setUint32(4, 36 + numSamples * 2, true);
  writeStr(8, 'WAVE');
  writeStr(12, 'fmt ');
  view.setUint32(16, 16, true);        // fmt chunk size
  view.setUint16(20, 1, true);         // PCM
  view.setUint16(22, 1, true);         // mono
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true); // byte rate (sr * blockAlign)
  view.setUint16(32, 2, true);         // block align (mono * 16-bit)
  view.setUint16(34, 16, true);        // bits per sample
  writeStr(36, 'data');
  view.setUint32(40, numSamples * 2, true);

  let off = 44;
  for (let i = 0; i < numSamples; i++) {
    const s = samples[i] < -1 ? -1 : samples[i] > 1 ? 1 : samples[i];
    view.setInt16(off, s < 0 ? s * 0x8000 : s * 0x7fff, true);
    off += 2;
  }

  // ArrayBuffer → base64 (chunked to avoid call-stack limits).
  const bytes = new Uint8Array(buffer);
  let bin = '';
  const CHUNK = 0x8000;
  for (let i = 0; i < bytes.length; i += CHUNK) {
    const end = i + CHUNK < bytes.length ? i + CHUNK : bytes.length;
    // A plain loop over the subarray, rather than Array.from() then apply():
    // the old form allocated a JS array of ~32k boxed numbers per chunk, which
    // for a fourteen-second utterance is fourteen throwaway arrays.
    let s = '';
    for (let j = i; j < end; j++) s += String.fromCharCode(bytes[j]);
    bin += s;
  }
  return btoa(bin);
}

export class MicRecorder {
  private opts: MicOptions;
  private stream: MediaStream | null = null;
  private ctx: AudioContext | null = null;
  private source: MediaStreamAudioSourceNode | null = null;
  private highpass: BiquadFilterNode | null = null;
  private node: ScriptProcessorNode | null = null;

  private sampleRate = 48000;
  private frameMs = 85;
  private warmupLeftMs = WARMUP_MS;

  /** Speech-band detector. Rebuilt with the graph, because a biquad's state is
   *  only meaningful for one continuous stream. */
  private band: SpeechBand | null = null;
  private voice: VoiceDetector | null = null;

  private seg: Float32Array[] = [];
  private segMs = 0;
  private speaking = false;
  private silenceMs = 0;

  /** Per-segment evidence that what we captured was speech. */
  private voicedMs = 0;
  private peakBandRms = 0;
  private voicedSumSq = 0;
  private voicedFrames = 0;
  /** The room level when this segment opened — the baseline its SNR is judged
   *  against, frozen so speech cannot move its own goalposts. */
  private segFloor = BASE_THRESHOLD;

  private preRoll: Float32Array[] = [];
  private preRollMs = 0;

  private noiseFloor = BASE_THRESHOLD;
  private baseThreshold = BASE_THRESHOLD;
  /** The last FLOOR_WINDOW_MS of frame levels, as a ring. The floor is the
   *  minimum of these — see `trackNoiseFloor`. */
  private levels: Float32Array = new Float32Array(0);
  private levelAt = 0;
  private levelCount = 0;

  /** Unbroken silence since the last speech (or since start). Drives auto-stop. */
  private idleMs = 0;
  private autoStopped = false;

  /** The stream stays open and nothing on it is listened to. See setMuted. */
  private muted = false;

  /** Set by stop(), and checked after every await in start().
   *
   *  Opening a microphone is not instant — getUserMedia has to go and ask the
   *  driver, which on a cold USB device is a couple of hundred milliseconds. A
   *  hold-to-talk tap shorter than that used to call stop() while every handle
   *  was still null: stop() found nothing to close and returned happily, and
   *  then start() finished, wired up a live stream, and left it running with
   *  nobody holding a reference to it. The microphone stayed open, kept cutting
   *  segments, and kept uploading them — for the rest of the session. */
  private stopped = false;

  constructor(opts: MicOptions) {
    this.opts = opts;
    this.baseThreshold = BASE_THRESHOLD * (SENSITIVITY_SCALE[opts.sensitivity || 'medium'] ?? 1);
    this.noiseFloor = this.baseThreshold;
  }

  async start(): Promise<void> {
    this.stopped = false;
    // Raw capture, always: the browser DSP chain is tuned for calls, not ASR,
    // and what it does to quiet speech cannot be undone downstream. Cleaning up
    // the room is our job now, and we do it where we can measure it.
    const audio: MediaTrackConstraints = {
      echoCancellation: (this.opts.removePcSound && (await canRemovePcSound(this.opts.deviceId)) ? 'all' : false) as boolean,
      noiseSuppression: false,
      autoGainControl: false,
      channelCount: 1,
    };
    if (this.opts.deviceId) audio.deviceId = { exact: this.opts.deviceId };

    if (this.stopped) return;
    // TIMED, because opening the microphone is the only thing between pressing
    // the hotkey and the app listening, and "it feels slow" is not something
    // anybody can act on. The host forwards [recorder] lines into its own log,
    // so the split shows up next to the press that caused it.
    //
    // The microphone and the audio context are opened AT THE SAME TIME. Neither
    // needs the other until the graph is wired, and one after the other they
    // cost their sum: measured 160 ms + 220 ms after a pause, every time,
    // because the audio device has gone to sleep by then.
    const t0 = performance.now();
    let ctxMs = 0;
    const opening = openContext().then((c) => { ctxMs = performance.now() - t0; return c; });
    // Whichever of the two fails or is no longer wanted, the other is let go.
    const dropContext = () => { opening.then((c) => c.close(), () => { /* noop */ }).catch(() => { /* noop */ }); };
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio });
    } catch (err) {
      dropContext();
      throw err;
    }
    const tMic = performance.now();
    if (this.stopped) { stream.getTracks().forEach((t) => t.stop()); dropContext(); return; }
    this.stream = stream;
    if (this.muted) stream.getTracks().forEach((t) => { t.enabled = false; });

    this.ctx = await opening;
    if (this.stopped) { this.teardown(); return; }
    this.sampleRate = this.ctx.sampleRate;
    if (this.sampleRate !== TARGET_RATE) {
      // Worth knowing about: it means our own resampler is in the path instead
      // of Chromium's, and the frame size and timings below change with it.
      console.warn(`[recorder] the runtime refused 16 kHz and gave ${this.sampleRate} Hz — resampling here instead`);
    }

    // One 32 ms detector window in real time, two for normal dictation.
    const realtime = !!this.opts.turnMs && this.opts.turnMs < SILENCE_HANG_MS;
    const frameSize = this.sampleRate === 16000 && realtime ? 512 : this.sampleRate <= 24000 ? 1024 : 4096;
    this.frameMs = (frameSize / this.sampleRate) * 1000;
    this.warmupLeftMs = realtime && this.opts.voiceModel ? 0 : WARMUP_MS;
    this.idleMs = 0;
    this.autoStopped = false;
    this.noiseFloor = this.baseThreshold;
    this.band = new SpeechBand(this.sampleRate, frameSize);
    this.voice = this.opts.voiceModel ? new VoiceDetector(this.opts.voiceModel) : null;
    this.levels = new Float32Array(Math.max(8, Math.round(FLOOR_WINDOW_MS / this.frameMs)));
    this.levelAt = 0;
    this.levelCount = 0;

    console.log(`[recorder] open: mic ${Math.round(tMic - t0)}ms, context ${Math.round(ctxMs)}ms, together ${Math.round(performance.now() - t0)}ms, ${this.sampleRate}Hz`);

    this.source = this.ctx.createMediaStreamSource(this.stream);
    // The high-pass runs in the graph, in native code, before anything else
    // sees the audio — so the detector, the recorded segment and the level
    // meter all agree about what is in the signal.
    this.highpass = this.ctx.createBiquadFilter();
    this.highpass.type = 'highpass';
    this.highpass.frequency.value = HIGHPASS_HZ;
    this.highpass.Q.value = 0.707;
    this.node = this.ctx.createScriptProcessor(frameSize, 1, 1);
    this.node.onaudioprocess = (e) => {
      try { this.onFrame(e.inputBuffer.getChannelData(0)); }
      catch (err) { this.opts.onError?.(err as Error); }
    };
    this.source.connect(this.highpass);
    this.highpass.connect(this.node);
    this.node.connect(this.ctx.destination);
  }

  /**
   * Estimate the room from the quietest thing heard recently.
   *
   * The old estimator was an exponential average of every non-speech frame,
   * which is not a floor but a mean — one cough dragged it up, and because it
   * only ever moved while the gate was CLOSED, a raised bar the voice could no
   * longer clear had no way back down. The microphone went deaf until the
   * session was restarted, which is what "noise suppression doesn't work"
   * looked like from the outside.
   *
   * A minimum over a sliding window cannot do that. Speech has gaps — between
   * words, between breaths — and the quietest frame in the last two and a half
   * seconds is one of them. A cough enters the window and leaves it again
   * without ever being the minimum. And when the room genuinely does get
   * louder, the floor follows as soon as the old quiet frames age out.
   */
  private trackNoiseFloor(rms: number): void {
    const buf = this.levels;
    if (!buf.length) return;
    buf[this.levelAt] = rms;
    this.levelAt = (this.levelAt + 1) % buf.length;
    if (this.levelCount < buf.length) this.levelCount++;

    let min = Infinity;
    for (let i = 0; i < this.levelCount; i++) if (buf[i] < min) min = buf[i];
    if (!isFinite(min)) return;

    const target = Math.max(min * FLOOR_BIAS, 1e-5);
    // Smooth, so the threshold does not step the instant one frame ages out.
    // Down quickly (the room really is that quiet), up gently.
    this.noiseFloor += (target - this.noiseFloor) * (target < this.noiseFloor ? 0.35 : 0.08);
    // However loud the room gets, the gate has to remain openable by a voice.
    if (this.noiseFloor > 0.05) this.noiseFloor = 0.05;
  }

  private onFrame(frame: Float32Array): void {
    // Not even the room is measured: a muted track is dead silence, and a floor
    // learned from that would hear speech in everything afterwards.
    if (this.muted) return;

    // Energy where speech lives. A full-band RMS opened a segment for every
    // desk bump and keyboard click, and every one of those was uploaded for the
    // model to write a sentence onto.
    const rms = this.band ? this.band.rms(frame) : rawRms(frame);
    const voice = this.voice ? (this.voice.feed(resample(frame, this.sampleRate)) ?? 0) : null;

    this.trackNoiseFloor(rms);

    // Warm-up: learn the room, emit a level, but never open a segment yet.
    //
    // The audio is KEPT, as pre-roll. It used to be thrown away, which made the
    // first 450 ms after every start deaf: somebody who began to speak as soon
    // as the pill said it was listening lost the front of their first word.
    // Now that word opens a segment the moment the warm-up is over and takes
    // what was heard before it along.
    if (this.warmupLeftMs > 0) {
      this.warmupLeftMs -= this.frameMs;
      this.keepAsPreRoll(frame);
      this.opts.onMicLevel?.(0);
      return;
    }

    const startThreshold = Math.min(
      Math.max(this.baseThreshold, this.noiseFloor * OPEN_SNR),
      this.baseThreshold * THRESHOLD_CEILING,
    );
    // Hysteresis: it takes more energy to START talking than to KEEP talking, so
    // unstressed word endings stay inside the utterance.
    const threshold = this.speaking ? startThreshold * RELEASE_RATIO : startThreshold;
    // A detected voice only has to clear the sensitivity floor: over music, the
    // room's own level says nothing about whether somebody is speaking.
    const floor = this.baseThreshold * VOICE_FLOOR * (this.speaking ? RELEASE_RATIO : 1);
    const isSpeech = voice === null
      ? rms > threshold
      : (voice >= VOICE_SURE && rms > floor) || (voice >= VOICE_MAYBE && rms > threshold);
    // The strict test, used only as evidence about the segment. A frame that
    // only cleared the release threshold is a trailing syllable, not proof that
    // anybody spoke.
    const isVoiced = voice === null ? rms > startThreshold : voice >= VOICE_SURE && rms > this.baseThreshold * VOICE_FLOOR;

    this.opts.onMicLevel?.(Math.max(0, Math.min(1, rms / (startThreshold * 3))));

    // Auto-stop: silence long enough means the user walked away or forgot to
    // press stop. Fires once; the engine then ends the session normally.
    const autoStopMs = this.opts.autoStopMs || 0;
    if (autoStopMs > 0 && !this.autoStopped) {
      if (isSpeech) this.idleMs = 0;
      else this.idleMs += this.frameMs;
      if (this.idleMs >= autoStopMs) {
        this.autoStopped = true;
        this.opts.onAutoStop?.();
      }
    }

    if (!this.speaking) {
      this.keepAsPreRoll(frame);
      if (isSpeech) {
        this.speaking = true;
        this.silenceMs = 0;
        this.seg = this.preRoll;
        this.segMs = this.preRollMs;
        this.preRoll = [];
        this.preRollMs = 0;
        this.segFloor = this.noiseFloor;
        this.voicedMs = 0;
        this.peakBandRms = 0;
        this.voicedSumSq = 0;
        this.voicedFrames = 0;
        this.opts.onVoiceState?.(true);
      } else {
        return;
      }
    } else {
      this.seg.push(copyFrame(frame));
      this.segMs += this.frameMs;
    }

    if (isVoiced) {
      this.voicedMs += this.frameMs;
      this.voicedSumSq += rms * rms;
      this.voicedFrames++;
      if (rms > this.peakBandRms) this.peakBandRms = rms;
    }
    if (isSpeech) this.silenceMs = 0;
    else this.silenceMs += this.frameMs;

    // A long utterance is closed at the first breath rather than at a wall.
    const turn = this.opts.turnMs || 0;
    const hang = turn && turn < SILENCE_HANG_MS ? turn
      : this.segMs >= SOFT_SEGMENT_MS ? SOFT_HANG_MS : SILENCE_HANG_MS;
    if (this.silenceMs >= hang) this.flush();
    else if (this.segMs >= MAX_SEGMENT_MS) this.flush(true);
  }

  /**
   * Hand the current utterance on.
   *
   * `midSpeech` is the backstop cut: the person is still talking, so the gate
   * stays OPEN and the very next frame starts the following segment. Closing it
   * here would make the rest of the sentence clear the opening threshold again
   * — and after half a minute of unbroken speech the measured room IS the
   * speech, so the threshold sits above the voice and everything up to the next
   * pause was silently dropped.
   */
  private flush(midSpeech = false): void {
    const frames = this.seg;
    const voicedMs = this.voicedMs;
    const peak = this.peakBandRms;
    const floor = this.segFloor;
    const silentMs = this.silenceMs;
    const voicedRms = this.voicedFrames ? Math.sqrt(this.voicedSumSq / this.voicedFrames) : 0;
    this.seg = [];
    this.segMs = 0;
    this.voicedMs = 0;
    this.peakBandRms = 0;
    this.voicedSumSq = 0;
    this.voicedFrames = 0;
    if (!midSpeech) {
      this.speaking = false;
      this.silenceMs = 0;
      // Each real-time command starts with a fresh detector. Its recurrent
      // state from the previous voice can suppress a short correction.
      if (this.opts.turnMs && this.opts.turnMs < SILENCE_HANG_MS) this.voice?.reset();
    }
    // Let the engine enqueue the audio before it marks the end of this turn.
    // A rejected noise still closes the gate and clears the speaking light.
    try {
      this.deliver(frames, voicedMs, voicedRms, peak, floor);
    } finally {
      if (!midSpeech) this.opts.onVoiceState?.(false, silentMs);
    }
  }

  private deliver(frames: Float32Array[], voicedMs: number, voicedRms: number, peak: number, floor: number): void {
    if (frames.length === 0) return;

    // The gate opened, but did anybody speak? A click, a chair, a breath on the
    // capsule all have the energy to open it and none of them has a fifth of a
    // second of sustained speech-band energy behind them. Throwing these away
    // here is what stops the model being handed room tone and inventing a
    // sentence for it — and the upload is what would have been billed.
    // A detected voice needs no such proof from its loudness, and over music it
    // could not give it.
    if (this.voice ? voicedMs < MIN_DETECTED_MS : voicedMs < MIN_VOICED_MS || peak < floor * MIN_SEGMENT_SNR) {
      console.log(`[recorder] dropped a segment with no speech in it (voiced ${Math.round(voicedMs)}ms, peak/floor ${(peak / (floor || 1e-9)).toFixed(1)})`);
      return;
    }

    let total = 0;
    for (const f of frames) total += f.length;
    const merged = new Float32Array(total);
    let off = 0;
    for (const f of frames) { merged.set(f, off); off += f.length; }

    let out = resample(merged, this.sampleRate);
    const mode = this.opts.noiseSuppression || 'off';
    if (mode !== 'off') {
      try {
        out = denoiseSegment(out, mode === 'strong' ? DENOISE_STRONG : DENOISE_LIGHT);
      } catch (err) {
        // Denoising is an improvement, never a dependency. If it throws, the
        // person still gets their sentence.
        console.warn('[recorder] denoise failed, sending raw:', (err as Error)?.message);
      }
    }
    // The reference level was measured at the capture rate on the band-limited
    // signal; it is a level, not a spectrum, so it carries over unchanged.
    this.opts.onSegment(normalize(out, voicedRms));
  }

  /** Change how hard the denoiser works without tearing the stream down. It is
   *  applied to each finished utterance, so the next one simply uses the new
   *  value — no restart, no gap in the middle of a sentence. */
  setNoiseSuppression(mode: NoiseSuppression): void {
    this.opts.noiseSuppression = mode;
  }

  /** Likewise for the silence limit, which onFrame reads every frame. It was
   *  documented as live and was not: the value was copied into the options
   *  literal when the recorder was built, so changing it mid-session did
   *  nothing until the next one. */
  setAutoStopMs(ms: number): void {
    this.opts.autoStopMs = ms;
    if (ms > 0) { this.idleMs = 0; this.autoStopped = false; }
  }

  /** Stop listening without letting go of the microphone, and listen again. What
   *  was said up to the moment of muting is still handed on, and counts as said
   *  to the end: nothing more can follow it. */
  setMuted(on: boolean): void {
    if (this.muted === on) return;
    if (on && this.speaking) {
      this.silenceMs = Infinity;
      this.flush();
    }
    this.muted = on;
    this.voice?.reset();
    this.stream?.getTracks().forEach((t) => { t.enabled = !on; });
    this.preRoll = [];
    this.preRollMs = 0;
    if (on) this.opts.onMicLevel?.(0);
  }

  /** The last PREROLL_MS of audio from before anybody spoke, so a segment
   *  starts a little ahead of the frame that opened it. */
  private keepAsPreRoll(frame: Float32Array): void {
    this.preRoll.push(copyFrame(frame));
    this.preRollMs += this.frameMs;
    while (this.preRollMs > PREROLL_MS && this.preRoll.length > 1) {
      this.preRollMs -= this.frameMs;
      this.preRoll.shift();
    }
  }

  stop(): void {
    this.stopped = true;
    if (this.speaking) { try { this.flush(); } catch { /* noop */ } }
    this.teardown();
  }

  /** Release every handle, in an order that is safe to run twice and safe to
   *  run against a graph that was only half built. */
  private teardown(): void {
    if (this.node) {
      try { this.node.disconnect(); } catch { /* noop */ }
      this.node.onaudioprocess = null;
      this.node = null;
    }
    if (this.highpass) { try { this.highpass.disconnect(); } catch { /* noop */ } this.highpass = null; }
    if (this.source) { try { this.source.disconnect(); } catch { /* noop */ } this.source = null; }
    if (this.ctx) { this.ctx.close().catch(() => { /* noop */ }); this.ctx = null; }
    if (this.stream) { this.stream.getTracks().forEach((t) => t.stop()); this.stream = null; }
    this.band = null;
    this.voice = null;
    this.preRoll = [];
    this.preRollMs = 0;
    this.seg = [];
    this.segMs = 0;
    this.speaking = false;
  }
}

/** Inputs that ARE what the computer plays. Taking that out leaves nothing. */
const LOOPBACK = /stereo ?mi|what u hear|wave out mix|loopback|cable output|mixage st|立体声混音/i;

let inputs: Promise<MediaDeviceInfo[]> | null = null;

/** Whether this engine can take the computer's own sound out of that microphone.
 *
 *  Asked first, because an engine that only knows on and off reads 'all' as
 *  "on" and cleans the microphone for telephony instead. The list is kept, so
 *  that a start does not wait for it, until a device comes or goes. */
export async function canRemovePcSound(deviceId?: string): Promise<boolean> {
  const media = navigator.mediaDevices;
  if (!inputs) {
    media.addEventListener('devicechange', () => { inputs = null; }, { once: true });
    inputs = media.enumerateDevices().then((all) => all.filter((d) => d.kind === 'audioinput'));
  }
  let list: MediaDeviceInfo[];
  try { list = await inputs; } catch { list = []; }
  const mic = list.find((d) => d.deviceId === (deviceId || 'default')) ?? list[0];
  // Nameless: the page has no right to the microphone yet. Ask again next time.
  if (!mic?.label) { inputs = null; return false; }
  const can = (mic as InputDeviceInfo).getCapabilities?.().echoCancellation as unknown[] | undefined;
  return !!can?.includes('all') && !LOOPBACK.test(mic.label);
}

/** A running audio context at 16 kHz.
 *
 *  Asked for at 16 kHz up front so Chromium's resampler (high quality) does the
 *  downconversion. Some drivers/platforms refuse — fall back to the native rate
 *  and resample ourselves at flush time. */
async function openContext(): Promise<AudioContext> {
  let ctx: AudioContext;
  try {
    ctx = new AudioContext({ sampleRate: TARGET_RATE });
  } catch {
    ctx = new AudioContext();
  }
  if (ctx.state === 'suspended') { try { await ctx.resume(); } catch { /* noop */ } }
  return ctx;
}

/** The frame handed to onaudioprocess is reused by the audio thread, so
 *  anything we keep has to be a copy. */
function copyFrame(frame: Float32Array): Float32Array {
  const out = new Float32Array(frame.length);
  out.set(frame);
  return out;
}

/** Fallback level when the band filter could not be built. */
function rawRms(frame: Float32Array): number {
  let sum = 0;
  for (let i = 0; i < frame.length; i++) sum += frame[i] * frame[i];
  return Math.sqrt(sum / frame.length);
}
