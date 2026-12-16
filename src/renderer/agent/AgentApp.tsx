import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Check, Copy, X } from 'lucide-react';
import type { AgentPlate } from '../../shared/types';
import { t, type UiLang } from '../../shared/i18n';
import './agent.css';

// The theme rides in on the URL and is put on before the first paint, as in the
// transcript popup. In the component body, because main.tsx imports every
// role's app and the other windows must not be touched.
let themeApplied = false;
function applyUrlTheme(): void {
  if (themeApplied) return;
  themeApplied = true;
  const theme = new URLSearchParams(window.location.search).get('theme');
  document.documentElement.setAttribute('data-theme', theme === 'light' ? 'light' : 'dark');
  document.documentElement.style.background = 'transparent';
  document.body.style.background = 'transparent';
}

/** How long a finished state stays up. Reading takes longer than noticing. */
const STAYS_MS: Partial<Record<AgentPlate['phase'], number>> = {
  done: 14000, failed: 12000, note: 8000, stopped: 1800,
};

const WHY_CODES = [
  'time', 'app', 'client', 'brain', 'ai', 'missing', 'no-claude', 'no-app', 'blocked', 'unlisted',
  'error', 'hearing', 'nothing', 'go-none', 'go-blocked', 'go-unlisted', 'go-no',
];

/** `press button "Send"` in the person's language. What the button says stays
 *  as the app says it; a step in a form not known here stays as it is. */
export function stepInWords(lang: UiLang, what: string): string {
  let m = /^press \w+(?: \w+)? "([\s\S]*)"$/.exec(what);
  if (m) return t(lang, 'agent.step.press', { name: m[1] });
  m = /^type "([\s\S]*)" in [\w ]+ "([\s\S]*)"$/.exec(what);
  if (m) return t(lang, 'agent.step.typein', { text: m[1], name: m[2] });
  m = /^type "([\s\S]*)"$/.exec(what);
  if (m) return t(lang, 'agent.step.type', { text: m[1] });
  m = /^go to "([\s\S]*)"$/.exec(what);
  if (m) return t(lang, 'agent.step.go', { name: m[1] });
  m = /^press ([\w+]+)$/.exec(what);
  if (m) return t(lang, 'agent.step.key', { key: m[1] });
  return what;
}

/** The ring that runs out, with the seconds in it. When it has run out the
 *  answer is no. */
const Countdown: React.FC<{ seconds: number; onOver: () => void }> = ({ seconds, onOver }) => {
  const [left, setLeft] = useState(seconds);
  const over = useRef(onOver);
  over.current = onOver;
  useEffect(() => {
    const end = Date.now() + seconds * 1000;
    const timer = setInterval(() => {
      const now = Math.max(0, (end - Date.now()) / 1000);
      setLeft(now);
      if (now === 0) { clearInterval(timer); over.current(); }
    }, 200);
    return () => clearInterval(timer);
  }, [seconds]);
  const around = 2 * Math.PI * 9.9;
  return (
    <span className="ag-ring">
      <svg viewBox="0 0 22 22" aria-hidden="true">
        <circle cx="11" cy="11" r="9.9" className="ag-ring-bed" />
        <circle cx="11" cy="11" r="9.9" className="ag-ring-left" strokeDasharray={around} strokeDashoffset={around * (1 - left / seconds)} />
      </svg>
      <span>{Math.ceil(left)}</span>
    </span>
  );
};

/**
 * AI control's pill, at the top middle of the screen: the one Freefall's Mac app
 * shows, with its measures (a capsule with the state's dot, one word and a round
 * stop button; a ring that runs out and two answers when it asks), and under it
 * a bubble with what was understood and then the reply.
 *
 * The window around it is bigger than what is drawn and never the active one.
 * The host cuts it to the rectangles reported here, so that the rest of the top
 * of the screen still belongs to whatever is there.
 */
