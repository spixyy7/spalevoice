import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Lock, Search, X } from 'lucide-react';
import { t, type UiLang } from '../../shared/i18n';
import {
  AUTO, codesOf, effectiveLang, englishLangName, foldForSearch, isKnownLang, langEndonym, langName,
  supportFor, uiLocale,
} from '../../shared/languages';

// ─── The dictation language ──────────────────────────────────────────────────
// It was a segmented control of four: Auto, Serbian, English, Chinese — the
// same four whatever the model, so Parakeet was offered Serbian it cannot hear
// and Whisper was kept from ninety-six languages it can.
//
// Now the list is the selected model's own. A language the model does not hear
// is not in it; a model that cannot work the language out for itself has no
// Auto; a model with one language shows that one, locked. The list scrolls
// inside its own box — its scrollbar is drawn in the box, beside the rows, not
// at the edge of the window — and a search field at the top finds a language
// by its name here, by its own name (Deutsch, 日本語) or by its code.
//
// Motion, all of it finite: the rows arrive in a short cascade, the pill that
// marks the choice glides to a new one instead of jumping, the tick draws
// itself, the edges of the list fade only while there is more beyond them,
// and the scrollbar brightens while it is being used.
//
// Legibility over decoration (1.15.30): every row is one line of full-ink
// text at 28px, the language's own name beside it in the readable dim ink,
// no code badges, and the chosen row is a soft tint with a tick rather than a
// solid white block — the text on it is never inverted, so it is never
// hard to read while the pill is moving.

/** First in the list, in this order, when the model hears them: the three
 *  languages SpaleVoice was made for. */
const COMMON = ['sr', 'en', 'zh'];

/** How many rows the arrival cascade staggers before the rest come at once. */
const STAGGER_ROWS = 10;

interface Item { code: string; name: string; endonym: string; hay: string }
type Entry = { kind: 'option'; code: string; item: Item | null } | { kind: 'group'; id: string; label: string };

