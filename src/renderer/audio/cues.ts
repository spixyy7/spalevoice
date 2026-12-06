export type Cue = 'start' | 'stop' | 'confirm';


export type CuePack = 'minimal' | 'zen' | 'spale' | 'chime' | 'click';

export const CUE_PACKS: readonly CuePack[] = ['minimal', 'zen', 'spale', 'chime', 'click'] as const;

export const DEFAULT_CUE_PACK: CuePack = 'minimal';

/** Packs that are recorded files rather than played on the instrument below.
 *  They are UI SFX's "minimal" and "zen" sets (CC0, github.com/romainsimon/uisfx),
 *  shipped in public/sounds. */
const SAMPLED: Partial<Record<CuePack, string>> = { minimal: 'minimal', zen: 'zen' };
const FILE: Record<Cue, string> = { start: 'start', stop: 'stop', confirm: 'success' };

let pack: CuePack = DEFAULT_CUE_PACK;

/** Point the instrument at a different family. Takes effect on the next cue.
 *  The old default, 'bridge', was replaced by 'minimal'. */
export function setCuePack(next: string | undefined): void {
  if (next === 'bridge') next = 'minimal';
  if (next && (CUE_PACKS as readonly string[]).includes(next)) pack = next as CuePack;
  preload();
}

/** Decoded files, by "pack/file". A cue whose file is not decoded yet waits
 *  for it, so the first press after launch still sounds. */
const samples = new Map<string, Promise<AudioBuffer | null>>();

function sample(c: AudioContext, dir: string, file: string): Promise<AudioBuffer | null> {
  const key = `${dir}/${file}`;
  let p = samples.get(key);
  if (!p) {
    p = (typeof fetch === 'function' ? fetch(`./sounds/${key}.ogg`) : Promise.reject(new Error('no fetch')))
      .then((r) => r.arrayBuffer())
      .then((b) => c.decodeAudioData(b))
      .catch(() => { samples.delete(key); return null; });
    samples.set(key, p);
  }
  return p;
}

function preload(): void {
  const dir = SAMPLED[pack];
  const inst = dir ? instrument() : null;
  if (!dir || !inst) return;
  for (const f of Object.values(FILE)) void sample(inst.c, dir, f);
}

/** Recorded files are mastered already, so they skip the instrument's
 *  filters, room and compressor and go out at the slider's level. */
function playSample(c: AudioContext, dir: string, kind: Cue): void {
  void sample(c, dir, FILE[kind]).then((buf) => {
    if (!buf) return;
    const src = c.createBufferSource();
    src.buffer = buf;
    const g = c.createGain();
    g.gain.value = (gainFor(volume) / MAX_GAIN) * 0.9;
    src.connect(g);
    g.connect(c.destination);
    src.onended = () => { src.disconnect(); g.disconnect(); };
    src.start();
  });
}


const D5 = 587.33;
const A5 = 880.0;
const D6 = 1174.66;



/** Level at 100%. The individual peaks below are conservative on purpose, so
 *  the top of the slider is genuinely loud rather than merely the default. */
const MAX_GAIN = 1.4;

/** Perceived loudness does not follow amplitude, so a linear fader spends its
 *  bottom third doing almost nothing audible. ^1.6 is the taper that makes the
 *  middle of the slider sound like the middle. */
function gainFor(v: number): number {
  return MAX_GAIN * Math.pow(Math.max(0.05, Math.min(1, v)), 1.6);
}

/** Mirrors `soundVolume`. Every window that plays a cue sets it from settings;
 *  the default matches DEFAULT_SETTINGS so a cue fired before settings arrive
 *  is at the right level rather than at full. */
let volume = 0.8;

/** Point the instrument at a new level. Takes effect on the next cue, and on
 *  one already ringing — which is what makes dragging the slider audible. */
export function setCueVolume(next: number): void {
  if (typeof next !== 'number' || !isFinite(next)) return;
  volume = Math.max(0.05, Math.min(1, next));
  if (bus) {
    try { bus.gain.value = gainFor(volume); } catch { /* noop */ }
  }
}

