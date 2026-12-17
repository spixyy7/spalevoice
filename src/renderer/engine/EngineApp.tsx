import React, { useEffect, useRef, useState } from 'react';
import { MicRecorder, PREROLL_MS, canRemovePcSound, encodeWavBase64 } from './recorder';
import { VoiceTurns } from './voiceTurns';
import voiceModelUrl from './silero-vad.bin?url';
import { playCue, setCueVolume, setCuePack } from '../audio/cues';
import type {
  DictationLang, MicSensitivity, MissingKey, NoiseSuppression, PublicConfig, VoiceState,
} from '../../shared/types';

interface DictationSession {
  readonly id: number;
  recording: boolean;
  ready: boolean;
  cancelled: boolean;
  closed: boolean;
  recorder: MicRecorder | null;
  transcriptions: Promise<void>;
  outputs: Promise<void>;
  anyInjected: boolean;
  /** Something said in this session failed to be transcribed or typed. */
  failed: boolean;
  /** How long a pause ends a turn, in a session that stays open from one
   *  request to the next (a conversation with the AI). 0 in every other. */
  readonly turnMs: number;
  readonly realtime: VoiceTurns | null;
  /** Counts up whenever somebody starts or stops speaking, so that a pause
   *  that was being waited for knows it was broken. */
  turn: number;
  /** From the first word until the pause that ends it. */
  inTurn: boolean;
  voiceAt?: number;
  muted: boolean;
  close: Promise<void> | null;
  closeSettled: boolean;
}

/**
 * EngineApp — runs in the HIDDEN engine window. It owns the microphone recorder
 * and the transcribe→inject pipeline. It never shows UI; everything the user
 * sees is the floating bubble, which this drives via main-process broadcasts.
 *
 * Flow per dictation session:
 *   hotkey/tap/tray → main → onDictationToggle → start recorder
 *   recorder emits a VAD segment → encode WAV → spaleVoice.transcribe()
 *   → got text → spaleVoice.injectText() types it into the focused field
 * Transcriptions and injections each run on their own serial chain so segments
 * are transcribed in order and phrases never overlap while typing.
 */