export const LanguagePicker: React.FC<{
  lang: UiLang;
  /** What is saved — may be a language the selected model does not hear. */
  value: string;
  model: string;
  serverModel: string;
  /** The model's name as the rest of the window writes it. */
  modelLabel: string;
  onChange: (code: string) => void;
}> = ({ lang, value, model, serverModel, modelLabel, onChange }) => {
  const support = useMemo(() => supportFor(model, serverModel), [model, serverModel]);
  const codes = useMemo(() => codesOf(support.set), [support.set]);
  const current = effectiveLang(model, serverModel, value);
  const locale = uiLocale(lang);
  const single = codes.length === 1 && !support.auto;

  const items = useMemo<Item[]>(() => {
    const coll = new Intl.Collator(locale, { sensitivity: 'base' });
    return codes
      .map((code) => {
        const name = langName(lang, code);
        const own = langEndonym(code);
        return {
          code,
          name,
          endonym: own && own.toLowerCase() !== name.toLowerCase() ? own : '',
          hay: foldForSearch([name, own, englishLangName(code), code].join(' ')),
        };
      })
      .sort((a, b) => coll.compare(a.name, b.name));
  }, [codes, lang, locale]);

  const [query, setQuery] = useState('');
  const q = foldForSearch(query.trim());
  const autoLabel = t(lang, 'settings.dictation.auto');

  const entries = useMemo<Entry[]>(() => {
    const opt = (i: Item): Entry => ({ kind: 'option', code: i.code, item: i });
    if (q) {
      const starts = (i: Item) => i.hay.split(' ').some((w) => w.startsWith(q));
      const hits = items.filter((i) => i.hay.includes(q));
      // Names that START with what was typed first; the sort is stable, so
      // each half stays in alphabetical order.
      hits.sort((a, b) => Number(!starts(a)) - Number(!starts(b)));
      const autoHit = support.auto && foldForSearch(`${autoLabel} auto detect`).includes(q);
      return [...(autoHit ? [{ kind: 'option', code: AUTO, item: null } as Entry] : []), ...hits.map(opt)];
    }
    const out: Entry[] = [];
    if (support.auto) out.push({ kind: 'option', code: AUTO, item: null });
    const common = COMMON.map((c) => items.find((i) => i.code === c)).filter((i): i is Item => !!i);
    if (common.length > 0 && items.length > common.length) {
      out.push({ kind: 'group', id: 'common', label: t(lang, 'settings.dictation.group.common') });
      common.forEach((i) => out.push(opt(i)));
      out.push({ kind: 'group', id: 'all', label: t(lang, 'settings.dictation.group.all') });
      items.filter((i) => !COMMON.includes(i.code)).forEach((i) => out.push(opt(i)));
    } else {
      items.forEach((i) => out.push(opt(i)));
    }
    return out;
  }, [q, items, support.auto, autoLabel, lang]);

  const options = useMemo(() => entries.flatMap((e) => (e.kind === 'option' ? [e.code] : [])), [entries]);

  // ── Keyboard: the field keeps focus, arrows move a highlight through the list.
  const [kb, setKb] = useState<string | null>(null);
  useEffect(() => { setKb(q ? options[0] ?? null : null); }, [q, options]);

  const listId = useMemo(() => `sv-lp-${Math.random().toString(36).slice(2, 8)}`, []);
  const optId = (code: string) => `${listId}-${code}`;

  // ── Geometry: rows, the gliding pill, the box's own scrollbar.
  const viewRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const railRef = useRef<HTMLDivElement>(null);
  const thumbRef = useRef<HTMLDivElement>(null);
  const rows = useRef(new Map<string, HTMLDivElement>());
  const [glide, setGlide] = useState<{ y: number; h: number; on: boolean; instant: boolean }>({ y: 0, h: 0, on: false, instant: true });
  const placed = useRef(false);
  const [drawn, setDrawn] = useState<string | null>(null);

  const syncBar = useCallback(() => {
    const sc = scrollRef.current;
    const rail = railRef.current;
    const th = thumbRef.current;
    const view = viewRef.current;
    if (!sc || !rail || !th || !view) return;
    const { scrollTop, scrollHeight, clientHeight } = sc;
    const max = Math.max(0, scrollHeight - clientHeight);
    view.dataset.scrollable = max > 1 ? '1' : '0';
    view.dataset.top = scrollTop > 2 ? '1' : '0';
    view.dataset.bottom = scrollTop < max - 2 ? '1' : '0';
    const track = rail.clientHeight;
    const h = Math.max(26, max > 0 ? (track * clientHeight) / scrollHeight : track);
    const y = max > 0 ? (scrollTop / max) * (track - h) : 0;
    th.style.height = `${h}px`;
    th.style.transform = `translateY(${y}px)`;
  }, []);

  // The bar shows itself while the list moves and goes again a moment after.
  const idle = useRef<number | undefined>(undefined);
  const onScroll = useCallback(() => {
    syncBar();
    const view = viewRef.current;
    if (!view) return;
    view.classList.add('moving');
    window.clearTimeout(idle.current);
    idle.current = window.setTimeout(() => view.classList.remove('moving'), 900);
  }, [syncBar]);
  useEffect(() => () => window.clearTimeout(idle.current), []);

  useEffect(() => {
    const sc = scrollRef.current;
    if (!sc || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => syncBar());
    ro.observe(sc);
    if (sc.firstElementChild) ro.observe(sc.firstElementChild);
    return () => ro.disconnect();
  }, [syncBar, single]);

  // The pill sits under the chosen row. It is placed without motion the first
  // time — gliding in from the top of the list on open would be motion that
  // means nothing — and glides on every change after that.
  useLayoutEffect(() => {
    const el = rows.current.get(current);
    if (!el) { setGlide((g) => ({ ...g, on: false })); return; }
    const first = !placed.current;
    placed.current = true;
    setGlide({ y: el.offsetTop, h: el.offsetHeight, on: true, instant: first });
    syncBar();
  }, [current, entries, syncBar]);

  // Open on the chosen language: centred in the box, without a scroll the
  // first time, with one when a different model brings a different list.
  const lastSet = useRef<string | null>(null);
  useLayoutEffect(() => {
    const sc = scrollRef.current;
    if (!sc) return;
    if (lastSet.current === support.set) return;
    const smooth = lastSet.current !== null;
    lastSet.current = support.set;
    const el = rows.current.get(current);
    const top = el ? Math.max(0, el.offsetTop - (sc.clientHeight - el.offsetHeight) / 2) : 0;
    sc.scrollTo({ top, behavior: smooth ? 'smooth' : 'auto' });
    syncBar();
  }, [support.set, current, syncBar]);

  /** Keep a row inside the box, moving the box as little as possible. */
  const reveal = (code: string) => {
    const sc = scrollRef.current;
    const el = rows.current.get(code);
    if (!sc || !el) return;
    const pad = 28;
    if (el.offsetTop < sc.scrollTop + pad) sc.scrollTop = el.offsetTop - pad;
    else if (el.offsetTop + el.offsetHeight > sc.scrollTop + sc.clientHeight - pad) {
      sc.scrollTop = el.offsetTop + el.offsetHeight - sc.clientHeight + pad;
    }
  };

  const choose = (code: string) => {
    if (code !== current) setDrawn(code);
    onChange(code);
  };

  const onKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Escape') {
      if (query) { e.preventDefault(); e.stopPropagation(); setQuery(''); }
      return;
    }
    if (!options.length) return;
    const at = kb ? options.indexOf(kb) : options.indexOf(current);
    let next: number | null = null;
    if (e.key === 'ArrowDown') next = Math.min(options.length - 1, at + 1);
    else if (e.key === 'ArrowUp') next = Math.max(0, at - 1);
    else if (e.key === 'PageDown') next = Math.min(options.length - 1, at + 7);
    else if (e.key === 'PageUp') next = Math.max(0, at - 7);
    else if (e.key === 'Enter') {
      const pick = kb ?? (q ? options[0] : null);
      if (pick) { e.preventDefault(); choose(pick); }
      return;
    }
    if (next !== null) {
      e.preventDefault();
      const code = options[next];
      setKb(code);
      reveal(code);
    }
  };

  // ── The scrollbar's own hands: drag the thumb, or page by clicking the rail.
  const drag = useRef<{ y: number; top: number } | null>(null);
  const onThumbDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const sc = scrollRef.current;
    if (!sc) return;
    e.preventDefault();
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { y: e.clientY, top: sc.scrollTop };
    viewRef.current?.classList.add('dragging');
  };
  const onThumbMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const sc = scrollRef.current;
    const rail = railRef.current;
    const th = thumbRef.current;
    if (!drag.current || !sc || !rail || !th) return;
    const max = sc.scrollHeight - sc.clientHeight;
    const travel = rail.clientHeight - th.offsetHeight;
    if (travel <= 0) return;
    sc.scrollTop = drag.current.top + ((e.clientY - drag.current.y) * max) / travel;
  };
  const onThumbUp = (e: React.PointerEvent<HTMLDivElement>) => {
    drag.current = null;
    try { e.currentTarget.releasePointerCapture(e.pointerId); } catch { /* already released */ }
    viewRef.current?.classList.remove('dragging');
  };
  const onRailDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const sc = scrollRef.current;
    const th = thumbRef.current;
    if (!sc || !th || e.target === th) return;
    const above = e.clientY < th.getBoundingClientRect().top;
    sc.scrollBy({ top: (above ? -1 : 1) * sc.clientHeight * 0.85, behavior: 'smooth' });
  };

  // ── What the model is, in a word or two, for the chip in the corner.
  const count = support.auto || codes.length > 1
    ? t(lang, 'models.langs.many', { n: codes.length })
    : t(lang, 'models.langs.one', { language: langName(lang, codes[0], true) });

  const dropped = value !== AUTO && isKnownLang(value) && value !== current ? value : null;
  const currentName = current === AUTO ? autoLabel : langName(lang, current, true);
  const note = dropped
    ? t(lang, 'settings.dictation.dropped', { model: modelLabel, language: langName(lang, dropped, true), used: currentName })
    : single
      ? t(lang, 'settings.dictation.single', { model: modelLabel, language: langName(lang, codes[0], true) })
      : !support.auto
        ? t(lang, 'settings.dictation.fixed', { model: modelLabel })
        : null;

  // Replays the arrival cascade when the list itself changes — another model,
  // another search — and not on a choice, which only moves the pill.
  const cascade = `${support.set}|${q}`;

  if (single) {
    const code = codes[0];
    const own = langEndonym(code);
    return (
      <div className="sv-lp single">
        <div className="sv-lp-box">
        <div className="sv-lp-head">
          <span className="sv-lp-title">{t(lang, 'settings.dictation.list')}</span>
          <span className="sv-lp-chip" title={modelLabel}><span className="sv-lp-chip-model">{modelLabel}</span> · {count}</span>
        </div>
        <div className="sv-lp-lone" role="listbox" aria-label={t(lang, 'settings.dictation.list')}>
          <div className="sv-lp-row on fixed" role="option" aria-selected="true">
            <span className="sv-lp-text">
              <span className="sv-lp-name">{langName(lang, code)}</span>
              <span className="sv-lp-endo">{own && own !== langName(lang, code) ? own : t(lang, 'settings.dictation.single.sub')}</span>
            </span>
            <Lock size={13} className="sv-lp-lock" aria-hidden="true" />
          </div>
        </div>
        </div>
        {note && <p className="sv-lp-note" key={note}>{note}</p>}
      </div>
    );
  }

  return (
    <div className="sv-lp">
      <div className="sv-lp-box">
      <div className="sv-lp-head">
        <label className="sv-lp-search">
          <Search size={13} aria-hidden="true" className="sv-lp-search-icon" />
          <input
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-controls={listId}
            aria-activedescendant={kb ? optId(kb) : undefined}
            aria-label={t(lang, 'settings.dictation.search', { n: codes.length })}
            placeholder={t(lang, 'settings.dictation.search', { n: codes.length })}
            spellCheck={false}
            autoComplete="off"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={onKey}
          />
          {query && (
            <button type="button" className="sv-lp-clear" aria-label={t(lang, 'settings.search.clear')} onClick={() => setQuery('')}>
              <X size={12} />
            </button>
          )}
        </label>
        <span className="sv-lp-chip" title={modelLabel} key={support.set}>
          <span className="sv-lp-chip-model">{modelLabel}</span> · {count}
        </span>
      </div>

      <div className="sv-lp-view" ref={viewRef} data-scrollable="0" data-top="0" data-bottom="0">
        <div className="sv-lp-scroll" ref={scrollRef} onScroll={onScroll}>
          <div
            className="sv-lp-list"
            id={listId}
            role="listbox"
            aria-label={t(lang, 'settings.dictation.list')}
            onPointerMove={() => { if (kb && !q) setKb(null); }}
          >
            <div
              className={`sv-lp-glide${glide.on ? ' on' : ''}${glide.instant ? ' instant' : ''}`}
              style={{ transform: `translateY(${glide.y}px)`, height: glide.h }}
              aria-hidden="true"
            />
            <React.Fragment key={cascade}>
              {entries.map((e, idx) => {
                const style = { '--i': Math.min(idx, STAGGER_ROWS) } as React.CSSProperties;
                if (e.kind === 'group') {
                  return <div key={`g-${e.id}`} className="sv-lp-group" style={style} role="presentation">{e.label}</div>;
                }
                const on = e.code === current;
                const isAuto = e.code === AUTO;
                return (
                  <div
                    key={e.code}
                    id={optId(e.code)}
                    ref={(el) => { if (el) rows.current.set(e.code, el); else rows.current.delete(e.code); }}
                    role="option"
                    aria-selected={on}
                    className={`sv-lp-row${on ? ' on' : ''}${kb === e.code ? ' kb' : ''}${isAuto ? ' auto' : ''}${drawn === e.code ? ' drawn' : ''}`}
                    style={style}
                    onClick={() => choose(e.code)}
                  >
                    <span className="sv-lp-text">
                      <span className="sv-lp-name">{isAuto ? autoLabel : e.item?.name}</span>
                      <span className="sv-lp-endo">{isAuto ? t(lang, 'settings.dictation.auto.sub') : e.item?.endonym}</span>
                    </span>
                    <span className="sv-lp-tick" aria-hidden="true">
                      <svg width="14" height="14" viewBox="0 0 14 14"><path d="M2.6 7.4 L5.6 10.2 L11.4 3.8" /></svg>
                    </span>
                  </div>
                );
              })}
            </React.Fragment>
            {options.length === 0 && (
              <div className="sv-lp-empty" key={`none-${q}`}>
                {t(lang, 'settings.dictation.none', { q: query.trim() })}
              </div>
            )}
          </div>
        </div>
        {/* The box's own scrollbar, inside the box. */}
        <div className="sv-lp-rail" ref={railRef} onPointerDown={onRailDown} aria-hidden="true">
          <div
            className="sv-lp-thumb"
            ref={thumbRef}
            onPointerDown={onThumbDown}
            onPointerMove={onThumbMove}
            onPointerUp={onThumbUp}
            onPointerCancel={onThumbUp}
          />
        </div>
      </div>
      </div>
      {note && <p className="sv-lp-note" key={note}>{note}</p>}
    </div>
  );
};
