import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Check, Copy, Mic, MicOff, X } from 'lucide-react';
import type { AgentPlate } from '../../shared/types';
import { t, type UiLang } from '../../shared/i18n';
import { prettyAccelerator } from '../../shared/hotkeys';
import { SpaleMark } from '../components/SpaleMark';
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

/** How long a finished state stays up: two lines are read in that time. In a
 *  conversation it is the reply that leaves, and the pill stays. */
const STAYS_MS: Partial<Record<AgentPlate['phase'], number>> = {
  done: 5000, failed: 6000, note: 6000, stopped: 1800,
};
/** After the mouse last moved over it. One that only rests where the pill came
 *  up is not somebody reading, and must not keep it there. */
const READING_MS = 2500;

/** A step Freefall did not let the AI take, said as what it is. In its own words
 *  a step that looks like a sign-in read as if the AI were not signed in. */
const limit = (lang: UiLang, why: string) =>
  (why.startsWith("the user's limits: ") ? t(lang, `agent.why.limit.${why.includes('sign-in') ? 'secret' : 'yours'}`) : '');

/** What is being said is known by its last words. */
const tail = (said: string) => (said.length > 90 ? `…${said.slice(said.indexOf(' ', said.length - 84))}` : said);

const WHY_CODES = [
  'time', 'app', 'client', 'brain', 'ai', 'missing', 'no-claude', 'no-app', 'blocked', 'unlisted',
  'error', 'hearing', 'nothing', 'go-none', 'go-blocked', 'go-unlisted', 'go-no',
  'no-key', 'no-ai', 'keep-no', 'keep-none', 'keep-full',
];

/** A question about its memory: which, and the note it is about. The whole note
 *  is read before it is answered, so it goes where there is room for it. */
function noteIn(what: string): { act: string; note: string } | null {
  const m = /^(remember|forget) "([\s\S]*)"$/.exec(what);
  return m && { act: m[1], note: m[2] };
}

/** `press button "Send"` in the person's language. What the button says stays
 *  as the app says it; a step in a form not known here stays as it is. */