export const EngineApp: React.FC = () => {
  const [status, setStatus] = useState('idle');

  const recordingRef = useRef(false);
  const recorderRef = useRef<MicRecorder | null>(null);
  const langRef = useRef<DictationLang>('sr');
  const micIdRef = useRef<string>('');
  /** What the selected model is still missing, straight from main. Null means
   *  it can run — including the two cases `hasKey` could never express: a local
   *  model, which needs no key at all, and Scribe, which needs a different one. */
  const missingKeyRef = useRef<MissingKey>('openai');
  // Each job captures one immutable session identity. Closing/cancelling it is
  // permanent, even after a drain timeout or after another session has started.
  const sessionRef = useRef<DictationSession | null>(null);
  const nextSessionId = useRef(0);
  const startIntentRef = useRef<object | null>(null);
  const closeBarrierRef = useRef<Promise<void> | null>(null);
  const lastLevelEmit = useRef(0);
  const successTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Cached sound prefs (refreshed on settings change). Sounds play here in the
  // renderer because the main process can't play audio cleanly.
  const soundOnRecordRef = useRef(false);
  const soundOnInsertRef = useRef(false);
  // How hard our own denoiser works. Applied per finished utterance, so it can
  // be changed live — no recorder restart, no gap mid-sentence.
  const noiseRef = useRef<NoiseSuppression>('off');
  // VAD sensitivity is read when the recorder is constructed → restart on change.
  const sensitivityRef = useRef<MicSensitivity>('medium');
  // Decided when the microphone is opened → restart on change as well.
  const removePcSoundRef = useRef(true);
  const voiceModelRef = useRef<ArrayBuffer | null>(null);
  // Auto-stop is read live every frame → no restart needed.
  const autoStopMsRef = useRef(0);

  const pushState = (s: VoiceState) => { setStatus(s.state); window.spaleVoice?.statePush?.(s); };

  function applyConfig(c: PublicConfig): void {
    // A bridge that predates `missingKey` — or the preview harness — falls back
    // to the question the engine used to ask. Better a stale answer than a
    // microphone that cannot be opened because a field was undefined.
    missingKeyRef.current = c.missingKey !== undefined ? c.missingKey : (c.hasKey ? null : 'openai');
  }

  // The engine mounting IS the app being ready — it owns the recorder, and
  // nothing else has to be true for a hotkey press to work. Tell main so the
  // launch splash can dismiss on a real signal rather than a guessed delay.
  useEffect(() => { window.spaleVoice?.engineReady?.(); }, []);

  // Both are only read here, ahead of the first press: no microphone is opened.
  useEffect(() => {
    fetch(voiceModelUrl)
      .then((r) => { if (!r.ok) throw new Error(`HTTP ${r.status}`); return r.arrayBuffer(); })
      .then((b) => { voiceModelRef.current = b; })
      .catch((err) => console.warn('[engine] no voice detector, loudness alone decides:', (err as Error)?.message));
    void canRemovePcSound();
  }, []);

  // NOT WARMED AT LAUNCH, and it was tried.
  //
  // The first getUserMedia after a launch waits for Windows to bring the audio
  // driver up: measured here at 1549 ms cold against 198 ms warm. Opening and
  // immediately releasing a stream at startup does shorten it — to 1022 ms —
  // but the device goes cold again within about twenty seconds, so it only ever
  // helps somebody who dictates in the first breath after launching. Every
  // other press pays the same cost as before.
  //
  // Half a second, once, for a microphone indicator that blinks on every start
  // is a bad trade in a dictation app, and holding the stream open to keep it
  // warm — the only thing that would actually work — means the microphone
  // light is on for as long as the program is running. It is not worth it, and
  // the delay is Windows', not ours: nothing in the bridge or the gate takes
  // more than about forty milliseconds.


  // ── Config / language sync ──────────────────────────────────────────────────
  useEffect(() => {
    let active = true;
    window.spaleVoice?.getConfig?.().then((c) => {
      if (!active || !c) return;
      micIdRef.current = c.micId || '';
      applyConfig(c);
      langRef.current = c.lang || 'sr-en';
    }).catch(() => { /* noop */ });
    window.spaleVoice?.getDictationLang?.().then((l) => { if (active && l) langRef.current = l; }).catch(() => { /* noop */ });

    // Sound prefs: cache now, refresh on every settings change.
    window.spaleVoice?.getSettings?.().then((s) => {
      if (!active || !s) return;
      soundOnRecordRef.current = !!s.soundOnRecord;
      soundOnInsertRef.current = !!s.soundOnInsert;
      setCueVolume(s.soundVolume);
      setCuePack(s.cueSound);
      noiseRef.current = s.noiseSuppression || 'off';
      sensitivityRef.current = s.micSensitivity || 'medium';
      removePcSoundRef.current = s.removePcSound !== false;
      autoStopMsRef.current = (s.autoStopSeconds || 0) * 1000;
    }).catch(() => { /* noop */ });
    const offSettings = window.spaleVoice?.onSettingsChanged?.((s) => {
      if (!s) return;
      soundOnRecordRef.current = !!s.soundOnRecord;
      soundOnInsertRef.current = !!s.soundOnInsert;
      setCueVolume(s.soundVolume);
      setCuePack(s.cueSound);
      autoStopMsRef.current = (s.autoStopSeconds || 0) * 1000;
      if (!sessionRef.current?.turnMs) recorderRef.current?.setAutoStopMs(autoStopMsRef.current);
      const nextSensitivity = s.micSensitivity || 'medium';
      const nextRemove = s.removePcSound !== false;
      const reopen = nextSensitivity !== sensitivityRef.current || nextRemove !== removePcSoundRef.current;
      sensitivityRef.current = nextSensitivity;
      removePcSoundRef.current = nextRemove;
      // The VAD floor is computed when the recorder is constructed, so changing
      // it mid-session means rebuilding. The denoiser is not — it runs over each
      // finished utterance, so it can simply be told.
      noiseRef.current = s.noiseSuppression || 'off';
      recorderRef.current?.setNoiseSuppression(noiseRef.current);
      if (reopen && recordingRef.current) restartRecorder();
    });

    const offLang = window.spaleVoice?.onDictationLang?.((l) => { if (l) langRef.current = l; });
    const offCfg = window.spaleVoice?.onConfigChanged?.((c) => {
      applyConfig(c);
      if ((c.micId || '') !== micIdRef.current) {
        micIdRef.current = c.micId || '';
        if (recordingRef.current) restartRecorder();
      }
    });
    const offMic = window.spaleVoice?.onEngineSetMic?.((deviceId) => {
      if ((deviceId || '') !== micIdRef.current) {
        micIdRef.current = deviceId || '';
        if (recordingRef.current) restartRecorder();
      }
    });
    const offToggle = window.spaleVoice?.onDictationToggle?.((how) => { void toggle(how?.pause); });
    // Hold-to-talk relays: start()/stop() are idempotent (no-op if already in the
    // target state), so these drive the same recorder path without a toggle.
    const offStart = window.spaleVoice?.onDictationStart?.(() => { void start(); });
    const offStop = window.spaleVoice?.onDictationStop?.(() => { void stop(); });
    const offCancel = window.spaleVoice?.onDictationCancel?.(() => { void cancel(); });
    const offMute = window.spaleVoice?.onDictationMute?.((on) => {
      const session = sessionRef.current;
      if (!session || !canContinue(session) || !session.recording) return;
      session.muted = on;
      session.recorder?.setMuted(on);
    });

    return () => {
      active = false;
      startIntentRef.current = null;
      clearSuccessTimer();
      const session = sessionRef.current;
      if (session) {
        session.cancelled = true;
        session.closed = true;
        session.recording = false;
        try { session.recorder?.stop(); } catch { /* noop */ }
        session.recorder = null;
      }
      sessionRef.current = null;
      recorderRef.current = null;
      recordingRef.current = false;
      offLang?.(); offCfg?.(); offMic?.(); offToggle?.(); offStart?.(); offStop?.(); offCancel?.(); offMute?.(); offSettings?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ── The network ─────────────────────────────────────────────────────────────
  // Main has no online/offline event; a renderer does, and this one is always
  // alive, so it tells main when the connection comes and goes.
  useEffect(() => {
    const push = () => { try { window.spaleVoice?.netOnline?.(navigator.onLine); } catch { /* noop */ } };
    push();
    window.addEventListener('online', push);
    window.addEventListener('offline', push);
    return () => { window.removeEventListener('online', push); window.removeEventListener('offline', push); };
  }, []);

  // ── Pipeline ────────────────────────────────────────────────────────────────
  function canContinue(session: DictationSession): boolean {
    return sessionRef.current === session && !session.cancelled && !session.closed;
  }

  function ownsRecorder(session: DictationSession, rec: MicRecorder): boolean {
    return canContinue(session) && session.recording && session.recorder === rec;
  }

  function newSession(recording: boolean, turnMs = 0): DictationSession {
    return { id: ++nextSessionId.current, recording, ready: false, cancelled: false, closed: false,
      recorder: null, transcriptions: Promise.resolve(), outputs: Promise.resolve(),
      anyInjected: false, failed: false, turnMs, turn: 0, inTurn: false, muted: false,
      realtime: turnMs > 0 && turnMs < 1000 ? new VoiceTurns() : null,
      close: null, closeSettled: false };
  }

  /** Something said could not be transcribed or handed on. A conversation goes
   *  on without it: the next sentence may work, and the microphone is open. */
  function fault(session: DictationSession, error: string): void {
    const live = session.turnMs > 0 && session.recording;
    if (!live) session.failed = true;
    pushState({ state: 'error', error, ...(live ? { live } : {}) });
    if (live) setTimeout(() => { if (canContinue(session) && session.recording) pushState({ state: 'recording' }); }, 3000);
  }

  /** Somebody speaks or stops, in a conversation. Once the pause is long enough
   *  and everything before it is recognised, what was said is a whole request. */
  function onVoice(session: DictationSession, speaking: boolean, silentMs: number): void {
    if (!session.turnMs) return;
    const mine = ++session.turn;
    if (speaking) {
      session.voiceAt = performance.now();
      if (!session.inTurn) { session.inTurn = true; void window.spaleVoice?.dictationSpeaking?.(); }
      return;
    }
    if (session.realtime && silentMs >= session.turnMs) {
      session.inTurn = false;
      // A second voice onset must never erase the preceding pause while
      // speech recognition is in flight. No background-window timer here.
      session.transcriptions = session.realtime.end(async () => {
        await session.outputs;
        if (!canContinue(session)) return;
        try {
          await window.spaleVoice.dictationTurn();
          if (canContinue(session) && session.inTurn) await window.spaleVoice.dictationSpeaking();
        } catch {
          if (canContinue(session)) fault(session, 'Could not send the voice command.');
        }
      });
      return;
    }
    const same = () => canContinue(session) && session.recording && session.turn === mine;
    setTimeout(async () => {
      if (!same()) return;
      await session.transcriptions;
      await session.outputs;
      if (!same()) return;
      session.inTurn = false;
      void window.spaleVoice?.dictationTurn?.();
    }, Math.max(0, session.turnMs - silentMs));
  }

  function enqueueSegment(session: DictationSession, samples: Float32Array): void {
    if (!canContinue(session) || !session.recording) return;
    // When it was spoken. It can wait in line behind a slow one, and "allow"
    // must not answer a question that came up after it was said.
    const estimate = performance.now() - samples.length / 16 + PREROLL_MS;
    // The pre-roll can be shorter right after another request. Never date
    // a permission reply later than the moment we heard the voice start.
    const spoken = Math.min(estimate, session.voiceAt ?? estimate);
    const age = () => Math.max(0, performance.now() - spoken);
    const recognise = async () => {
      if (!canContinue(session)) return;
      return window.spaleVoice.transcribe(encodeWavBase64(samples), langRef.current, age());
    };
    const accept = (res: Awaited<ReturnType<typeof recognise>>) => {
      if (!canContinue(session)) return;
      if (res?.error) {
        fault(session, res.error);
      } else if (res?.text) {
        enqueueInjection(session, res.text + ' ', age);
        if (session.recording) pushState({ state: 'recording' });
      }
    };
    const fail = (err: unknown) => {
      if (canContinue(session)) fault(session, (err as Error)?.message || 'transcription failed');
    };
    session.transcriptions = session.realtime
      ? session.realtime.segment(recognise, accept, fail)
      : session.transcriptions.then(recognise).then(accept, fail);
  }

  function enqueueInjection(session: DictationSession, text: string, age: () => number): void {
    if (!text.trim() || !canContinue(session)) return;
    session.outputs = session.outputs.then(async () => {
      if (!canContinue(session)) return;
      try {
        // This guard prevents NEW calls from stale jobs. It cannot retract an
        // OS operation that an earlier outputSegment call already submitted.
        const r = await window.spaleVoice.outputSegment(text, age());
        if (!canContinue(session)) return;
        if (r?.ok) session.anyInjected = true;
        else fault(session, r?.error || 'injection failed');
      } catch (err) {
        if (canContinue(session)) fault(session, (err as Error)?.message || 'injection failed');
      }
    });
  }

  // ── Recorder lifecycle ──────────────────────────────────────────────────────
  function buildRecorder(session: DictationSession): MicRecorder {
    const rec: MicRecorder = new MicRecorder({
      deviceId: micIdRef.current || undefined,
      noiseSuppression: noiseRef.current,
      sensitivity: sensitivityRef.current,
      voiceModel: voiceModelRef.current,
      removePcSound: removePcSoundRef.current,
      // A conversation is mostly silence; the host ends one that is forgotten.
      autoStopMs: session.turnMs ? 0 : autoStopMsRef.current,
      turnMs: session.turnMs,
      onVoiceState: (speaking, silentMs) => { if (ownsRecorder(session, rec)) onVoice(session, speaking, silentMs ?? 0); },
      onSegment: (samples) => { if (ownsRecorder(session, rec)) enqueueSegment(session, samples); },
      onAutoStop: () => {
        if (!ownsRecorder(session, rec)) return;
        console.log('[engine] auto-stop: silence limit reached');
        void stop();
      },
      onError: (err) => {
        if (ownsRecorder(session, rec)) pushState({ state: 'error', error: `Microphone error: ${err.message}` });
      },
      onMicLevel: (lvl) => {
        if (!ownsRecorder(session, rec)) return;
        const now = Date.now();
        if (now - lastLevelEmit.current < 50) return;
        lastLevelEmit.current = now;
        window.spaleVoice?.micLevelPush?.(lvl);
      },
    });
    rec.setMuted(session.muted); // a replaced recorder stays as deaf as the one before
    return rec;
  }

  async function openRecorder(session: DictationSession, rec: MicRecorder, initial: boolean): Promise<void> {
    try {
      await rec.start();
      if (!ownsRecorder(session, rec)) { try { rec.stop(); } catch { /* noop */ } return; }
      if (!session.ready) {
        session.ready = true;
        if (initial && soundOnRecordRef.current) playCue('start');
        pushState({ state: 'recording' });
      }
    } catch (err: any) {
      try { rec.stop(); } catch { /* noop */ }
      // An old device request may reject after a restart or after a new session.
      // It owns neither the replacement recorder nor that session's UI state.
      if (!ownsRecorder(session, rec)) return;
      session.recorder = null;
      recorderRef.current = null;
      pushState({ state: 'error', error: micErrorMessage(err) });
      if (initial) {
        session.recording = false;
        session.closed = true;
        recordingRef.current = false;
      } else {
        void stop();
      }
    }
  }

  function restartRecorder(): void {
    const session = sessionRef.current;
    // A pending start already owns a session, but may still be validating config.
    // Settings events only replace an existing recorder; start creates the first
    // one after eligibility succeeds, using the latest cached preferences.
    if (!session || !canContinue(session) || !session.recording || !session.recorder) return;
    // Keep the old identity while stop synchronously flushes its current speech.
    if (session.recorder) { try { session.recorder.stop(); } catch { /* noop */ } }
    const rec = buildRecorder(session);
    session.recorder = rec;
    recorderRef.current = rec;
    void openRecorder(session, rec, false);
  }

  function clearSuccessTimer(): void {
    if (successTimer.current) { clearTimeout(successTimer.current); successTimer.current = null; }
  }

  async function start(turnMs = 0): Promise<void> {
    if (recordingRef.current || startIntentRef.current) return;
    const intent = {};
    startIntentRef.current = intent;
    clearSuccessTimer();
    try {
      const barrier = closeBarrierRef.current;
      if (barrier) {
        const settled = await waitWithin(barrier, 4000);
        if (startIntentRef.current !== intent) return;
        if (!settled) {
          pushState({ state: 'error', error: 'Previous dictation is still finishing. Please try starting again.' });
          return;
        }
      }
      if (startIntentRef.current !== intent) return;
      const session = newSession(true, turnMs);
      sessionRef.current = session;
      recordingRef.current = true;
      if (missingKeyRef.current) {
        try {
          const c = await window.spaleVoice.getConfig();
          if (!canContinue(session) || !session.recording) return;
          applyConfig(c);
        } catch { /* report the cached missing key below, only if still current */ }
      }
      if (!canContinue(session) || !session.recording) return;
      if (missingKeyRef.current) {
        session.recording = false;
        session.closed = true;
        recordingRef.current = false;
        pushState({ state: 'error', error: missingKeyMessage(missingKeyRef.current) });
        window.spaleVoice?.openSettings?.();
        return;
      }
      // The pill and the start sound wait for the microphone. In 1.15.14 they
      // answered the press, but Windows takes 0.5 to 1.7 s to wake the device
      // after a pause (measured), and everything said in that gap under an
      // open pill was lost. Now the pill opening means it is listening.
      const rec = buildRecorder(session);
      session.recorder = rec;
      recorderRef.current = rec;
      await openRecorder(session, rec, true);
    } finally {
      if (startIntentRef.current === intent) startIntentRef.current = null;
    }
  }

  function closeSession(session: DictationSession, cancelSession: boolean): Promise<void> {
    const newlyCancelled = cancelSession && !session.cancelled;
    if (cancelSession) session.cancelled = true; // Never reset for this identity.
    if (newlyCancelled && !session.recording) {
      window.spaleVoice?.micLevelPush?.(0);
      pushState({ state: 'idle' });
    }
    if (session.close) return session.close;
    const wasRecording = session.recording;
    // Normal stop must flush while both session and recorder still own their
    // callbacks. Cancel invalidates first, so the same synchronous flush drops.
    if (session.recorder) { try { session.recorder.stop(); } catch { /* noop */ } }
    session.recorder = null;
    recorderRef.current = null;
    session.recording = false;
    recordingRef.current = false;
    if (wasRecording && soundOnRecordRef.current) playCue('stop');
    if (wasRecording) {
      if (session.cancelled) { window.spaleVoice?.micLevelPush?.(0); pushState({ state: 'idle' }); }
      else pushState({ state: 'processing' });
    }
    const closing = (async () => {
      await waitWithin(session.transcriptions, 15000);
      await waitWithin(session.outputs, 4000);
      // No late transcription/output response may enqueue work after finalizing,
      // even when a normal stop's bounded drain ended before its provider did.
      session.closed = true;
      const ending = Promise.resolve().then(() => window.spaleVoice?.dictationEnd?.()).then(() => {}, () => {});
      await waitWithin(ending, 4000);
      if (sessionRef.current === session) {
        window.spaleVoice?.micLevelPush?.(0);
        if (!session.cancelled && session.anyInjected) {
          if (soundOnInsertRef.current) playCue('confirm');
          pushState({ state: 'success' });
          successTimer.current = setTimeout(() => {
            successTimer.current = null;
            if (sessionRef.current === session && !session.cancelled) pushState({ state: 'idle' });
          }, 900);
        } else if (!session.cancelled && session.failed) {
          // The fault stays on the pill long enough to be seen. It used to be
          // replaced by idle ten milliseconds later, which read as the app
          // simply doing nothing with what was said.
          successTimer.current = setTimeout(() => {
            successTimer.current = null;
            if (sessionRef.current === session && !session.cancelled) pushState({ state: 'idle' });
          }, 3000);
        } else if (!session.cancelled || wasRecording) {
          pushState({ state: 'idle' });
        }
      }
      // Keep native finalization serialized even when the UI wait timed out.
      // start() waits at most four seconds and then requires a fresh user action.
      await ending;
    })();
    session.close = closing;
    closeBarrierRef.current = closing;
    const releaseBarrier = () => {
      session.closeSettled = true;
      if (closeBarrierRef.current === closing) closeBarrierRef.current = null;
    };
    void closing.then(releaseBarrier, releaseBarrier);
    return closing;
  }

  async function cancel(): Promise<void> {
    startIntentRef.current = null;
    clearSuccessTimer();
    let session = sessionRef.current;
    if (!session || (session.closed && (!session.close || session.closeSettled))) {
      // Main can set its cancellation flag while the renderer is idle. An idle
      // acknowledgement still closes that flag, without reviving an old job.
      session = newSession(false);
      sessionRef.current = session;
    }
    await closeSession(session, true);
  }

  async function stop(): Promise<void> {
    startIntentRef.current = null;
    const session = sessionRef.current;
    if (!session) return;
    if (session.close) { await session.close; return; }
    if (!session.recording) return;
    await closeSession(session, false);
  }

  async function toggle(turnMs = 0): Promise<void> {
    if (recordingRef.current || startIntentRef.current) await stop();
    else await start(turnMs);
  }


  return (
    <div style={{ fontFamily: 'monospace', fontSize: 12, color: '#8a93a8', padding: 8 }}>
      SpaleVoice engine — {status}
    </div>
  );
};

/** Bound a UI/drain wait without changing the lifetime of the underlying job. */
function waitWithin(promise: Promise<unknown>, ms: number): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    promise.then(() => { clearTimeout(timer); resolve(true); }, () => { clearTimeout(timer); resolve(true); });
  });
}

/** Name the key that is actually missing. "No OpenAI API key" in front of
 *  somebody who deliberately chose ElevenLabs — and pasted an ElevenLabs key
 *  into the box the settings window put there for it — is not an error message,
 *  it is an accusation about the wrong thing. */
function missingKeyMessage(missing: Exclude<MissingKey, null>): string {
  // A server of one's own is missing an address, not a key.
  if (missing === 'server') return 'Your server has no address yet — opening Settings.';
  return missing === 'elevenlabs'
    ? 'Scribe needs an ElevenLabs key — opening Settings.'
    : 'No OpenAI API key — opening Settings.';
}

function micErrorMessage(err: any): string {
  if (err?.name === 'NotAllowedError') return 'Microphone access denied.';
  if (err?.name === 'NotFoundError') return 'No microphone found.';
  return `Failed to start recording: ${err?.message || err}`;
}
