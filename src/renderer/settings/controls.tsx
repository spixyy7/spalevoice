import React from 'react';

// ─── Settings-window primitives ──────────────────────────────────────────────
// One rule governs everything in here: emphasis is INVERTED INK — dark glyphs
// on a light fill (and the reverse in light theme). Never a gradient, and never
// the signal amber: amber means live audio is being captured, and a switch that
// is merely ON is not that.
//
// Every string these controls render is sans and in sentence case, like the
// labels beside them. (They used to be uppercase mono, which made a row of
// three options read as three serial numbers.)

/** A switch. ON inverts the track to solid ink, so it reads at a glance in
 *  peripheral vision without spending a colour on it. */
export const Switch: React.FC<{
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  'aria-label'?: string;
}> = ({ checked, onChange, disabled, ...rest }) => (
  <button
    type="button"
    role="switch"
    aria-checked={checked}
    aria-label={rest['aria-label']}
    disabled={disabled}
    className={`sv-switch${checked ? ' on' : ''}`}
    onClick={() => !disabled && onChange(!checked)}
  >
    <span className="sv-switch-actuator" />
  </button>
);

export interface SegOption<T extends string> {
  value: T;
  label: string;
}

/** Segmented control for small enum sets. The selected segment is inverted ink;
 *  the dividers are the same 1px rule used everywhere else. */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  compact,
}: {
  value: T;
  options: ReadonlyArray<SegOption<T>>;
  onChange: (next: T) => void;
  compact?: boolean;
}) {
  // A radio group, which is what it is: one of several values, always exactly
  // one chosen. It was announced as a tab list, so a screen reader promised a
  // panel that would change and none ever did.
  return (
    <div className={`sv-seg${compact ? ' compact' : ''}`} role="radiogroup">
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={value === o.value}
          className={`sv-seg-btn${value === o.value ? ' on' : ''}`}
          onClick={() => onChange(o.value)}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** A calibration slider: a recessed track, a machined thumb, and the value read
 *  back in mono beside it. The readout is the point — a slider with no number
 *  is a guess, and this one sets a thing the person is looking at while they
 *  drag it. Ticks mark the presets so the named sizes remain findable by feel
 *  after someone has wandered off them. */
export const Slider: React.FC<{
  value: number;
  min: number;
  max: number;
  step: number;
  onChange: (next: number) => void;
  /** Rendered to the right of the track. Already formatted — the control does
   *  not know whether it is pixels, seconds or percent. */
  readout?: React.ReactNode;
  /** Positions to notch the track at, in the same units as `value`. */
  ticks?: number[];
  ariaLabel?: string;
}> = ({ value, min, max, step, onChange, readout, ticks, ariaLabel }) => {
  const pct = (n: number) => ((n - min) / (max - min)) * 100;
  return (
    <div className="sv-slider">
      <div className="sv-slider-track">
        {ticks?.map((t) => (
          <span key={t} className="sv-slider-tick" style={{ left: `${pct(t)}%` }} />
        ))}
        <input
          type="range"
          className="sv-slider-input"
          min={min}
          max={max}
          step={step}
          value={value}
          aria-label={ariaLabel}
          onChange={(e) => onChange(Number(e.target.value))}
        />
      </div>
      {readout !== undefined && <span className="sv-slider-readout">{readout}</span>}
    </div>
  );
};

/** A disclosure: a whole-width header that opens the body beneath it. The
 *  chevron rotates and nothing else moves — a collapse that animates its height
 *  makes a long list feel like it is fighting you. Kept unmounted while closed
 *  so a page of changelogs costs nothing to render. */
export const Disclosure: React.FC<{
  title: React.ReactNode;
  /** Right-aligned in the header: a date, a size, a badge. */
  aside?: React.ReactNode;
  open: boolean;
  onToggle: () => void;
  children: React.ReactNode;
}> = ({ title, aside, open, onToggle, children }) => (
  <div className={`sv-disc${open ? ' open' : ''}`}>
    <button type="button" className="sv-disc-head" aria-expanded={open} onClick={onToggle}>
      <svg className="sv-disc-chev" width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
        <path d="M3 1.5 L6.5 5 L3 8.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
      <span className="sv-disc-title">{title}</span>
      {aside !== undefined && <span className="sv-disc-aside">{aside}</span>}
    </button>
    {open && <div className="sv-disc-body">{children}</div>}
  </div>
);

// ─── Find, rather than scroll ────────────────────────────────────────────────
// Eight sections in one column is a lot to hunt through, so a row decides for
// itself whether the current query applies to it and a section hides once
// nothing under it survives. The predicate lives in one place so a row and its
// section can never disagree about what matched.

const SearchCtx = React.createContext<string>('');

export const SearchProvider: React.FC<{ query: string; children: React.ReactNode }> = ({ query, children }) => (
  <SearchCtx.Provider value={query.trim().toLowerCase()}>{children}</SearchCtx.Provider>
);

/** The live query, trimmed and lowercased — for a group whose body is not made
 *  of rows and has to narrow itself (the model list). Empty when nothing is
 *  being searched for. */
export const useSearchQuery = (): string => React.useContext(SearchCtx);

/** Everything a subtree says, flattened.
 *
 *  It has to read `label`, `desc` and `keywords` off elements as well as their
 *  children, because a Row is given its words as PROPS — walk children only and
 *  a section cannot see the text of the rows inside it, so it hides itself and
 *  takes a matching row down with it. That bug is invisible until you search for
 *  a word that only exists in a label. */
function textOf(node: React.ReactNode): string {
  if (node == null || node === false || node === true) return '';
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return node.map(textOf).join(' ');
  if (React.isValidElement(node)) {
    const p = node.props as {
      children?: React.ReactNode; label?: React.ReactNode;
      desc?: React.ReactNode; keywords?: string; aside?: React.ReactNode;
    };
    return [p.label, p.desc, p.keywords, p.aside, p.children].map(textOf).join(' ');
  }
  return '';
}

/** Every word in the query has to appear somewhere, in any order — typing
 *  "mic sens" finds "Microphone sensitivity" without knowing the exact wording. */
function matches(query: string, ...parts: React.ReactNode[]): boolean {
  if (!query) return true;
  const hay = parts.map(textOf).join(' ').toLowerCase();
  return query.split(/\s+/).every((w) => hay.includes(w));
}

/** A group of settings: a short title and, under it, one raised surface holding
 *  the rows, divided by hairlines. The surface is what says "these belong
 *  together" — the title only has to name them.
 *
 *  During a search it disappears unless its own name matches or something under
 *  it does. `keywords` covers the groups whose body is not made of rows — the
 *  history list, the key field — which have no label text to match on. */
export const Section: React.FC<{
  label: string;
  children: React.ReactNode;
  /** Rendered at the far right of the silkscreen line — a count, a status. */
  aside?: React.ReactNode;
  /** Extra words this section should answer to. */
  keywords?: string;
  /** Let the whole band fold away. For sections that are a LIST rather than a
   *  handful of controls — a changelog of every version ever published pushes
   *  everything below it off the screen, and most of the time nobody is reading
   *  it. Off everywhere else: a settings rack whose bands all need opening is a
   *  rack that hides its settings. */
  collapsible?: boolean;
  /** Whether a collapsible section starts open. */
  defaultOpen?: boolean;
  /** The only group on its page, named the same as the page: the title is left
   *  out so the page does not say "Shortcuts" twice, one above the other. It
   *  comes back during a search, where results from several pages sit together
   *  and the title is what tells them apart. */
  plain?: boolean;
}> = ({ label, children, aside, keywords, collapsible, defaultOpen, plain }) => {
  const q = React.useContext(SearchCtx);
  const [open, setOpen] = React.useState(!!defaultOpen);
  if (q && !matches(q, label, keywords) && !matches(q, children)) return null;

  // A search that reaches inside opens it. Narrowing the rack to one match and
  // then hiding the match behind a chevron is the search not working.
  const shown = !collapsible || open || !!q;
  const untitled = !!plain && !q && !collapsible && !aside;

  return (
    <section className={`sv-sec${collapsible ? ' foldable' : ''}${shown ? '' : ' shut'}`} data-sec={label}>
      {collapsible ? (
        <button
          type="button"
          className="sv-sec-head as-button"
          aria-expanded={shown}
          onClick={() => setOpen((v) => !v)}
        >
          <svg className="sv-sec-chev" width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
            <path d="M3 1.5 L6.5 5 L3 8.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          <h2 className="sv-sec-label">{label}</h2>
          {aside && <span className="sv-sec-aside">{aside}</span>}
        </button>
      ) : untitled ? null : (
        <div className="sv-sec-head">
          <h2 className="sv-sec-label">{label}</h2>
          {aside && <span className="sv-sec-aside">{aside}</span>}
        </div>
      )}
      {shown && <div className="sv-sec-body">{children}</div>}
    </section>
  );
};

/** A single label + helper + control row. */
export const Row: React.FC<{
  label: React.ReactNode;
  desc?: React.ReactNode;
  children: React.ReactNode;
  /** Stack control below the text instead of to the right. */
  stacked?: boolean;
  /** Words this row should answer to beyond what it prints. */
  keywords?: string;
}> = ({ label, desc, children, stacked, keywords }) => {
  const q = React.useContext(SearchCtx);
  if (!matches(q, label, desc, keywords)) return null;
  return (
    <div className={`sv-row${stacked ? ' stacked' : ''}`}>
      <div className="sv-row-text">
        <div className="sv-row-label">{label}</div>
        {desc && <div className="sv-row-desc">{desc}</div>}
      </div>
      <div className="sv-row-control">{children}</div>
    </div>
  );
};

/** A boolean row = label/desc + switch on the right. */
export const SwitchRow: React.FC<{
  label: React.ReactNode;
  desc?: React.ReactNode;
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  keywords?: string;
}> = ({ label, desc, checked, onChange, disabled, keywords }) => (
  <Row label={label} desc={desc} keywords={keywords}>
    <Switch checked={checked} onChange={onChange} disabled={disabled} />
  </Row>
);