export const AgentApp: React.FC = () => {
  applyUrlTheme();
  const [lang, setLang] = useState<UiLang>('en');
  const [p, setP] = useState<AgentPlate | null>(null);
  const [copied, setCopied] = useState(false);
  const hover = useRef(false);
  const dot = useRef<HTMLSpanElement>(null);
  const pill = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const bubble = useRef<HTMLDivElement>(null);

  useEffect(() => {
    document.body.style.overflow = 'hidden';
    const off = window.spaleVoice?.onAgentState?.((next) => { setCopied(false); setP(next); });
    // The voice, as a halo round the dot. Written straight to the element: it
    // comes twenty times a second and nothing else depends on it.
    const offLevel = window.spaleVoice?.onAgentLevel?.((v) => {
      dot.current?.style.setProperty('--level', String(Math.min(1, Math.max(0, v))));
    });
    void window.spaleVoice?.getSettings?.().then((s) => s && setLang(s.uiLanguage)).catch(() => { /* English */ });
    void window.spaleVoice?.agentState?.().then((now) => setP((was) => was ?? now)).catch(() => { /* the event follows */ });
    return () => { off?.(); offLevel?.(); };
  }, []);

  const phase = p?.phase ?? '';
  const shown = !!p && phase !== '' && phase !== 'starting';

  // A finished state leaves by itself, but not while somebody is reading it.
  useEffect(() => {
    const ms = p && STAYS_MS[p.phase];
    if (!ms) return undefined;
    let left = ms;
    const timer = setInterval(() => {
      if (hover.current) return;
      left -= 200;
      if (left <= 0) { clearInterval(timer); window.spaleVoice?.agentDismiss?.(); }
    }, 200);
    return () => clearInterval(timer);
  }, [p]);

  // The capsule springs from one width to the next; the width it has to get to
  // is that of its content, which is laid out at its natural size inside it.
  useLayoutEffect(() => {
    const box = inner.current;
    if (!box || !pill.current) return undefined;
    const fit = () => { pill.current!.style.width = `${Math.ceil(box.getBoundingClientRect().width)}px`; };
    fit();
    const seen = new ResizeObserver(fit);
    seen.observe(box);
    return () => seen.disconnect();
  }, [shown]);

  // What is clickable. Reported again once the spring has come to rest.
  useLayoutEffect(() => {
    const report = () => {
      const rects = [pill.current, bubble.current].filter((x): x is HTMLDivElement => !!x).map((x) => {
        const r = x.getBoundingClientRect();
        return [r.left, r.top, r.width, r.height];
      });
      window.spaleVoice?.agentArea?.(shown ? rects : []);
    };
    // Generous while it moves: everything the capsule could pass through.
    window.spaleVoice?.agentArea?.(shown ? [[0, 0, window.innerWidth, window.innerHeight]] : []);
    const timer = setTimeout(report, 650);
    return () => clearTimeout(timer);
  }, [p, lang, shown]);

  if (!p) return null;

  const q = phase === 'question' ? p.question : null;
  const answer = (yes: boolean) => q && window.spaleVoice?.agentAnswer?.(q.id, yes);
  const why = p.why ?? '';
  const running = phase === 'listening' || phase === 'thinking' || phase === 'working';
  const under = phase === 'thinking' || phase === 'working' ? p.heard
    : phase === 'done' ? p.text
    : phase === 'failed' || phase === 'note' ? (WHY_CODES.includes(why) ? t(lang, `agent.why.${why}`, { app: p.app }) : why || t(lang, 'agent.why.error'))
    : '';

  return (
    <div
      className={`ag-stage${shown ? ' in' : ''}`}
      onMouseEnter={() => { hover.current = true; }}
      onMouseLeave={() => { hover.current = false; }}
    >
      <div className={`ag-pill ag-${phase}`} ref={pill} role="status">
        <div className="ag-inner" ref={inner}>
          {q ? (
            <div className="ag-row ag-ask" key={q.id}>
              {/* A little shorter than the AI's side waits, so that an Allow
                  pressed in the last second is never one that came too late. */}
              <Countdown seconds={Math.max(5, q.seconds - 5)} onOver={() => answer(false)} />
              <span className="ag-word ag-step">{stepInWords(lang, q.what)}</span>
              <i className="ag-line" />
              <button type="button" className="ag-text ag-no" onClick={() => answer(false)}>{t(lang, 'agent.plate.no')}</button>
              <button type="button" className="ag-text ag-yes" onClick={() => answer(true)}>{t(lang, 'agent.plate.yes')}</button>
            </div>
          ) : shown && (
            <div className="ag-row" key={phase}>
              <span className="ag-dot" ref={dot} />
              <span className="ag-word" data-word={t(lang, `agent.word.${phase}`)}>{t(lang, `agent.word.${phase}`)}</span>
              {phase === 'done' && p.text && (
                <button
                  type="button"
                  className="ag-round"
                  title={t(lang, copied ? 'agent.plate.copied' : 'agent.plate.copy')}
                  aria-label={t(lang, copied ? 'agent.plate.copied' : 'agent.plate.copy')}
                  onClick={() => { window.spaleVoice?.popupCopy?.(p.text); setCopied(true); }}
                >{copied ? <Check size={11} strokeWidth={2.6} /> : <Copy size={10} strokeWidth={2.4} />}</button>
              )}
              {running ? (
                <button type="button" className="ag-round" title={t(lang, 'agent.plate.stop')} aria-label={t(lang, 'agent.plate.stop')} onClick={() => window.spaleVoice?.agentStop?.()}><i className="ag-square" /></button>
              ) : (
                <button type="button" className="ag-round" title={t(lang, 'agent.plate.close')} aria-label={t(lang, 'agent.plate.close')} onClick={() => window.spaleVoice?.agentDismiss?.()}><X size={11} strokeWidth={2.6} /></button>
              )}
            </div>
          )}
        </div>
      </div>
      {under && <div className={`ag-bubble ag-${phase}`} key={under} ref={bubble}>{under}</div>}
    </div>
  );
};