let ctx: AudioContext | null = null;
let bus: GainNode | null = null;
let tick: AudioBuffer | null = null;
/** Shared reverb send; the default signal is deliberately dry. */
let wetSend: GainNode | null = null;


const VOICE: Array<{ ratio: number; gain: number; decay: number }> = [
  { ratio: 1, gain: 1.0, decay: 1.0 },
  { ratio: 2, gain: 0.26, decay: 0.55 },
  { ratio: 2.76, gain: 0.09, decay: 0.3 },
  { ratio: 5.4, gain: 0.035, decay: 0.16 },
];

/** Noise decaying over `seconds`, used as the room's impulse response. */
function impulse(c: AudioContext, seconds: number): AudioBuffer {
  const len = Math.max(1, Math.floor(c.sampleRate * seconds));
  const buf = c.createBuffer(2, len, c.sampleRate);
  for (let ch = 0; ch < buf.numberOfChannels; ch++) {
    const data = buf.getChannelData(ch);
    for (let i = 0; i < len; i++) {
      // ^2.8 is a small dead room — present enough to place the note somewhere,
      // gone well before the second note lands.
      data[i] = (Math.random() * 2 - 1) * Math.pow(1 - i / len, 2.8);
    }
  }
  return buf;
}

/** Lazily build the context and the master chain. Null means this runtime has
 *  no Web Audio, and the cue is simply skipped. */
function instrument(): { c: AudioContext; out: GainNode } | null {
  try {
    if (!ctx || !bus) {
      const Ctor = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!Ctor) return null;
      const c = new Ctor();

      const input = c.createGain();
      input.gain.value = gainFor(volume);

      // Nothing below the fundamental belongs in a UI cue; it only rattles
      // laptop speakers. Nothing above ~7 kHz either — that band is where the
      // inharmonic partials turn a chime back into a beep.
      const low = c.createBiquadFilter();
      low.type = 'highpass';
      low.frequency.value = 180;
      const high = c.createBiquadFilter();
      high.type = 'lowpass';
      high.frequency.value = 7200;
      high.Q.value = 0.7;

      const dry = c.createGain();
      dry.gain.value = 1;
      const room = c.createConvolver();
      room.buffer = impulse(c, 0.7);
      // The tail is darker than the note. A bright reverb on a 200 ms chime is
      // the single fastest way to make an app sound cheap.
      const tail = c.createBiquadFilter();
      tail.type = 'lowpass';
      tail.frequency.value = 3200;
      const wet = c.createGain();
      wet.gain.value = 0.18;

      const glue = c.createDynamicsCompressor();
      glue.threshold.value = -14;
      glue.knee.value = 14;
      glue.ratio.value = 4;
      glue.attack.value = 0.003;
      glue.release.value = 0.25;

      input.connect(low);
      low.connect(high);
      high.connect(dry);
      dry.connect(glue);
      high.connect(room);
      room.connect(tail);
      tail.connect(wet);
      wet.connect(glue);
      glue.connect(c.destination);

      ctx = c;
      bus = input;
      wetSend = wet;
    }
    // A context can be suspended by the OS or by an autoplay policy at any time.
    if (ctx.state === 'suspended') void ctx.resume();
    return { c: ctx, out: bus };
  } catch {
    return null;
  }
}

/** One struck note: fundamental plus its partials, each with its own decay. */
function note(c: AudioContext, out: GainNode, at: number, freq: number, peak: number, decay: number): void {
  for (const p of VOICE) {
    const osc = c.createOscillator();
    const g = c.createGain();
    osc.type = 'sine';
    osc.frequency.setValueAtTime(freq * p.ratio, at);

    const level = peak * p.gain;
    const dur = decay * p.decay;
    // 6 ms of attack: fast enough to feel instant, slow enough that the DAC is
    // never asked for a step. exponentialRamp cannot reach 0, so the tail ends
    // at a millionth of the peak and is then pinned to silence.
    g.gain.setValueAtTime(0, at);
    g.gain.linearRampToValueAtTime(level, at + 0.006);
    g.gain.exponentialRampToValueAtTime(level * 0.0008, at + 0.006 + dur);
    g.gain.setValueAtTime(0, at + 0.006 + dur + 0.001);

    osc.connect(g);
    g.connect(out);
    osc.start(at);
    osc.stop(at + 0.006 + dur + 0.02);
  }
}


