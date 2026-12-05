import React, { useEffect, useState, useRef, useCallback } from 'react';
import { Check, AlertTriangle, X, Square } from 'lucide-react';
// The letter off the program's own icon, not SpaleLogo's calligraphic one.
// This button sits a few centimetres from the taskbar, where the same program
// is drawing the same letter a different way — see SpaleMark.
import { SpaleMark } from '../components/SpaleMark';
import { t, type UiLang } from '../../shared/i18n';
import type { VoiceBubbleState, RecordingMode, UserSettings } from '../../shared/types';
import './voice-button.css';


const BARS = 7;




export const BubbleApp: React.FC = () => {
  const [state, setState] = useState<VoiceBubbleState>('idle');
  const [levels, setLevels] = useState<number[]>(() => new Array(BARS).fill(0));
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const dragRef = useRef<{
    down: boolean; dragging: boolean; moved: boolean; x: number; y: number; raf: number | null;
  }>({ down: false, dragging: false, moved: false, x: 0, y: 0, raf: null });

  // Recording mode drives how the bubble triggers dictation:
  //   'toggle' → tap to start/stop (drag to move) — the original behavior.
  //   'hold' / 'ptt' → hold-to-talk (pointer down starts, up stops; drag disabled).
  const modeRef = useRef<RecordingMode>('toggle');
  const holdingRef = useRef(false);
  const [autoHide, setAutoHide] = useState(false); // cloudAutoHide (dim when idle)
  const [draggable, setDraggable] = useState(true);
  const [uiLang, setUiLang] = useState<UiLang>('en');

  const [pillH, setPillH] = useState(
    () => Number(new URLSearchParams(window.location.search).get('size')) || 40,
  );
  const compact = pillH < 36;
  const u = pillH / 40;
  const markPx = Math.round(24 * u);
  const cancelPx = Math.round(14 * u);
  const stopPx = Math.round(10 * u);

  useEffect(() => {
    document.documentElement.style.background = 'transparent';
    document.body.style.background = 'transparent';
    document.body.style.overflow = 'hidden';
    document.body.style.margin = '0';
  }, []);

  useEffect(() => {
    const offLevel = window.spaleVoice?.onMicLevel?.((l) => {
      setLevels((prev) => [...prev.slice(1), l]);
    });
    const offState = window.spaleVoice?.onVoiceStateUpdate?.((s) => {
      setState((s.state as VoiceBubbleState) || 'idle');
      // Load-bearing: without it the meter freezes at the last value it saw.
      if (s.state !== 'recording') setLevels(new Array(BARS).fill(0));
      setErrorMsg(s.error ?? null);
    });
    return () => { offLevel?.(); offState?.(); };
  }, []);

  // Cache the recording mode (init from settings, keep fresh on changes) so the
  // pointer handlers can branch between tap-toggle and hold-to-talk synchronously.
  useEffect(() => {
    const apply = (s?: UserSettings) => {
      if (!s) return;
      if (s.recordingMode) modeRef.current = s.recordingMode;
      // Match the native dock metrics, including the user's size setting.
      if (typeof s.cloudSize === 'number' && isFinite(s.cloudSize)) {
        setPillH(Math.round(40 * Math.min(1.5, Math.max(0.75, s.cloudSize))));
      }
      setDraggable(modeRef.current === 'toggle');
      setAutoHide(!!s.cloudAutoHide);
      if (s.uiLanguage) setUiLang(s.uiLanguage);
    };
    window.spaleVoice?.getSettings?.().then(apply).catch(() => { /* noop */ });
    const offSettings = window.spaleVoice?.onSettingsChanged?.(apply);
    return () => { offSettings?.(); };
  }, []);

  // Window blur safety: if a hold is in progress and the bubble loses focus,
  // release it so recording never sticks on.
  useEffect(() => {
    const onBlur = () => {
      if (holdingRef.current) {
        holdingRef.current = false;
        window.spaleVoice?.bubbleHoldStop?.();
      }
    };
    window.addEventListener('blur', onBlur);
    return () => window.removeEventListener('blur', onBlur);
  }, []);

  const pillRef = useRef<HTMLDivElement | null>(null);
  const sentRef = useRef('');
  const report = useCallback(() => {
    const el = pillRef.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    const key = `${Math.round(r.left)},${Math.round(r.top)},${Math.round(r.width)},${Math.round(r.height)}`;
    if (key === sentRef.current) return;
    sentRef.current = key;
    window.spaleVoice?.bubbleShape?.(r.left, r.top, r.width, r.height);
  }, []);

  useEffect(() => {
    let raf = 0;
    const until = performance.now() + 260;
    const pump = () => {
      report();
      if (performance.now() < until) raf = requestAnimationFrame(pump);
    };
    pump();
    return () => cancelAnimationFrame(raf);
  }, [report, state, compact, pillH, draggable]);

  useEffect(() => {
    const el = pillRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => report());
    ro.observe(el);
    return () => ro.disconnect();
  }, [report]);

  // ── Pointer handling ──────────────────────────────────────────────────────
  // Dragging is the HOST's job — -webkit-app-region cannot move a non-activating
  // window — so it stays exactly these three calls on exactly these three
  // events: buttonDragStart on pointerdown, buttonDragMove on pointermove,
  // buttonDragEnd on pointerup.
  const onPointerDown = useCallback((e: React.PointerEvent) => {
    if (e.button !== 0) return;
    const dragMode = modeRef.current === 'toggle';
    // Hold-to-talk: start recording on press; no drag tracking.
    if (!dragMode) {
      (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
      holdingRef.current = true;
      window.spaleVoice?.bubbleHoldStart?.();
      return;
    }
    const d = dragRef.current;
    d.down = true; d.moved = false; d.x = e.clientX; d.y = e.clientY;
    // Only a press that actually opened a drag may close one. Tracking it here
    // rather than re-reading the mode at release keeps start and end paired even
    // if Recording mode changes mid-press.
    d.dragging = dragMode;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    if (d.dragging) window.spaleVoice?.buttonDragStart?.();
  }, []);

  const onPointerMove = useCallback((e: React.PointerEvent) => {
    const d = dragRef.current;
    if (!d.down || !d.dragging) return; // no drag in hold-to-talk
    if (!d.moved && Math.hypot(e.clientX - d.x, e.clientY - d.y) > 4) d.moved = true;
    if (d.moved && d.raf == null) {
      d.raf = requestAnimationFrame(() => { d.raf = null; window.spaleVoice?.buttonDragMove?.(); });
    }
  }, []);

  const onPointerUp = useCallback((e: React.PointerEvent) => {
    // Safety: a hold can outlive its mode (e.g. the user changes Recording mode
    // to 'toggle' while still pressing). Whatever the *current* mode, if a hold
    // is in flight, releasing the pointer must always stop it so recording can
    // never get stuck on.
    if (holdingRef.current) {
      holdingRef.current = false;
      window.spaleVoice?.bubbleHoldStop?.();
      try { (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId); } catch { /* noop */ }
      return;
    }
    const d = dragRef.current;
    if (!d.down) return; // hold-to-talk with no active hold (nothing to release)
    d.down = false;
    if (d.raf != null) { cancelAnimationFrame(d.raf); d.raf = null; }
    if (d.dragging) window.spaleVoice?.buttonDragEnd?.();
    d.dragging = false;
    try { (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId); } catch { /* noop */ }
    if (d.moved) return;
    // A tap.
    if (modeRef.current === 'toggle') window.spaleVoice?.bubbleToggleDictation?.();
  }, []);

  // A cancelled DRAG is closed too, but only one that actually moved the window.
  // buttonDragEnd is what writes the new position down and switches placement to
  // 'custom'; without it a cancelled drag leaves the bubble sitting somewhere the
  // host never recorded. The `moved` guard is why this is safe: a cancelled press
  // that never moved anything must not rewrite the user's position setting.
  const onPointerCancel = useCallback((e: React.PointerEvent) => {
    const d = dragRef.current;
    if (d.raf != null) { cancelAnimationFrame(d.raf); d.raf = null; }
    if (d.dragging && d.moved) window.spaleVoice?.buttonDragEnd?.();
    d.down = false; d.dragging = false; d.moved = false;
    if (holdingRef.current) {
      holdingRef.current = false;
      window.spaleVoice?.bubbleHoldStop?.();
      try { (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId); } catch { /* noop */ }
    }
  }, []);

  const onContextMenu = useCallback((e: React.MouseEvent) => {
    e.preventDefault();
    window.spaleVoice?.buttonContextMenu?.();
  }, []);

  // ── The transport ─────────────────────────────────────────────────────────
  // THE BUTTONS MUST NOT START A DRAG. The pill is the drag handle and it
  // captures the pointer on pointerdown, so without stopping propagation here
  // every press of cancel or stop would begin a window drag — and in
  // hold-to-talk it would also arm the microphone.
  const swallow = useCallback((e: React.PointerEvent) => {
    e.stopPropagation();
  }, []);
  const onCancel = useCallback((e: React.MouseEvent) => {
    e.stopPropagation();
    window.spaleVoice?.bubbleCancel?.();
  }, []);
  const onStop = useCallback((e: React.MouseEvent) => {
    e.stopPropagation();
    // bubbleHoldStop, not toggle: it is ungated and it no-ops when the engine is
    // not recording, so one button works in every recording mode.
    window.spaleVoice?.bubbleHoldStop?.();
  }, []);

  const ariaLabel =
    state === 'recording' ? 'Listening — click to stop'
    : state === 'processing' ? 'Transcribing'
    : state === 'error' ? (errorMsg || 'Dictation error')
    : 'SpaleVoice — click to dictate';

  const status =
    state === 'recording' ? 'listening'
    : state === 'processing' ? 'thinking'
    : state;

  const listening = state === 'recording';
  const showControls = listening && draggable;
  const logoOnly = !listening;

  const cls = [
    'svp-pill',
    compact ? 'svp-compact' : '',
    logoOnly ? 'svp-logo-only' : '',
    draggable ? 'svp-draggable' : '',
    autoHide && state === 'idle' ? 'svp-dim' : '',
  ].filter(Boolean).join(' ');

  return (
    <div
      className="svp-window"
      style={{ ['--svp-h' as string]: `${pillH}px`, ['--svp-u' as string]: u } as React.CSSProperties}
    >
      <div
        ref={pillRef}
        className={cls}
        data-status={status}
        aria-label={ariaLabel}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerCancel}
        onContextMenu={onContextMenu}
      >

        <span className="svp-anchor">
          {state === 'processing' && <span className="svp-spinner" aria-hidden="true" />}
          {state === 'success' && (
            <Check className="svp-glyph svp-glyph-ok" size={Math.round((compact ? 14 : 16) * u)} strokeWidth={2.5} />
          )}
          {state === 'error' && (
            <AlertTriangle className="svp-glyph svp-glyph-err" size={Math.round((compact ? 13 : 15) * u)} strokeWidth={2.25} />
          )}
          {state !== 'processing' && state !== 'success' && state !== 'error' && (
            <SpaleMark size={markPx} className="svp-logo" />
          )}
        </span>


        {listening && (
          <>
            <div className="svp-bars" aria-hidden="true">
              {levels.map((sample, i) => {
                const amplitude = Number.isFinite(sample) ? Math.sqrt(Math.min(1, Math.max(0, sample))) : 0;
                const height = 0.12 + 0.88 * amplitude;
                return (
                  <span
                    key={i}
                    style={{ transform: `scaleY(${height})`, opacity: 0.5 + amplitude * 0.5 }}
                  />
                );
              })}
            </div>
          </>
        )}


        {showControls && (
          <div className="svp-controls">
            <button
              type="button"
              className="svp-btn svp-btn-cancel"
              aria-label={t(uiLang, 'action.cancel')}
              onPointerDown={swallow}
              onClick={onCancel}
            >
              <X size={cancelPx} strokeWidth={2.5} />
            </button>
            <button
              type="button"
              className="svp-btn svp-btn-stop"
              aria-label={t(uiLang, 'action.stop')}
              onPointerDown={swallow}
              onClick={onStop}
            >
              <Square size={stopPx} fill="currentColor" strokeWidth={0} />
            </button>
          </div>
        )}
      </div>
    </div>
  );
};
