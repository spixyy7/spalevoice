import React, { useEffect, useRef, useState } from 'react';
import { Plus, X } from 'lucide-react';
import { ARROW_OWN, ARROW_PRESETS, ARROW_SHAPE, arrowPaint } from '../../shared/arrow';
import { t, type UiLang } from '../../shared/i18n';

// The colour of AI control's arrow. Every choice IS the arrow, small, in that
// colour: a round swatch would not show that a light one gets a dark edge.

const Arrow: React.FC<{ color: string }> = ({ color }) => {
  const id = React.useId();
  const c = arrowPaint(color);
  return (
    <svg width="20" height="20" viewBox="1 1 26 26" aria-hidden="true">
      <linearGradient id={id} x1="0" y1="0" x2="1" y2="1">
        <stop offset="0" stopColor={c.light} />
        <stop offset="0.5" stopColor={c.main} />
        <stop offset="1" stopColor={c.deep} />
      </linearGradient>
      <path d={ARROW_SHAPE} fill={`url(#${id})`} stroke={c.rim} strokeWidth="1.6" strokeLinejoin="round" />
      <ellipse cx="12.5" cy="12.5" rx="4.5" ry="3" transform="rotate(-45 12.5 12.5)" fill="#fff" opacity="0.35" />
    </svg>
  );
};

export const ArrowColors: React.FC<{
  lang: UiLang;
  value: string;
  own: string[];
  onChange: (next: { agentArrowColor?: string; agentArrowColors?: string[] }) => void;
}> = ({ lang, value, own, onChange }) => {
  // The colour under the picker's cursor, until it is closed.
  const [draft, setDraft] = useState<string | null>(null);
  const picker = useRef<HTMLInputElement>(null);

  // React calls `onChange` for every colour the picker passes over. The
  // browser's own `change` comes once, for the one that was settled on.
  const settle = useRef<(hex: string) => void>(() => {});
  settle.current = (hex) => {
    setDraft(null);
    const color = hex.toUpperCase();
    const known = ARROW_PRESETS.some((p) => p.color === color) || own.includes(color);
    onChange(known ? { agentArrowColor: color } : { agentArrowColor: color, agentArrowColors: [...own, color].slice(-ARROW_OWN) });
  };
  const full = own.length >= ARROW_OWN;
  useEffect(() => {
    const input = picker.current;
    const done = () => settle.current(input!.value);
    input?.addEventListener('change', done);
    return () => input?.removeEventListener('change', done);
  }, [full]);

  const choice = (color: string, label: string) => (
    <button
      type="button"
      role="radio"
      aria-checked={value === color}
      aria-label={label}
      title={label}
      className={`sv-arrow${value === color ? ' on' : ''}`}
      onClick={() => onChange({ agentArrowColor: color })}
    >
      <Arrow color={color} />
    </button>
  );

  return (
    <div className="sv-arrows" role="radiogroup" aria-label={t(lang, 'agent.arrow.color')}>
      {ARROW_PRESETS.map((p) => (
        <React.Fragment key={p.color}>{choice(p.color, t(lang, `agent.arrow.${p.name}`))}</React.Fragment>
      ))}
      {own.length > 0 && <span className="sv-arrows-line" />}
      {own.map((c) => (
        <span key={c} className="sv-arrow-own">
          {choice(c, c)}
          <button
            type="button"
            className="sv-arrow-x"
            aria-label={t(lang, 'agent.arrow.remove', { c })}
            title={t(lang, 'agent.arrow.remove', { c })}
            onClick={() => onChange({
              agentArrowColors: own.filter((x) => x !== c),
              ...(value === c ? { agentArrowColor: ARROW_PRESETS[0].color } : {}),
            })}
          >
            <X size={9} strokeWidth={2.6} />
          </button>
        </span>
      ))}
      {!full && (
        <label className={`sv-arrow sv-arrow-add${draft ? ' on' : ''}`} title={t(lang, 'agent.arrow.add')}>
          {draft ? <Arrow color={draft} /> : <Plus size={13} />}
          <input
            ref={picker}
            type="color"
            aria-label={t(lang, 'agent.arrow.add')}
            defaultValue="#22B8CF"
            onInput={(e) => setDraft(e.currentTarget.value)}
          />
        </label>
      )}
    </div>
  );
};