/** The 30 ms of filtered air in front of the note. Below the level where it is
 *  audible as noise, and above the level where the cue sounds synthetic. */
function air(c: AudioContext, out: GainNode, at: number, peak: number): void {
  if (!tick || tick.sampleRate !== c.sampleRate) {
    const len = Math.max(1, Math.floor(c.sampleRate * 0.03));
    const buf = c.createBuffer(1, len, c.sampleRate);
    const data = buf.getChannelData(0);
    for (let i = 0; i < len; i++) data[i] = (Math.random() * 2 - 1) * Math.pow(1 - i / len, 6);
    tick = buf;
  }
  const src = c.createBufferSource();
  src.buffer = tick;
  const bp = c.createBiquadFilter();
  bp.type = 'bandpass';
  bp.frequency.value = 2600;
  bp.Q.value = 0.9;
  const g = c.createGain();
  g.gain.value = peak;
  src.connect(bp);
  bp.connect(g);
  g.connect(out);
  src.start(at);
}

/** How wet each pack wants to be. A pack that is meant to sound close and dry
 *  gets no room at all; the send is set per cue rather than per context so the
 *  choice can change without rebuilding the whole instrument. */
const ROOM: Record<CuePack, number> = { minimal: 0, zen: 0, spale: 0.18, chime: 0.22, click: 0 };

/**
 * Play one cue. Safe to call from any renderer, at any time, as often as you
 * like — it never throws and never blocks.
 *
 * Every pack keeps the same grammar, so the sound changes and the meaning does
 * not:
 *   start   rises.   The mic is open.
 *   stop    falls, and quieter. An acknowledgement, not an announcement.
 *   confirm rises higher and brighter. Text landed.
 */
export function playCue(kind: Cue): void {
  const inst = instrument();
  if (!inst) return;
  const { c, out } = inst;
  try {
    if (wetSend) wetSend.gain.value = ROOM[pack] ?? 0.18;
    // 20 ms of lead. Scheduling at exactly `currentTime` lands inside the block
    // already being rendered, and the attack gets clipped back into a tick.
    const t = c.currentTime + 0.02;

    const dir = SAMPLED[pack];
    if (dir) {
      playSample(c, dir, kind);
      return;
    }

    if (pack === 'click') {
      // No pitch to speak of and no tail: for people who want to know the
      // microphone opened and nothing more.
      note(c, out, t, kind === 'stop' ? A5 : D6, 0.1, kind === 'confirm' ? 0.1 : 0.07);
      return;
    }

    if (pack === 'chime') {
      // Ours, opened out: longer decays and a wetter room. The same notes, so
      // it is recognisably the same instrument struck harder.
      if (kind === 'start') {
        air(c, out, t, 0.05);
        note(c, out, t, D5, 0.14, 0.75);
        note(c, out, t + 0.085, A5, 0.16, 1.25);
      } else if (kind === 'stop') {
        note(c, out, t, A5, 0.11, 0.6);
        note(c, out, t + 0.085, D5, 0.12, 1.1);
      } else {
        air(c, out, t, 0.045);
        note(c, out, t, A5, 0.14, 0.6);
        note(c, out, t + 0.09, D6, 0.16, 1.4);
      }
      return;
    }

    // 'spale' — the sound the product shipped with, unchanged.
    if (kind === 'start') {
      air(c, out, t, 0.05);
      note(c, out, t, D5, 0.15, 0.42);
      note(c, out, t + 0.07, A5, 0.17, 0.7);
    } else if (kind === 'stop') {
      note(c, out, t, A5, 0.12, 0.34);
      note(c, out, t + 0.07, D5, 0.12, 0.6);
    } else {
      air(c, out, t, 0.045);
      note(c, out, t, A5, 0.15, 0.34);
      note(c, out, t + 0.075, D6, 0.17, 0.8);
    }
  } catch {
    /* best-effort */
  }
}