export function stepInWords(lang: UiLang, what: string): string {
  const about = noteIn(what);
  if (about) return t(lang, `agent.step.${about.act}`);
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
 * shows (a capsule with one word and round buttons; a ring that runs out and two
 * answers when it asks), with SpaleVoice's own letter where that has a dot, and
 * under it a bubble with what was understood and then the reply.
 *
 * The letter is the light: it burns while somebody is being listened to, and is
 * plain while the microphone waits for a voice.
 *
 * The window around it is bigger than what is drawn and never the active one.
 * The host cuts it to the rectangles reported here, so that the rest of the top
 * of the screen still belongs to whatever is there.
 */
export const AgentApp: React.FC = () => {
  applyUrlTheme();
  const [lang, setLang] = useState<UiLang>('en');
  const [keys, setKeys] = useState({ mute: '', stop: '' });
  const [now, setNow] = useState<AgentPlate | null>(null);
  // These three name a finished request by its number: copied, seen to have
  // ended, and read.
  const [copied, setCopied] = useState(-1);
  const [noticed, setNoticed] = useState(-1);
  const [read, setRead] = useState(-1);
  const moved = useRef(0);
  const [whole, setWhole] = useState(-1); // the reply that is shown to its end
  const mark = useRef<HTMLSpanElement>(null);
  const pill = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const bubble = useRef<HTMLDivElement>(null);

  useEffect(() => {
    document.body.style.overflow = 'hidden';
    const off = window.spaleVoice?.onAgentState?.(setNow);
    // The voice, as a halo behind the letter. Written straight to the element:
    // it comes twenty times a second and nothing else depends on it.
    const offLevel = window.spaleVoice?.onAgentLevel?.((v) => {
      mark.current?.style.setProperty('--level', String(Math.min(1, Math.max(0, v))));
    });
    void window.spaleVoice?.getSettings?.().then((s) => {
      if (!s) return;
      setLang(s.uiLanguage);
      const first = (list?: string[]) => (list?.[0] ? ` (${prettyAccelerator(list[0])})` : '');
      setKeys({ mute: first(s.hotkeyAgentMute), stop: first(s.hotkeyAgentStop) });
    }).catch(() => { /* English, and no keys in the hints */ });
    void window.spaleVoice?.agentState?.().then((p) => setNow((was) => was ?? p)).catch(() => { /* the event follows */ });
    return () => { off?.(); offLevel?.(); };
  }, []);

  const shown = !!now && now.phase !== '' && now.phase !== 'starting';
  // While it fades away it still shows what it did.
  const last = useRef<AgentPlate | null>(null);
  if (shown) last.current = now;
  const p = last.current;
  const phase = p?.phase ?? '';
  const talking = phase === 'listening' && !!p?.talk;

  // How the last request ended, as long as that is what there is to say.
  const over = (talking ? p?.after : phase) as keyof typeof STAYS_MS;
  const ends = p?.ends ?? 0;
  useEffect(() => {
    const ms = shown ? STAYS_MS[over] : undefined;
    if (!ms) return undefined;
    // "Done" for a moment, and then that it listens again.
    const seen = setTimeout(() => setNoticed(ends), 1600);
    let left = ms;
    const timer = setInterval(() => {
      if (Date.now() - moved.current < READING_MS) return;
      left -= 200;
      if (left > 0) return;
      clearInterval(timer);
      if (talking) setRead(ends); else window.spaleVoice?.agentDismiss?.();
    }, 200);
    return () => { clearTimeout(seen); clearInterval(timer); };
  }, [shown, over, ends, talking]);

  const q = phase === 'question' && p ? p.question : null;
  const busy = phase === 'thinking' || phase === 'working';
  const fresh = !!over && ends !== read;
  const live = !!p?.mic && !p.muted && (p.speaking || (!p.talk && phase === 'listening'));
  const word = !p ? '' : phase !== 'listening' ? phase
    : p.muted ? 'muted'
    : live ? 'listening'
    : fresh && (over !== 'done' || ends !== noticed) ? over
    : 'ready';

  const why = p?.why ?? '';
  const ending = over === 'done' ? p?.text
    : over === 'failed' || over === 'note' ? (WHY_CODES.includes(why) ? t(lang, `agent.why.${why}`, { app: p?.app ?? '' }) : limit(lang, why) || why || t(lang, 'agent.why.error'))
    : '';
  const heard = busy || phase === 'listening' ? p?.heard : '';
  const said = {
    heard: tail(heard || ''),
    next: q ? (q.say ? t(lang, q.always ? 'agent.plate.say.always' : 'agent.plate.say', { yes: q.say[0], no: q.say[1], always: q.say[2] ?? '' }) : '')
      : busy && p?.next ? t(lang, 'agent.plate.next', { text: tail(p.next) }) : '',
    reply: q ? noteIn(q.what)?.note ?? '' : !heard && fresh && !busy ? ending || '' : '',
  };
  const under = !!(said.heard || said.next || said.reply);
  // The bubble also fades with its words still in it.
  const kept = useRef(said);
  if (under) kept.current = said;
  const [gone, setGone] = useState(true);
  useEffect(() => {
    if (under) { setGone(false); return undefined; }
    const timer = setTimeout(() => setGone(true), 180);
    return () => clearTimeout(timer);
  }, [under]);

  const buttons = (fresh && over === 'done' && p?.text ? 1 : 0) + (p?.mic ? 1 : 0) + 1;

  // The capsule springs from one width to the next. Where it has to get to is
  // the width its content is laid out at: not the one it is drawn at, which is
  // smaller while the pill arrives and once cut the last button off. An even
  // number, so that the middle of the window is the middle of the pill and
  // nothing in it lands between two pixels.
  //
  // And what is clickable: while something moves, both where it was and where
  // it will be.
  const area = useRef<{ said: string; rects: number[][]; timer?: ReturnType<typeof setTimeout> }>({ said: '', rects: [] });
  const place = () => {
    const box = inner.current;
    if (!box || !pill.current) return;
    const natural = Math.ceil(parseFloat(getComputedStyle(box).width) - 0.01);
    const width = natural + (natural % 2);
    pill.current.style.width = `${width}px`;
    const rects = !shown ? [] : [[(window.innerWidth - width) / 2, pill.current.offsetTop, width, q ? 40 : 32]];
    const b = bubble.current;
    if (shown && b && under) rects.push([b.offsetLeft, b.offsetTop, b.offsetWidth, b.offsetHeight]);
    const next = JSON.stringify(rects);
    const a = area.current;
    if (next === a.said) return;
    a.said = next;
    clearTimeout(a.timer);
    const wider = [...a.rects, ...rects].map(([x, y, w, h]) => [x - 10, y, w + 20, h + 8]);
    if (wider.length) window.spaleVoice?.agentArea?.(wider);
    a.rects = rects;
    a.timer = setTimeout(() => window.spaleVoice?.agentArea?.(rects), shown ? 650 : 220);
  };
  const placing = useRef(place);
  placing.current = place;
  useLayoutEffect(() => { place(); });
  useLayoutEffect(() => {
    if (!inner.current) return undefined;
    const seen = new ResizeObserver(() => placing.current()); // a font that came late
    seen.observe(inner.current);
    return () => seen.disconnect();
  }, [!p]);

  if (!p) return null;

  const answer = (yes: boolean, always = false) => q && window.spaleVoice?.agentAnswer?.(q.id, yes, always);
  const round = (label: string, act: () => void, icon: React.ReactNode, key: string, more = '') => (
    <button key={key} type="button" className={`ag-round${more}`} title={label} aria-label={label} onClick={act}>{icon}</button>
  );
  const bubbleText = under ? said : kept.current;

  return (
    <div
      className={`ag-stage${shown ? ' in' : ''}`}
      onMouseMove={(e) => { if (e.movementX || e.movementY) moved.current = Date.now(); }}
    >
      <div className={`ag-pill ag-${word}${q ? ' ag-question' : ''}${live ? ' ag-live' : ''}`} ref={pill} role="status">
        <div className="ag-inner" ref={inner}>
          {q ? (
            <div className="ag-row ag-ask" key={q.id}>
              {/* A little shorter than the AI's side waits, so that an Allow
                  pressed in the last second is never one that came too late. */}
              <Countdown seconds={Math.max(5, q.seconds - 5)} onOver={() => answer(false)} />
              <span className="ag-word ag-step">{stepInWords(lang, q.what)}</span>
              <i className="ag-line" />
              <button type="button" className="ag-text ag-no" onClick={() => answer(false)}>{t(lang, 'agent.plate.no')}</button>
              {q.always && <button type="button" className="ag-text ag-always" onClick={() => answer(true, true)}>{t(lang, 'agent.always')}</button>}
              <button type="button" className="ag-text ag-yes" onClick={() => answer(true)}>{t(lang, 'agent.plate.yes')}</button>
            </div>
          ) : (
            <div className="ag-row" key="state">
              <span className="ag-mark" ref={mark}><SpaleMark size={20} /></span>
              <span className="ag-word" key={word} data-word={t(lang, `agent.word.${word}`)}>{t(lang, `agent.word.${word}`)}</span>
              {/* The buttons hang on the right edge of the capsule and move with
                  it; this keeps their place. */}
              <i style={{ width: buttons * 22 + (buttons - 1) * 4 }} />
            </div>
          )}
        </div>
        {!q && (
          <div className="ag-ends">
            {fresh && over === 'done' && p.text && round(
              t(lang, copied === ends ? 'agent.plate.copied' : 'agent.plate.copy'),
              () => { window.spaleVoice?.popupCopy?.(p.text); setCopied(ends); },
              copied === ends ? <Check size={12} strokeWidth={2.5} /> : <Copy size={11} strokeWidth={2.4} />,
              'copy',
            )}
            {p.mic && round(
              t(lang, p.muted ? 'agent.plate.unmute' : 'agent.plate.mute') + keys.mute,
              () => window.spaleVoice?.agentMute?.(),
              p.muted ? <MicOff size={12} strokeWidth={2.4} /> : <Mic size={12} strokeWidth={2.4} />,
              'mic',
              p.muted ? ' ag-off' : '',
            )}
            {busy || (phase === 'listening' && !p.talk)
              ? round(t(lang, 'agent.plate.stop') + keys.stop, () => window.spaleVoice?.agentStop?.(), <i className="ag-square" />, 'end')
              : phase === 'listening'
                ? round(t(lang, 'agent.plate.end') + keys.stop, () => window.spaleVoice?.agentStop?.(), <X size={12} strokeWidth={2.5} />, 'end')
                : round(t(lang, 'agent.plate.close'), () => window.spaleVoice?.agentDismiss?.(), <X size={12} strokeWidth={2.5} />, 'end')}
          </div>
        )}
      </div>
      {(under || !gone) && (
        <div
          className={`ag-bubble${bubbleText.reply ? '' : ' ag-quiet'}${under ? '' : ' out'}`}
          key={q ? q.id : bubbleText.reply ? `r${ends}` : 'heard'}
          ref={bubble}
          onMouseMove={(e) => { if (!q && (e.movementX || e.movementY)) setWhole(ends); }}
        >
          {/* A note that is asked about is read before it is answered, so all of it is there. */}
          <div className={q || whole === ends ? '' : 'ag-short'}>{bubbleText.reply || bubbleText.heard}</div>
          {bubbleText.next && <div className={bubbleText.reply || bubbleText.heard ? `ag-next${q ? ' ag-say' : ''}` : ''}>{bubbleText.next}</div>}
        </div>
      )}
    </div>
  );
};
