import React, { useEffect, useRef, useState } from 'react';
import type { SplashPhase } from '../../shared/types';
import { t, type UiLang } from '../../shared/i18n';
import { SpaleMark } from '../components/SpaleMark';
import { VoiceLine, LAUNCH_PHRASE } from '../components/VoiceLine';
import './splash.css';

// ─── Launch splash (RENDERER) ────────────────────────────────────────────────
// The plate you see for the second it takes the hidden engine renderer to boot.
// 440x280, transparent, never focused, click-through — see
// src-tauri/src/splash.rs, which owns the whole lifecycle.
//
// THE IDEA: the app's own tile and name, and under them the voice line — the
// row of bars this product draws wherever sound is shown. Here it is the
// progress. A third of the bars light when the plate appears, the next third
// when the engine's page has loaded, the rest when the engine says it is up.
// Nothing fills on a timer: a bar is lit because something finished.
//
// (The plate used to carry a ruler — thirty-three ticks that drew themselves in
// and then meant nothing. A scale with no pointer is decoration, and it took
// the room the name should have had, which was set at 11px.)
//
// HONESTY is the one functional requirement. The status line only ever shows a
// phase the host actually reported, and 'dismiss' is deliberately a separate
// phase from 'ready' (they are ~650ms apart), so the exit can never rewrite the
// text. If the engine dies on the way up, the last thing on screen is the phase
// it reached, fading out — not a fake "Ready".
//
// COLOUR. None. --sv-signal means live input is being captured, and the
// microphone is not open at launch; the bars turn amber in the settings window
// when it is. The same drawing meaning two things in two colours is the point.

type ShownPhase = Exclude<SplashPhase, 'dismiss'>;

/** The catalogue key for each phase. There is deliberately no 'dismiss' entry —
 *  the exit plays over whatever the last real phase was. */
const LABEL_KEY: Record<ShownPhase, string> = {
  boot: 'splash.boot',
  engine: 'splash.engine',
  ready: 'splash.ready',
};

/** How much of the voice line each phase has earned. */
const BARS = LAUNCH_PHRASE.length;
const LIT: Record<ShownPhase, number> = {
  boot: Math.round(BARS / 3),
  engine: Math.round((BARS * 2) / 3),
  ready: BARS,
};

/** How long the outgoing phase stays mounted to fade. Matches --sv-t (190ms)
 *  plus a frame of slack. */
const CROSSFADE_MS = 220;

// The theme and the language ride in on the URL (?theme=dark|light&lang=sr)
// because the splash paints before it could ask for either over the bridge, and
// a plate that flashes the wrong ground — or greets a Serbian speaker in
// English for half a second — is worse than no plate. Module scope, not an
// effect: an effect runs after the first paint. Guarded by the role because
// main.tsx imports every role's app, so this module is evaluated in the
// settings, bubble and popup windows too and must not restyle them.
const URL_LANG: UiLang = (() => {
  if (typeof document === 'undefined') return 'en';
  const q = new URLSearchParams(window.location.search);
  if (q.get('role') !== 'splash') return 'en';
  const theme = q.get('theme');
  if (theme === 'light' || theme === 'dark') {
    document.documentElement.setAttribute('data-theme', theme);
  }
  const lang = q.get('lang');
  return lang === 'sr' || lang === 'zh' ? lang : 'en';
})();

declare const __SPALEVOICE_RELEASE__: string;
/** "1.15.9", from the same define the crash reporter stamps reports with. The
 *  build reads it out of package.json, so it cannot disagree with the installer
 *  it shipped in. Empty in a harness that never defined it. */
const VERSION = typeof __SPALEVOICE_RELEASE__ === 'string'
  ? __SPALEVOICE_RELEASE__.replace(/^.*@/, '')
  : '';

function prefersReducedMotion(): boolean {
  try {
    return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  } catch {
    return false;
  }
}

export const SplashApp: React.FC = () => {
  // Armed on the first frame after mount so every animation shares one t=0.
  // Under reduced motion it starts armed: the plate has to be complete on the
  // first frame, not one rAF later.
  const [live, setLive] = useState(prefersReducedMotion);
  const [exiting, setExiting] = useState(false);
  const [phase, setPhase] = useState<ShownPhase>('boot');
  const [outgoing, setOutgoing] = useState<ShownPhase | null>(null);

  // The phase is read inside the bridge callback, which is subscribed once, so
  // it needs a ref rather than the state value it closed over.
  const phaseRef = useRef<ShownPhase>('boot');
  const outTimer = useRef<number | null>(null);

  useEffect(() => {
    const id = requestAnimationFrame(() => setLive(true));
    return () => cancelAnimationFrame(id);
  }, []);

  useEffect(() => {
    const off = window.spaleVoice?.onSplashPhase?.((next: SplashPhase) => {
      // 'dismiss' plays the exit and touches nothing else.
      if (next === 'dismiss') { setExiting(true); return; }
      // An unknown phase off the wire leaves the last honest one on screen.
      if (!Object.prototype.hasOwnProperty.call(LABEL_KEY, next) || next === phaseRef.current) return;
      setOutgoing(phaseRef.current);
      phaseRef.current = next;
      setPhase(next);
      if (outTimer.current !== null) window.clearTimeout(outTimer.current);
      outTimer.current = window.setTimeout(() => {
        outTimer.current = null;
        setOutgoing(null);
      }, CROSSFADE_MS);
    });
    return () => {
      off?.();
      if (outTimer.current !== null) {
        window.clearTimeout(outTimer.current);
        outTimer.current = null;
      }
    };
  }, []);

  const rootClass = [
    'sv-splash',
    live ? 'is-live' : '',
    phase === 'ready' ? 'is-ready' : '',
    exiting ? 'is-exit' : '',
  ].filter(Boolean).join(' ');

  return (
    <div className={rootClass}>
      <div className="sv-splash-plate">
        <div className="sv-splash-id">
          {/* The tile is drawn here rather than loaded as the icon bitmap: at
              48 CSS px a 512px PNG is resampled differently at every display
              scale, and the letter came out soft at 125% and 150%. The path is
              the icon's own letter (SpaleMark), so it is still one face. */}
          <span className="sv-splash-tile"><SpaleMark size={30} /></span>
          <span className="sv-splash-word">SpaleVoice</span>
        </div>

        <VoiceLine className="sv-splash-line-of-voice" levels={LAUNCH_PHRASE} lit={LIT[phase]} />

        <div className="sv-splash-foot">
          <div className="sv-splash-status" role="status" aria-live="polite">
            {outgoing !== null && (
              <span key={`out:${outgoing}`} className="sv-splash-line is-out">{t(URL_LANG, LABEL_KEY[outgoing])}</span>
            )}
            <span key={`in:${phase}`} className="sv-splash-line is-in">{t(URL_LANG, LABEL_KEY[phase])}</span>
          </div>
          {VERSION && <span className="sv-splash-version">{VERSION}</span>}
        </div>
      </div>
    </div>
  );
};
