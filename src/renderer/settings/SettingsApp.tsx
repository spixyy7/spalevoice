import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle, RotateCcw, Trash2, Copy, Check, Power, Search, X,
  Home, Mic, Type, Boxes, Keyboard, CircleDot, History, Settings, Square, Play, KeyRound, Plus, MousePointerClick,
  type LucideIcon,
} from 'lucide-react';
import { Section, Row, Switch, SwitchRow, Segmented, Slider, SearchProvider } from './controls';
import { playCue, setCueVolume, setCuePack } from '../audio/cues';
import { SpaleLogo } from '../components/SpaleLogo';
import { SpaleMark } from '../components/SpaleMark';
import { VoiceLine } from '../components/VoiceLine';
import type {
  UserSettings, HistoryEntry, PublicConfig, VoiceBubbleState, UsageStats,
  RecordingMode, OutputMode, CloudPosition, ThemePref, DictationLang, MicSensitivity, NoiseSuppression, CueSound,
  DisplayInfo, CloudDisplay,
  SystemCheck, LocalModelInfo, ScanStatus, HotkeyProfile,
} from '../../shared/types';
import { t, UI_LANGS, UI_LANG_ENDONYM, type UiLang } from '../../shared/i18n';
import { isLocalModel, isServerModel, serverLabel } from '../../shared/models';
import { AUTO, effectiveLang, langName } from '../../shared/languages';
import { LanguagePicker } from './LanguagePicker';
import { AgentPage } from './AgentPage';
import {
  mouseAccelerator, mouseAcceleratorProblem, mouseButtonFromEvent, prettyAccelerator as prettyAccel,
  sameAccelerator, sameKeys, withPresses, pressesOf, PRESS_WINDOW_MS,
} from '../../shared/hotkeys';
import './settings.css';
import { ModelPicker, CLOUD_MODELS, DEFAULT_MODEL, ENGINE_ID, apiStatusKey, modelReady } from './ModelPicker';
import { VersionRow } from './VersionRow';

// ─── First paint ─────────────────────────────────────────────────────────────
// The window is created before React exists, so main sends the resolved theme in
// on the URL. Stamping it on <html> at MODULE scope means the very first frame
// is already the right colour — and, because global.css sets `color-scheme` from
// the same attribute, so are the native widgets (the <select> dropdown list and
// the password-reveal chrome are drawn by the OS and cannot be styled otherwise).

type Theme = 'light' | 'dark';

function urlParam(name: string): string | null {
  try { return new URLSearchParams(window.location.search).get(name); } catch { return null; }
}

const URL_THEME: Theme | null = (() => {
  const t = urlParam('theme');
  return t === 'light' || t === 'dark' ? t : null;
})();

// This module is imported by every window (main.tsx pulls in all five roles up
// front), so the pre-paint DOM writes below MUST be gated — otherwise the
// transparent bubble window would get a painted <html> just by loading the
// bundle.
if (urlParam('role') === 'settings') {
  if (URL_THEME) document.documentElement.setAttribute('data-theme', URL_THEME);
  // Lets settings.css paint the chassis behind the overscroll gutter and the
  // native scrollbar, without touching the other windows' documents.
  document.documentElement.classList.add('sv-settings-doc');
}

// ─── Static option sets ──────────────────────────────────────────────────────
// Every label and hint down here is a sentence somebody reads, so none of them
// can stay a module constant: they are built per render, in whatever language
// the window is currently speaking. Only the things that are the same in every
// language — model names, units, seconds — are still literals.

const recordingModes = (lang: UiLang) => [
  { value: 'toggle' as RecordingMode, label: t(lang, 'settings.recording.toggle') },
  { value: 'hold' as RecordingMode, label: t(lang, 'settings.recording.hold') },
];

/** Short helper line under the recording-mode segmented control. Hold names the
 *  bubble and the mouse specifically: Windows tells us when a mouse button is
 *  let go but never when a key is, so a keyboard hotkey stays a toggle in this
 *  mode and it would be a lie to say otherwise. */
const recordingModeHint = (lang: UiLang, mode: RecordingMode) =>
  t(lang, `settings.recording.hint.${mode}`);

/** The line under "Language", for the language the next sentence is actually
 *  sent in. Auto, Serbian, English and Chinese have sentences of their own;
 *  every other language shares one with its name in it. */
const HINTED_LANGS: ReadonlyArray<DictationLang> = [AUTO, 'sr', 'en', 'zh'];
const langHint = (lang: UiLang, spoken: DictationLang) =>
  HINTED_LANGS.includes(spoken)
    ? t(lang, `settings.dictation.hint.${spoken}`)
    : t(lang, 'settings.dictation.hint.one', { language: langName(lang, spoken, true) });

const sensitivityModes = (lang: UiLang) => [
  { value: 'low' as MicSensitivity, label: t(lang, 'settings.sensitivity.low') },
  { value: 'medium' as MicSensitivity, label: t(lang, 'settings.sensitivity.medium') },
  { value: 'high' as MicSensitivity, label: t(lang, 'settings.sensitivity.high') },
];

/** SpaleVoice's own denoiser, not the browser's. The browser chain used to be
 *  behind a switch here; it is tuned to make a phone call intelligible and it
 *  cost recognition accuracy, so it is gone and this took its place. */
const noiseModes = (lang: UiLang) => [
  { value: 'off' as NoiseSuppression, label: t(lang, 'settings.noise.off') },
  { value: 'light' as NoiseSuppression, label: t(lang, 'settings.noise.light') },
  { value: 'strong' as NoiseSuppression, label: t(lang, 'settings.noise.strong') },
];

const noiseModeHint = (lang: UiLang, mode: NoiseSuppression) =>
  t(lang, `settings.noise.hint.${mode}`);

const cueSounds = (lang: UiLang) => [
  { value: 'minimal' as CueSound, label: t(lang, 'settings.sound.cue.minimal') },
  { value: 'zen' as CueSound, label: t(lang, 'settings.sound.cue.zen') },
  { value: 'spale' as CueSound, label: t(lang, 'settings.sound.cue.spale') },
  { value: 'chime' as CueSound, label: t(lang, 'settings.sound.cue.chime') },
  { value: 'click' as CueSound, label: t(lang, 'settings.sound.cue.click') },
];

const cueSoundHint = (lang: UiLang, cue: CueSound) => t(lang, `settings.sound.cue.hint.${cue}`);

/** Silence windows after which listening stops on its own. Segment values are
 *  strings because that is what a segmented control speaks; the numbers are the
 *  ones config.ts will accept (0 | 3 | 5 | 10) and nothing else. */
const autostopModes = (lang: UiLang) => [
  { value: '0', label: t(lang, 'settings.autostop.never') },
  { value: '3', label: '3s' },
  { value: '5', label: '5s' },
  { value: '10', label: '10s' },
];

const outputModes = (lang: UiLang) => [
  { value: 'insert' as OutputMode, label: t(lang, 'settings.output.insert') },
  { value: 'clipboard' as OutputMode, label: t(lang, 'settings.output.clipboard') },
  { value: 'popup' as OutputMode, label: t(lang, 'settings.output.popup') },
];

/** Short helper line under the output segmented control, per selected mode. */
const outputModeHint = (lang: UiLang, mode: OutputMode) =>
  t(lang, `settings.output.hint.${mode}`);

const cloudPositions = (lang: UiLang) => [
  { value: 'top-left' as CloudPosition, label: t(lang, 'settings.position.top-left') },
  { value: 'top-right' as CloudPosition, label: t(lang, 'settings.position.top-right') },
  { value: 'bottom-left' as CloudPosition, label: t(lang, 'settings.position.bottom-left') },
  { value: 'bottom-right' as CloudPosition, label: t(lang, 'settings.position.bottom-right') },
  { value: 'custom' as CloudPosition, label: t(lang, 'settings.position.custom') },
];

/** The pages of the window, in the order the rail lists them.
 *
 *  It used to be ONE column of fourteen bands, stacked, with a jump list beside
 *  it — and the jump list was hidden at the width the window opens at, so what
 *  somebody actually got was fourteen screens of switches to scroll through to
 *  find the microphone. (The list also named a "What's new" band that had been
 *  removed, so one of its items scrolled to nothing.)
 *
 *  Now it is nine pages and only one is on screen. Home is the page for the
 *  day-to-day: is it working, start it, which language, which microphone.
 *  Everything else is a page you visit on purpose. Search still reaches every
 *  setting from anywhere — a query shows the matching groups from all pages. */
type PageId = 'home' | 'dictation' | 'text' | 'models' | 'shortcuts' | 'bubble' | 'agent' | 'history' | 'app';

const PAGES: ReadonlyArray<{ id: PageId; label: string; icon: LucideIcon; test?: boolean }> = [
  { id: 'home', label: 'nav.home', icon: Home },
  { id: 'dictation', label: 'nav.dictation', icon: Mic },
  { id: 'text', label: 'nav.text', icon: Type },
  { id: 'models', label: 'nav.models', icon: Boxes },
  { id: 'shortcuts', label: 'nav.shortcuts', icon: Keyboard },
  { id: 'bubble', label: 'nav.bubble', icon: CircleDot },
  { id: 'agent', label: 'nav.agent', icon: MousePointerClick, test: true },
  { id: 'history', label: 'nav.history', icon: History },
  { id: 'app', label: 'nav.app', icon: Settings },
];

/** Stands in for the hotkey while a sentence is being translated, so the key
 *  can be drawn as a key wherever that language puts it. See `withCombo`. */
const COMBO_SLOT = '\u0001';

/** How many readings the home voice line shows. The engine sends about twenty
 *  a second, so this is the last two seconds of the microphone. */
const BAR_COUNT = 44;
const FLAT_LINE: ReadonlyArray<number> = new Array<number>(BAR_COUNT).fill(0);

/** A monitor named so someone can tell which one it is by looking at it. An
 *  internal panel usually reports no name at all, so the size is always shown.
 *  The name Windows gives it is passed through untranslated — it is that
 *  monitor's own name. */
function displayLabel(lang: UiLang, d: DisplayInfo, index: number): string {
  const name = d.label?.trim()
    || (d.internal
      ? t(lang, 'settings.screen.builtin')
      : t(lang, 'settings.screen.numbered', { n: index + 1 }));
  const main = d.primary ? ` · ${t(lang, 'settings.screen.main')}` : '';
  return `${name} · ${d.bounds.width}×${d.bounds.height}${main}`;
}

const themeModes = (lang: UiLang) => [
  { value: 'system' as ThemePref, label: t(lang, 'settings.theme.system') },
  { value: 'light' as ThemePref, label: t(lang, 'settings.theme.light') },
  { value: 'dark' as ThemePref, label: t(lang, 'settings.theme.dark') },
];

// Size segmented → cloudSize mapping (Medium = 1.0 default).
const SIZE_SMALL = 0.8;
const SIZE_MEDIUM = 1.0;
const SIZE_LARGE = 1.25;
const sizeModes = (lang: UiLang) => [
  { value: 'small', label: t(lang, 'settings.bubble.size.small') },
  { value: 'medium', label: t(lang, 'settings.bubble.size.medium') },
  { value: 'large', label: t(lang, 'settings.bubble.size.large') },
];
/** How wide the bubble actually comes out, so the slider reads in the unit the
 *  person is looking at rather than in an abstract scale. Mirrors metrics() in
 *  main/voice-button-window.ts — the renderer cannot import from main, and one
 *  duplicated constant is cheaper than an IPC round trip on every drag. */
const BUBBLE_BASE_PX = 52;
export const bubblePx = (scale: number) => Math.round(BUBBLE_BASE_PX * scale);

/** Which preset this is, or 'custom' — which matches no segment, so the
 *  control simply shows none of the three lit. A slider that has been dragged
 *  off Medium should not keep claiming to be Medium. */
function sizeToSeg(n: number): string {
  const near = (a: number, b: number) => Math.abs(a - b) < 0.001;
  if (near(n, SIZE_SMALL)) return 'small';
  if (near(n, SIZE_MEDIUM)) return 'medium';
  if (near(n, SIZE_LARGE)) return 'large';
  return 'custom';
}
function segToSize(s: string): number {
  return s === 'small' ? SIZE_SMALL : s === 'large' ? SIZE_LARGE : SIZE_MEDIUM;
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/** Build an Electron accelerator string from a keyboard event (≥1 modifier). */
function toAccelerator(e: React.KeyboardEvent): string | null {
  const mods: string[] = [];
  if (e.ctrlKey) mods.push('Control');
  if (e.altKey) mods.push('Alt');
  if (e.shiftKey) mods.push('Shift');
  if (e.metaKey) mods.push('Super');

  const k = e.key;
  if (['Control', 'Alt', 'Shift', 'Meta'].includes(k)) return null;

  let key: string;
  if (k === ' ' || e.code === 'Space') key = 'Space';
  else if (k.length === 1) key = k.toUpperCase();
  else if (k.startsWith('Arrow')) key = k.slice(5); // Up/Down/Left/Right
  else key = k; // F1.., Enter, Tab, Home, etc.

  if (!mods.length) return null;
  return [...mods, key].join('+');
}

/** Mouse buttons are a Windows-only binding (main watches them through user32),
 *  so the field only captures them where they will actually work. */
const MOUSE_HOTKEYS_OK = /Win/i.test(navigator.userAgent);

/** Humanize a past timestamp ("just now", "5m ago", "Yesterday"). Past a week
 *  it is a date, which the OS formats in its own order for us. */
function humanizeTime(lang: UiLang, ts: number): string {
  if (!ts) return '—';
  const diff = Date.now() - ts;
  const s = Math.floor(diff / 1000);
  if (s < 5) return t(lang, 'settings.ago.now');
  if (s < 60) return t(lang, 'settings.ago.seconds', { n: s });
  const m = Math.floor(s / 60);
  if (m < 60) return t(lang, 'settings.ago.minutes', { n: m });
  const h = Math.floor(m / 60);
  if (h < 24) return t(lang, 'settings.ago.hours', { n: h });
  const d = Math.floor(h / 24);
  if (d === 1) return t(lang, 'settings.ago.yesterday');
  if (d < 7) return t(lang, 'settings.ago.days', { n: d });
  return new Date(ts).toLocaleDateString();
}

/** Seconds of audio as a compact duration ("48s", "12m", "1h 04m"). */
function humanizeDuration(sec: number): string {
  const total = Math.max(0, Math.round(sec));
  if (total < 60) return `${total}s`;
  const m = Math.floor(total / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  return `${h}h ${String(m % 60).padStart(2, '0')}m`;
}

type MicPerm = 'granted' | 'denied' | 'prompt' | 'unknown';

// ─── Hotkey capture field ────────────────────────────────────────────────────
// The one control in the window that legitimately turns amber: while it is
// capturing, it IS taking live input — the same thing the meter means.
//
// A press is held for a moment before it is taken: the same keys or button
// again inside that moment count one more ("2× Mouse 5", "3× Mouse 5"…), as
// many times as the person likes. While the field listens the host lets go of
// every hotkey, so the keys being taught reach the field instead of doing
// their job.

/** The host lets go of the hotkeys, or takes them back. An older host, or the
 *  preview, has no such method; that only means the field hears less. */
function suspendHotkeys(on: boolean): void {
  Promise.resolve(window.spaleVoice.suspendHotkeys?.(on)).catch(() => { /* noop */ });
}

const HotkeyField: React.FC<{
  value: string;
  onCapture: (accel: string) => void;
  error?: string;
  lang: UiLang;
  /** Opened by "Add shortcut": listening from the start, and gone again
   *  (`onCancel`) if Esc is pressed or the focus moves on. */
  fresh?: boolean;
  onCancel?: () => void;
}> = ({ value, onCapture, error, lang, fresh, onCancel }) => {
  const [capturing, setCapturing] = useState(!!fresh);
  const ref = useRef<HTMLButtonElement>(null);
  useEffect(() => { if (fresh) ref.current?.focus(); }, [fresh]);
  useEffect(() => {
    if (!capturing) return undefined;
    suspendHotkeys(true);
    return () => suspendHotkeys(false);
  }, [capturing]);
  // The presses so far, as an accelerator with their count ("3x+Mouse5"),
  // waiting to see whether another comes. A ref for the logic, because a
  // timer reads it; state for what is shown.
  const pendingRef = useRef<string | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  // Why the last press was not taken ("middle click needs a modifier"). Said
  // here rather than by main, because the field has to keep capturing and let
  // the person simply try again.
  const [refused, setRefused] = useState('');
  const stop = () => {
    window.clearTimeout(timer.current);
    pendingRef.current = null;
    setPending(null);
    setCapturing(false);
    setRefused('');
  };
  const cancel = () => { stop(); onCancel?.(); };
  const commit = (accel: string) => { stop(); onCapture(accel); };
  /** A press the field could take. The same keys again in time count one
   *  more; once the presses stop, what they add up to is taken. */
  const press = (accel: string) => {
    window.clearTimeout(timer.current);
    const before = pendingRef.current;
    const next = before && sameKeys(before, accel)
      ? withPresses(accel, pressesOf(before) + 1)
      : accel;
    pendingRef.current = next;
    setPending(next);
    setRefused('');
    timer.current = window.setTimeout(() => commit(next), PRESS_WINDOW_MS);
  };
  const shown = error || refused;
  return (
    <div className="sv-hotkey-wrap">
      <button
        ref={ref}
        type="button"
        className={`sv-hotkey${capturing ? ' capturing' : ''}${shown ? ' has-error' : ''}`}
        onClick={() => { setCapturing(true); setRefused(''); }}
        // A press already made is kept; only an empty listen is let go.
        onBlur={() => { if (pendingRef.current) commit(pendingRef.current); else cancel(); }}
        onKeyDown={(e) => {
          if (!capturing) return;
          e.preventDefault();
          // Holding the keys down repeats them; that is one press, not two.
          if (e.repeat) return;
          if (e.key === 'Escape') { cancel(); return; }
          const accel = toAccelerator(e);
          if (accel) { press(accel); return; }
          // A bare key would fire every time it is typed. Said here, where it
          // was pressed, rather than in a paragraph nobody reads first.
          if (!['Control', 'Alt', 'Shift', 'Meta'].includes(e.key)) {
            const key = e.key.length === 1 ? e.key.toUpperCase() : e.key;
            setRefused(t(lang, 'settings.hotkey.needsMod', { key }));
          }
        }}
        // The left button is how the field is opened in the first place, and is
        // never bindable — everything else on the mouse is fair game.
        onMouseDown={(e) => {
          if (!capturing || !MOUSE_HOTKEYS_OK || e.button === 0) return;
          e.preventDefault();
          const button = mouseButtonFromEvent(e.button);
          if (!button) return;
          const accel = mouseAccelerator(button, { ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey, meta: e.metaKey });
          if (!accel) { setRefused(mouseAcceleratorProblem(button) ?? ''); return; }
          press(accel);
        }}
        // Otherwise binding the right button costs a context menu, and the side
        // buttons walk the window's history, on every attempt.
        onContextMenu={(e) => { if (capturing) e.preventDefault(); }}
        onAuxClick={(e) => { if (capturing) e.preventDefault(); }}
      >
        {/* Only what has been pressed so far: one press reads "Mouse 4", and
            the count appears once there is a second press to count. */}
        {pending
          ? prettyAccel(pending)
          : capturing
            ? t(lang, MOUSE_HOTKEYS_OK ? 'settings.hotkey.capture.mouse' : 'settings.hotkey.capture.keys')
            : prettyAccel(value)}
      </button>
      {shown && <span className="sv-hotkey-err"><AlertTriangle size={12} /> {shown}</span>}
    </div>
  );
};

// ─── Several shortcuts for one action ────────────────────────────────────────
// Every binding in the list does the same thing. Each one is its own field —
// click it to press a replacement — with an × beside it, and "Add shortcut"
// opens one more field under the rest. The × column is kept even where there
// is nothing to remove, so the fields of every row stand in one line.

type HotkeyKey = 'hotkeyToggleRecord' | 'hotkeyToggleCloud' | 'hotkeyPauseResume' | 'hotkeyCancel'
  | 'hotkeyAgent' | 'hotkeyAgentMute' | 'hotkeyAgentStop';

const HOTKEY_LABEL: Record<HotkeyKey, string> = {
  hotkeyToggleRecord: 'settings.hotkey.record.label',
  hotkeyToggleCloud: 'settings.hotkey.bubble.label',
  hotkeyPauseResume: 'settings.hotkey.pause.label',
  hotkeyCancel: 'settings.hotkey.cancel.label',
  hotkeyAgent: 'agent.on.label',
  hotkeyAgentMute: 'agent.mutekey.label',
  hotkeyAgentStop: 'agent.stopkey.label',
};

/** What a profile is called on its tab. */
function profileLabel(lang: UiLang, p: HotkeyProfile, i: number): string {
  return p.name || (i === 0 ? t(lang, 'settings.profile.default') : t(lang, 'settings.profile.new', { n: i + 1 }));
}

/** The shortcut profiles, as tabs above the shortcuts. A tab puts its set of
 *  shortcuts in use; + makes a new one from a copy of the active set. The
 *  active one can be renamed — from the link beside the tabs, or by a double
 *  click on its tab — and deleted, after a second click that says what goes. */
const ProfileTabs: React.FC<{
  lang: UiLang;
  profiles: HotkeyProfile[];
  activeId: string;
  onSwitch: (id: string) => void;
  onAdd: () => void;
  onRename: (id: string, name: string) => void;
  onRemove: (id: string) => void;
}> = ({ lang, profiles, activeId, onSwitch, onAdd, onRename, onRemove }) => {
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState('');
  const [confirming, setConfirming] = useState(false);
  useEffect(() => { setConfirming(false); }, [activeId]);
  const activeIndex = profiles.findIndex((p) => p.id === activeId);
  const active = profiles[activeIndex];
  const startRename = (p: HotkeyProfile, i: number) => {
    setConfirming(false);
    setEditing(p.id);
    setDraft(profileLabel(lang, p, i));
  };
  const finish = (save: boolean) => {
    const i = profiles.findIndex((p) => p.id === editing);
    // An unchanged name is not saved: "Default" stays a label in the
    // person's language instead of becoming a name in this one.
    if (save && i >= 0 && draft.trim() && draft.trim() !== profileLabel(lang, profiles[i], i)) {
      onRename(profiles[i].id, draft.trim());
    }
    setEditing(null);
  };
  return (
    <div className="sv-profiles">
      <div className="sv-seg compact sv-profile-tabs" role="radiogroup" aria-label={t(lang, 'settings.profile.label')}>
        {profiles.map((p, i) => (editing === p.id ? (
          <input
            key={p.id}
            className="sv-seg-btn on sv-profile-name"
            autoFocus
            value={draft}
            maxLength={32}
            size={Math.max(4, draft.length)}
            aria-label={t(lang, 'settings.profile.rename')}
            onFocus={(e) => e.target.select()}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') finish(true);
              else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); finish(false); }
            }}
            onBlur={() => finish(true)}
          />
        ) : (
          <button
            key={p.id}
            type="button"
            role="radio"
            aria-checked={p.id === activeId}
            className={`sv-seg-btn${p.id === activeId ? ' on' : ''}`}
            onClick={() => { if (p.id !== activeId) onSwitch(p.id); }}
            onDoubleClick={() => startRename(p, i)}
          >
            {profileLabel(lang, p, i)}
          </button>
        )))}
        <button
          type="button"
          className="sv-seg-btn sv-profile-add"
          title={t(lang, 'settings.profile.add')}
          aria-label={t(lang, 'settings.profile.add')}
          onClick={() => { setConfirming(false); onAdd(); }}
        >
          <Plus size={14} />
        </button>
      </div>
      {active && editing === null && (
        <div className="sv-profile-actions">
          {confirming ? (
            <>
              <span className="sv-profile-ask">{t(lang, 'settings.profile.confirm', { name: profileLabel(lang, active, activeIndex) })}</span>
              <button type="button" className="sv-link sv-hotkey-reset strong" onClick={() => { setConfirming(false); onRemove(active.id); }}>{t(lang, 'settings.profile.delete')}</button>
              <button type="button" className="sv-link sv-hotkey-reset" onClick={() => setConfirming(false)}>{t(lang, 'settings.profile.keep')}</button>
            </>
          ) : (
            <>
              <button type="button" className="sv-link sv-hotkey-reset" onClick={() => startRename(active, activeIndex)}>{t(lang, 'settings.profile.rename')}</button>
              {profiles.length > 1 && (
                <button type="button" className="sv-link sv-hotkey-reset" onClick={() => setConfirming(true)}>{t(lang, 'settings.profile.delete')}</button>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
};

const HotkeyList: React.FC<{
  lang: UiLang;
  values: string[];
  /** Saves the new list; answers why it was refused, or null. */
  onChange: (next: string[]) => Promise<string | null>;
  /** The name of another action that already has this binding, or null. */
  usedBy: (accel: string) => string | null;
  /** More links beside "Add shortcut". */
  children?: React.ReactNode;
}> = ({ lang, values, onChange, usedBy, children }) => {
  const [adding, setAdding] = useState(false);
  const [err, setErr] = useState('');
  const save = async (next: string[]) => {
    setErr('');
    const why = await onChange(next);
    if (why) setErr(why);
  };
  /** A press captured by the field at `at`, or by a new field (null). */
  const take = (accel: string, at: number | null) => {
    setAdding(false);
    setErr('');
    // Already one of this action's shortcuts: there is nothing to add.
    if (values.some((v, i) => i !== at && sameAccelerator(v, accel))) return;
    if (at !== null && values[at] === accel) return;
    const other = usedBy(accel);
    if (other) { setErr(t(lang, 'settings.hotkey.used', { action: other })); return; }
    void save(at === null ? [...values, accel] : values.map((v, i) => (i === at ? accel : v)));
  };
  const showAdd = values.length > 0 && !adding;
  return (
    <div className="sv-hotkey-list">
      {values.map((v, i) => (
        <React.Fragment key={v}>
          <HotkeyField lang={lang} value={v} onCapture={(a) => take(a, i)} />
          <button
            type="button"
            className="sv-icon-btn danger"
            title={t(lang, 'settings.hotkey.remove', { combo: prettyAccel(v) })}
            aria-label={t(lang, 'settings.hotkey.remove', { combo: prettyAccel(v) })}
            onClick={() => void save(values.filter((_, j) => j !== i))}
          >
            <X size={14} />
          </button>
        </React.Fragment>
      ))}
      {/* No shortcut yet: the empty field is the way to add the first one. */}
      {(values.length === 0 || adding) && (
        <>
          <HotkeyField
            lang={lang}
            value=""
            fresh={adding}
            onCapture={(a) => take(a, null)}
            onCancel={adding ? () => setAdding(false) : undefined}
          />
          <span aria-hidden="true" />
        </>
      )}
      {(showAdd || children) && (
        <div className="sv-hotkey-more">
          {children}
          {showAdd && (
            <button type="button" className="sv-link sv-hotkey-reset" onClick={() => { setErr(''); setAdding(true); }}>
              {t(lang, 'settings.hotkey.add')}
            </button>
          )}
        </div>
      )}
      {err && <span className="sv-hotkey-err sv-hotkey-list-err"><AlertTriangle size={12} /> {err}</span>}
    </div>
  );
};

// ─── Main ────────────────────────────────────────────────────────────────────

export const SettingsApp: React.FC = () => {
  const [settings, setSettings] = useState<UserSettings | null>(null);
  const [cfg, setCfg] = useState<PublicConfig | null>(null);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [usage, setUsage] = useState<UsageStats | null>(null);
  /** The history entry opened to its full text, if any. */
  const [openHist, setOpenHist] = useState<string | null>(null);
  /** A filler word being typed, before Enter or a comma adds it. */
  const [fillDraft, setFillDraft] = useState('');
  const [mics, setMics] = useState<MediaDeviceInfo[]>([]);
  const [displays, setDisplays] = useState<DisplayInfo[]>([]);
  const [version, setVersion] = useState('');
  const [query, setQuery] = useState('');
  // Which page is on screen. A search shows every page's matches at once, so
  // this only decides anything while the field is empty. `?page=models` on the
  // URL opens on that page; anything that is not a page opens on Home.
  const [page, setPage] = useState<PageId>(() => {
    const wanted = urlParam('page');
    return PAGES.find((p) => p.id === wanted)?.id ?? 'home';
  });
  const [noResults, setNoResults] = useState(false);
  const searchRef = useRef<HTMLInputElement | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [micPerm, setMicPerm] = useState<MicPerm>('unknown');
  const [voiceState, setVoiceState] = useState<VoiceBubbleState>('idle');
  const [level, setLevel] = useState(0);
  // The last BAR_COUNT readings, oldest first — what the home voice line draws.
  const [bars, setBars] = useState<ReadonlyArray<number>>(FLAT_LINE);
  // The model somebody asked for on the Models page. It is not the model in use
  // until what it needs is here — a download, or a key — and it is kept by the
  // window rather than the page, so walking off to Home during a 1 GB download
  // does not forget what the download was for.
  const [pickedModel, setPickedModel] = useState<string | null>(null);
  const triedModel = useRef<string | null>(null);
  // The vocabulary box is free text — held locally while typing and persisted on
  // blur, so we aren't writing config.json on every keystroke.
  const [vocabDraft, setVocabDraft] = useState('');
  const vocabDirty = useRef(false);
  const [toast, setToast] = useState<{ kind: 'ok' | 'err'; msg: string } | null>(null);
  const [sysDark, setSysDark] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const toastTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  /** The language this window is speaking. Read this high up because almost
   *  everything below — the callbacks, the toasts, the rack itself — says
   *  something to somebody. */
  const uiLang: UiLang = settings?.uiLanguage ?? 'en';

  const flash = useCallback((kind: 'ok' | 'err', msg: string) => {
    setToast({ kind, msg });
    if (toastTimer.current) clearTimeout(toastTimer.current);
    toastTimer.current = setTimeout(() => setToast(null), 2400);
  }, []);

  // ── Initial load + subscriptions ──
  const loadHistory = useCallback(async () => {
    try { setHistory(await window.spaleVoice.historyList()); } catch { /* noop */ }
  }, []);

  const loadUsage = useCallback(async () => {
    try { setUsage(await window.spaleVoice.usageGet()); } catch { /* noop */ }
  }, []);

  useEffect(() => {
    (async () => {
      try { setSettings(await window.spaleVoice.getSettings()); } catch { /* noop */ }
      try { setCfg(await window.spaleVoice.getConfig()); } catch { /* noop */ }
      await loadHistory();
      await loadUsage();
    })();

    const offS = window.spaleVoice?.onSettingsChanged?.((s) => setSettings(s));
    const offC = window.spaleVoice?.onConfigChanged?.((c) => setCfg(c));
    const offV = window.spaleVoice?.onVoiceStateUpdate?.((s) => setVoiceState(s.state));
    return () => { offS?.(); offC?.(); offV?.(); };
  }, [loadHistory, loadUsage]);

  // The host only uses free GET metadata endpoints, throttled to once a minute.
  useEffect(() => {
    const refresh = () => {
      if (document.visibilityState === 'hidden') return;
      void window.spaleVoice?.checkApiStatus?.().catch(() => { /* previous status stays visible */ });
    };
    refresh();
    const timer = setInterval(refresh, 60_000);
    window.addEventListener('focus', refresh);
    return () => { clearInterval(timer); window.removeEventListener('focus', refresh); };
  }, [cfg?.model, cfg?.hasKey]);

  // ── Sound preview ──
  // This window plays cues too (previews), so its copy of the instrument has to
  // track the setting — otherwise the preview is at whatever level the module
  // was born with and lies about what dictation will sound like.
  useEffect(() => {
    if (settings) setCueVolume(settings.soundVolume);
  }, [settings?.soundVolume]);

  // Same reason, for which family is playing: a preview from the wrong pack
  // is worse than no preview, because it teaches the wrong sound.
  useEffect(() => {
    if (settings) setCuePack(settings.cueSound);
  }, [settings?.cueSound]);

  /** Dragging the level should be audible — that is the whole point of a volume
   *  slider — but a cue per step is a machine gun. Set the level immediately,
   *  play one cue once the drag has settled. */
  const cueTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const previewVolume = useCallback((v: number) => {
    setCueVolume(v);
    if (cueTimer.current) clearTimeout(cueTimer.current);
    cueTimer.current = setTimeout(() => { cueTimer.current = null; playCue('start'); }, 180);
  }, []);
  useEffect(() => () => { if (cueTimer.current) clearTimeout(cueTimer.current); }, []);

  // ── On this computer ──
  // Local models: what the machine is, what is downloaded, and what is arriving
  // right now. Progress is pushed from main rather than polled — a download can
  // take twenty minutes and nobody should be re-asking every second.
  const [sys, setSys] = useState<SystemCheck | null>(null);
  const [models, setModels] = useState<LocalModelInfo[] | null>(null);
  /** The whole-computer walk. Polled while it runs; re-read whenever the list
   *  changes, because a walk that finishes is what changes the list. */
  const [scan, setScan] = useState<ScanStatus | null>(null);

  useEffect(() => {
    void window.spaleVoice?.modelsSystem?.().then(setSys).catch(() => { /* noop */ });
    void window.spaleVoice?.modelsList?.().then(setModels).catch(() => setModels([]));
    return window.spaleVoice?.onModelsChanged?.(setModels);
  }, []);
  useEffect(() => {
    let alive = true;
    const read = () => window.spaleVoice?.modelsScanStatus?.().then((r) => { if (alive) setScan(r); }).catch(() => { /* an old host */ });
    read();
    const timer = setInterval(() => { if (scan?.running) read(); }, 1000);
    return () => { alive = false; clearInterval(timer); };
  }, [scan?.running, models]);

  // ── Live mic level for the readout meter ──
  // Levels arrive far faster than the screen refreshes, so they are coalesced to
  // one setState per frame. No idle rAF loop: the frame is only requested when a
  // new sample actually shows up, which is only ever while recording.
  useEffect(() => {
    let raf = 0;
    let pending = false;
    let latest = 0;
    const off = window.spaleVoice?.onMicLevel?.((v) => {
      latest = typeof v === 'number' && isFinite(v) ? Math.max(0, Math.min(1, v)) : 0;
      if (pending) return;
      pending = true;
      raf = requestAnimationFrame(() => {
        pending = false;
        setLevel(latest);
        // One reading in on the right, the oldest out on the left.
        setBars((prev) => [...prev.slice(1), latest]);
      });
    });
    return () => { off?.(); if (raf) cancelAnimationFrame(raf); };
  }, []);

  // The last sample before the mic closed would otherwise freeze the meter at a
  // non-zero reading — a lit lamp on a machine that is no longer listening.
  useEffect(() => {
    if (voiceState !== 'recording') { setLevel(0); setBars(FLAT_LINE); }
  }, [voiceState]);

  // ── Find ──
  /** Open a page, from its top. A live query is cleared first: the rail is how
   *  somebody leaves a search, and a page shown under a query is not that page. */
  const goTo = useCallback((id: PageId) => {
    setQuery('');
    setPage(id);
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, []);

  /** "/" focuses the field, the way every list worth searching behaves. */
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const typing = el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable);
      if (e.key === '/' && !typing && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  /** Whether the query matched anything at all — read off the rendered rack,
   *  because that is the one place that knows what the predicate actually did. */
  useEffect(() => {
    setNoResults(!!query && (scrollRef.current?.querySelectorAll('.sv-sec').length ?? 0) === 0);
  }, [query, settings, displays, mics, history, models]);

  /** A new query starts at the top of its results, not wherever the page that
   *  was open had been scrolled to. */
  useEffect(() => {
    if (query && scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [query]);

  // ── Which version this is ──
  useEffect(() => {
    let alive = true;
    void window.spaleVoice.updateGet().then((u) => { if (alive) setVersion(u.version); }).catch(() => {});
    return () => { alive = false; };
  }, []);

  // ── The monitors, and any that come or go while this window is open ──
  useEffect(() => {
    let alive = true;
    void window.spaleVoice.listDisplays().then((d) => { if (alive) setDisplays(d); }).catch(() => {});
    const off = window.spaleVoice.onDisplaysChanged((d) => setDisplays(d));
    return () => { alive = false; off(); };
  }, []);

  // ── Refresh history + spend when a dictation lands, and on window focus ──
  useEffect(() => {
    if (voiceState === 'success') { void loadHistory(); void loadUsage(); }
  }, [voiceState, loadHistory, loadUsage]);

  useEffect(() => {
    const onFocus = () => { void loadHistory(); void loadUsage(); };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [loadHistory, loadUsage]);

  // ── System color-scheme listener (for theme='system') ──
  useEffect(() => {
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    setSysDark(mq.matches);
    const handler = (e: MediaQueryListEvent) => setSysDark(e.matches);
    mq.addEventListener('change', handler);
    return () => mq.removeEventListener('change', handler);
  }, []);

  // ── Microphone permission + device enumeration ──
  const probeMics = useCallback(async () => {
    let perm: MicPerm = 'unknown';
    try {
      const status = await navigator.permissions.query({ name: 'microphone' as PermissionName });
      perm = status.state as MicPerm;
    } catch { /* Firefox/Electron may not support it; fall through */ }
    try {
      const s = await navigator.mediaDevices.getUserMedia({ audio: true });
      s.getTracks().forEach((t) => t.stop());
      perm = 'granted';
    } catch {
      if (perm === 'unknown' || perm === 'prompt') perm = 'denied';
    }
    setMicPerm(perm);
    try {
      const devs = await navigator.mediaDevices.enumerateDevices();
      setMics(devs.filter((d) => d.kind === 'audioinput'));
    } catch { /* noop */ }
  }, []);

  useEffect(() => { void probeMics(); }, [probeMics]);

  // ── Theme: URL for the first frame, then follow the setting ──
  const resolvedTheme: Theme = useMemo(() => {
    const t = settings?.theme;
    if (t === 'light' || t === 'dark') return t;
    if (t === 'system') return sysDark ? 'dark' : 'light';
    // Settings haven't arrived yet — main already told us on the URL.
    return URL_THEME ?? (sysDark ? 'dark' : 'light');
  }, [settings?.theme, sysDark]);

  // <html> carries it too, not just .sv-root: color-scheme has to reach the
  // native widgets, and the chassis has to reach the overscroll gutter.
  useEffect(() => {
    document.documentElement.setAttribute('data-theme', resolvedTheme);
  }, [resolvedTheme]);

  // Mirror the persisted vocabulary into the draft — but never while the user is
  // mid-edit, or a settingsChanged broadcast would wipe what they're typing.
  const persistedVocab = settings?.customVocabulary ?? '';
  useEffect(() => {
    if (!vocabDirty.current) setVocabDraft(persistedVocab);
  }, [persistedVocab]);

  // ── Patch helper: optimistic local update + persist ──
  // Answers whether it was saved, for the one caller that has more to do
  // afterwards; the failure itself is already on screen by then.
  const patch = useCallback(async (p: Partial<UserSettings>): Promise<boolean> => {
    setSettings((prev) => (prev ? { ...prev, ...p } : prev));
    try {
      const next = await window.spaleVoice.patchSettings(p);
      setSettings(next);
      // The snapshot says where the audio goes, and that follows the model:
      // read it again so the plate above the list does not keep naming the
      // cloud after a model kept here was chosen.
      if ('model' in p) {
        try { setCfg(await window.spaleVoice.getConfig()); } catch { /* noop */ }
      }
      return true;
    } catch {
      flash('err', t(uiLang, 'settings.toast.failed.save'));
      return false;
    }
  }, [flash, uiLang]);

  // ── Section actions ──
  const onCloudEnabled = useCallback((on: boolean) => {
    void patch({ cloudEnabled: on });
    try { on ? window.spaleVoice.showCloud() : window.spaleVoice.hideCloud(); } catch { /* noop */ }
  }, [patch]);

  /** The shortcuts of one action, saved together. The three that are held all
   *  the time go through the host, which registers every one of them and puts
   *  the old list back if the OS refuses one; the cancel key is only held
   *  while dictating, and AI control's only while that is on or at work, so
   *  those are saved as they are. Answers why it was refused. */
  const setHotkeys = useCallback(async (key: HotkeyKey, next: string[]): Promise<string | null> => {
    if (key === 'hotkeyCancel' || key === 'hotkeyAgentMute' || key === 'hotkeyAgentStop') {
      await patch({ [key]: next });
      return null;
    }
    if (key === 'hotkeyAgent' && !settings?.agentEnabled) {
      await patch({ hotkeyAgent: next });
      return null;
    }
    try {
      const r = await window.spaleVoice.setHotkey(next, key);
      if (!r.ok) return r.error || t(uiLang, 'settings.hotkey.taken');
      setSettings((p) => (p ? { ...p, [key]: next } : p));
      if (key === 'hotkeyToggleRecord') {
        flash('ok', t(uiLang, 'settings.hotkey.saved', { combo: next.map(prettyAccel).join(', ') }));
      }
      return null;
    } catch { return t(uiLang, 'settings.hotkey.failed'); }
  }, [flash, patch, uiLang, settings?.agentEnabled]);

  /** A change to the shortcut profiles. The host swaps the shortcuts in use
   *  and registers them; the settings it answers with are the new truth. */
  const profileOp = useCallback(async (op: 'switch' | 'add' | 'rename' | 'remove', id = '', name = '') => {
    try {
      const next = await window.spaleVoice.hotkeyProfile?.(op, id, name);
      if (next) setSettings(next);
    } catch { flash('err', t(uiLang, 'settings.toast.failed.save')); }
  }, [flash, uiLang]);
  /** A new profile is named "Profile N" with the first N no tab shows yet. */
  const addProfile = useCallback(() => {
    const shown = (settings?.hotkeyProfiles ?? []).map((p, i) => profileLabel(uiLang, p, i));
    let n = (settings?.hotkeyProfiles?.length ?? 0) + 1;
    while (shown.includes(t(uiLang, 'settings.profile.new', { n }))) n += 1;
    void profileOp('add', '', t(uiLang, 'settings.profile.new', { n }));
  }, [profileOp, settings?.hotkeyProfiles, uiLang]);

  /** Read the snapshot again after a key was saved or removed: it is the only
   *  thing that says whether the selected model can run now. */
  const refreshConfig = useCallback(async () => {
    setCfg(await window.spaleVoice.getConfig());
  }, []);

  // THE PICK BECOMES THE MODEL IN USE WHEN IT CAN RUN. Straight away for a
  // model that is already here or whose key is already saved; later, by itself,
  // for one that was waiting on a download or a key. Until then the previous
  // model keeps taking sentences, so choosing something that still needs
  // fetching never leaves dictation with nothing to run on.
  //
  // Tried once per pick: if the host answers with a different model, asking
  // again on every render would be a loop.
  const liveModel = settings?.model ?? '';
  const pickedReady = !!pickedModel && modelReady(pickedModel, models, cfg);
  useEffect(() => {
    if (!pickedModel || !pickedReady) { triedModel.current = null; return; }
    if (pickedModel === liveModel || triedModel.current === pickedModel) return;
    triedModel.current = pickedModel;
    void patch({ model: pickedModel });
  }, [pickedModel, pickedReady, liveModel, patch]);

  const copyHistory = useCallback(async (entry: HistoryEntry) => {
    try {
      await navigator.clipboard.writeText(entry.text);
      setCopiedId(entry.id);
      setTimeout(() => setCopiedId((c) => (c === entry.id ? null : c)), 1500);
    } catch { flash('err', t(uiLang, 'settings.toast.failed.clipboard')); }
  }, [flash, uiLang]);

  const deleteHistory = useCallback(async (id: string) => {
    try { setHistory(await window.spaleVoice.historyDelete(id)); } catch { /* noop */ }
  }, []);

  const clearHistory = useCallback(async () => {
    try { setHistory(await window.spaleVoice.historyClear()); } catch { /* noop */ }
  }, []);

  const resetUsage = useCallback(async () => {
    try {
      setUsage(await window.spaleVoice.usageReset());
      flash('ok', t(uiLang, 'settings.toast.counter.reset'));
    } catch { flash('err', t(uiLang, 'settings.toast.failed.counter')); }
  }, [flash, uiLang]);

  // ── Derived display values ──
  const recording = voiceState === 'recording';
  const processing = voiceState === 'processing';
  const modelName = settings?.model ?? cfg?.model ?? DEFAULT_MODEL;
  const modelInfo = CLOUD_MODELS.find((m) => m.value === modelName);
  const apiStatus = cfg?.model === modelName ? (cfg.apiStatus ?? 'unknown') : 'unknown';
  const apiFault = !['unknown', 'working', 'key_valid'].includes(apiStatus) && !isLocalModel(modelName);
  const apiStatusText = t(uiLang, apiStatusKey(modelName, apiStatus));

  /** A model on this computer is unusable without the program that runs it, and
   *  the two are downloaded separately. Nothing may select one until both are
   *  here — otherwise the app reports itself ready, opens the microphone, and
   *  fails only once the person has already finished speaking. */
  const engineReady = !!models?.some((m) => m.id === ENGINE_ID && m.installed);

  // Loading state (keep the themed shell painted).
  // The window exists before its settings do, and "Loading…" in grey text is
  // what an unfinished program looks like. This is the launch plate's language,
  // one size quieter: the mark writes itself on, the name sits under it, and
  // nothing loops — the product allows exactly one perpetual animation and this
  // is not it. If the read takes longer than the draw, the mark simply rests.
  if (!settings) {
    return (
      <div className="sv-root" data-theme={resolvedTheme}>
        <div className="sv-loading sv-mark-draw-run">
          <SpaleLogo size={44} className="sv-loading-mark" draw />
          <span className="sv-loading-word">SPALEVOICE</span>
          <span className="sv-loading-rule" />
        </div>
      </div>
    );
  }

  const s = settings;

  // The chip reports the single most important fact about the machine right
  // now, in that order: a missing key stops everything, pause stops everything
  // else, and capture beats idle.
  //
  // "A missing key" means the key THIS model needs. Reading `hasKey` put a red
  // "No key" in front of somebody running a model on their own machine, which
  // needs none, and in front of somebody on Scribe who had pasted the
  // ElevenLabs key two sections further down the same window.
  const missingKey = cfg?.missingKey !== undefined ? cfg.missingKey : (cfg?.hasKey ? null : 'openai');
  const chip = missingKey
    ? {
      cls: 'fault',
      text: t(uiLang, missingKey === 'elevenlabs' ? 'settings.chip.noscribekey'
        : missingKey === 'server' ? 'settings.chip.noserver'
        : 'settings.chip.nokey'),
    }
    : apiFault
      ? { cls: 'fault', text: t(uiLang, 'settings.api.chip') }
    : s.paused
      ? { cls: 'paused', text: t(uiLang, 'settings.chip.paused') }
      : recording
        ? { cls: 'live', text: t(uiLang, 'settings.chip.listening') }
        : { cls: 'active', text: t(uiLang, 'settings.chip.active') };

  // ── What the window is showing ──
  // A query shows every group that matches, from every page at once; clearing
  // it puts the page back. So a page is only "on" while nothing is being
  // searched for, and that is also when the rail lights its item.
  const searching = query.trim().length > 0;
  const on = (id: PageId) => searching || page === id;
  const pageNow = PAGES.find((p) => p.id === page) ?? PAGES[0];
  // The first of the record shortcuts is the one the window names.
  const combo = prettyAccel(s.hotkeyToggleRecord[0] ?? '');
  // No binding may belong to two actions. One press and three presses of the
  // same keys are two bindings, so Ctrl+K can start and stop while 2× Ctrl+K
  // cancels, and Mouse 5 can toggle recording while 3× Mouse 5 pauses.
  const usedBy = (self: HotkeyKey) => (accel: string): string | null => {
    const other = (Object.keys(HOTKEY_LABEL) as HotkeyKey[]).find((k) => {
      if (k === self) return false;
      return (s[k] ?? []).some((v) => sameAccelerator(v, accel));
    });
    return other ? t(uiLang, HOTKEY_LABEL[other]) : null;
  };

  // WHERE THE NEXT SENTENCE GOES. Decided from the same facts the host decides
  // from: which model is selected, which vendor that means (the host says, it
  // can see the key), whether the key it needs is there — or, for a model kept
  // here, whether the file and the engine that runs it are both here. A person
  // with an API key and nothing selected, or a local model that was deleted
  // under them, reads a fault instead of finding out mid-sentence.
  const local = isLocalModel(modelName);
  const localRow = local ? models?.find((m) => `local-${m.id}` === modelName) : undefined;
  const modelLabel = local
    ? (localRow?.name ?? modelName.slice('local-'.length))
    : isServerModel(modelName) ? (() => {
      const on = (s.servers ?? []).find((x) => x.id === s.serverId);
      return on ? serverLabel(on) : t(uiLang, 'models.server.name');
    })()
    : (modelInfo?.label ?? modelName);
  let sourceFault = false;
  let sourceLine: string;
  if (!modelName) {
    sourceFault = true; sourceLine = t(uiLang, 'settings.source.nomodel');
  } else if (local) {
    if (models && !localRow) { sourceFault = true; sourceLine = t(uiLang, 'settings.source.nomodel'); }
    else if (localRow && !localRow.installed) { sourceFault = true; sourceLine = t(uiLang, 'settings.source.local.missing', { model: localRow.name }); }
    else if (localRow && !engineReady && localRow.engine !== 'sherpa') { sourceFault = true; sourceLine = t(uiLang, 'settings.source.engine.missing', { model: localRow.name }); }
    else sourceLine = t(uiLang, 'settings.source.local.ready', { model: modelLabel });
  } else if (missingKey) {
    sourceFault = true;
    sourceLine = t(uiLang, missingKey === 'server' ? 'settings.source.noserver' : 'settings.source.nokey', { model: modelLabel });
  } else {
    sourceFault = apiFault;
    sourceLine = t(uiLang, 'settings.source.cloud.ready', { model: modelLabel, status: apiStatusText });
  }

  // The home plate: one headline and one line, chosen by the same order the
  // chip uses — what stops everything first, then what is happening now.
  //
  // A model kept here that is not here any more (deleted, or its engine gone)
  // stops everything as surely as a missing key does. It used to fall through
  // to "Ready", and the first sentence found out otherwise.
  const localFault = local && sourceFault;
  const hero: 'nokey' | 'noserver' | 'nolocal' | 'fault' | 'paused' | 'listening' | 'working' | 'ready' = missingKey
    // A server of one's own is missing an address, not a key.
    ? (missingKey === 'server' ? 'noserver' : 'nokey')
    : localFault ? 'nolocal'
    : apiFault ? 'fault'
    : s.paused ? 'paused'
    : recording ? 'listening'
    : processing ? 'working'
    : 'ready';
  const heroSub = hero === 'fault' ? apiStatusText
    : hero === 'nolocal' ? sourceLine
    : t(uiLang, `home.${hero}.sub`, { combo: COMBO_SLOT });

  const toggleDictation = () => { try { window.spaleVoice.toggleDictation(); } catch { /* noop */ } };

  return (
    <div className="sv-root" data-theme={resolvedTheme}>
      {/* ── The rail: where you are, and where everything else is ── */}
      <aside className="sv-side">
        <div className="sv-brand">
          <span className="sv-brand-tile"><SpaleMark size={17} /></span>
          <span className="sv-brand-word">SpaleVoice</span>
        </div>

        <nav className="sv-nav" aria-label={t(uiLang, 'settings.sections')}>
          {PAGES.map((p) => {
            const label = t(uiLang, p.label);
            const current = !searching && page === p.id;
            return (
              <button
                key={p.id}
                type="button"
                className={`sv-nav-item${current ? ' on' : ''}`}
                aria-current={current ? 'page' : undefined}
                title={label}
                onClick={() => goTo(p.id)}
              >
                <p.icon size={16} aria-hidden="true" />
                <span className="sv-nav-label">{label}</span>
                {p.test && <span className="sv-nav-tag">{t(uiLang, 'agent.test')}</span>}
              </button>
            );
          })}
        </nav>

        <div className="sv-side-foot">
          {/* The single most important fact about the program right now, in
              the corner it never leaves. */}
          <div className={`sv-chip ${chip.cls}`} role="status" title={chip.text}>
            <span className="sv-chip-lamp" />
            <span className="sv-nav-label">{chip.text}</span>
          </div>
        </div>
      </aside>

      <SearchProvider query={query}>
      <main className="sv-main">
        <header className="sv-head">
          <h1 className="sv-page-title">
            {searching
              ? t(uiLang, 'settings.search.results', { query: query.trim() })
              : t(uiLang, pageNow.label)}
          </h1>
          <div className="sv-find">
            <Search size={14} className="sv-find-icon" aria-hidden="true" />
            <input
              ref={searchRef}
              className="sv-find-input"
              type="text"
              value={query}
              placeholder={t(uiLang, 'settings.search')}
              aria-label={t(uiLang, 'settings.search.label')}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => { if (e.key === 'Escape') { setQuery(''); (e.target as HTMLInputElement).blur(); } }}
            />
            {query
              ? (
                <button className="sv-find-clear" aria-label={t(uiLang, 'settings.search.clear')} onClick={() => { setQuery(''); searchRef.current?.focus(); }}>
                  <X size={12} />
                </button>
              )
              : <kbd className="sv-find-key">/</kbd>}
          </div>
        </header>

      <div className="sv-scroll" ref={scrollRef}>
        {/* On the two pages about speaking, where it is the answer to "why does
            nothing happen". On the history list or the licence it would be a red
            banner about something else. */}
        {micPerm === 'denied' && !searching && (page === 'home' || page === 'dictation') && (
          <div className="sv-fault" role="alert">
            <AlertTriangle size={14} />
            <span>
              {t(uiLang, 'settings.mic.blocked')}{' '}
              <button className="sv-link" onClick={() => void probeMics()}>{t(uiLang, 'settings.mic.retry')}</button>.
            </span>
          </div>
        )}

        {/* ══ HOME ═══════════════════════════════════════════════════════════ */}
        {!searching && page === 'home' && (
          <section className={`sv-hero ${hero}`} aria-live="polite">
            <div className="sv-hero-top">
              <div className="sv-hero-text">
                <h2 className="sv-hero-title">{t(uiLang, `home.${hero}`)}</h2>
                <p className="sv-hero-sub">{withCombo(heroSub, combo)}</p>
              </div>
              {hero === 'nokey' || hero === 'noserver' || hero === 'nolocal' || hero === 'fault' ? (
                <button className="sv-talk" onClick={() => goTo('models')}>
                  {hero === 'nolocal' || isServerModel(modelName) ? <Boxes size={15} aria-hidden="true" /> : <KeyRound size={15} aria-hidden="true" />}
                  {' '}{t(uiLang, 'home.fix')}
                </button>
              ) : hero === 'paused' ? (
                <button className="sv-talk" onClick={() => { try { window.spaleVoice.setPaused(false); } catch { /* noop */ } }}>
                  <Play size={15} aria-hidden="true" /> {t(uiLang, 'home.resume')}
                </button>
              ) : (
                <button className={`sv-talk${recording ? ' stop' : ''}`} onClick={toggleDictation} disabled={processing}>
                  {processing
                    ? <span className="sv-proc" aria-hidden="true" />
                    : recording ? <Square size={13} aria-hidden="true" /> : <Mic size={15} aria-hidden="true" />}
                  {recording
                    ? t(uiLang, 'home.stop')
                    : processing ? t(uiLang, 'settings.run.working') : t(uiLang, 'home.start')}
                </button>
              )}
            </div>
            {/* The only colour in the window, and only while audio is arriving:
                each bar is one reading of the microphone, newest on the right. */}
            <div
              className="sv-hero-meter"
              role="meter"
              aria-label={t(uiLang, 'settings.meter.label')}
              aria-valuenow={Math.round(level * 100)}
              aria-valuemin={0}
              aria-valuemax={100}
            >
              <VoiceLine levels={bars} className={recording ? 'live' : undefined} />
            </div>
          </section>
        )}

        {on('home') && (
          <Section label={t(uiLang, 'home.quick')}>
            <Row
              label={t(uiLang, 'settings.dictation.label')}
              desc={langHint(uiLang, effectiveLang(modelName, s.serverModel ?? '', s.language))}
              keywords="language languages auto detect chinese mandarin serbian english german russian jezik jezici kineski srpski engleski 语言"
              stacked
            >
              <LanguagePicker
                lang={uiLang}
                value={s.language}
                model={modelName}
                serverModel={s.serverModel ?? ''}
                modelLabel={modelLabel}
                onChange={(v) => void patch({ language: v })}
              />
            </Row>
            <Row
              label={t(uiLang, 'settings.mic.label')}
              desc={t(uiLang, 'settings.mic.desc')}
              keywords="mic input device"
            >
              <select className="sv-select" value={s.micId} onChange={(e) => void patch({ micId: e.target.value })}>
                <option value="">{t(uiLang, 'settings.mic.default')}</option>
                {/* Chromium reports the same physical microphone three times: once
                    under its own id, and again as the aliases "default" and
                    "communications" that follow whatever Windows currently calls
                    the default device. Listing all three offers one microphone as
                    three choices, two of which mean the same thing as the entry
                    above — so the aliases are dropped and "System default" is the
                    single way to say "whatever Windows is using". */}
                {mics
                  .filter((m) => m.deviceId !== 'default' && m.deviceId !== 'communications')
                  .map((m) => (
                    <option key={m.deviceId} value={m.deviceId}>
                      {m.label || t(uiLang, 'settings.mic.unnamed', { id: m.deviceId.slice(0, 6) })}
                    </option>
                  ))}
              </select>
            </Row>
            {/* A readout, not a second model picker: the choice itself lives on
                the Models page with the keys it depends on. Left out of search
                results, where the real row answers instead. */}
            {!searching && (
              <Row
                label={t(uiLang, 'settings.stat.model')}
                desc={<span className={sourceFault ? 'sv-row-fault' : undefined}>{sourceFault ? sourceLine : modelLabel}</span>}
              >
                <button className="sv-btn" onClick={() => goTo('models')}>{t(uiLang, 'home.model.change')}</button>
              </Row>
            )}
          </Section>
        )}

        {!searching && page === 'home' && (
          <section className="sv-sec">
            <div className="sv-sec-head">
              <h2 className="sv-sec-label">{t(uiLang, 'home.recent')}</h2>
              {history.length > 0 && (
                <button className="sv-link sv-sec-aside" onClick={() => goTo('history')}>{t(uiLang, 'home.recent.all')}</button>
              )}
            </div>
            <div className="sv-sec-body">
              {history.length === 0 ? (
                <p className="sv-none">{t(uiLang, 'home.recent.empty')}</p>
              ) : (
                <ul className="sv-hist flat">
                  {history.slice(0, 3).map((h) => (
                    <li key={h.id} className="sv-hist-item">
                      <div className="sv-hist-main">
                        <p className="sv-hist-text">{h.text}</p>
                        <div className="sv-hist-meta">{humanizeTime(uiLang, h.ts)}</div>
                      </div>
                      <div className="sv-hist-actions">
                        <button className="sv-icon-btn" title={t(uiLang, 'settings.history.copy')} aria-label={t(uiLang, 'settings.history.copy')} onClick={() => void copyHistory(h)}>
                          {copiedId === h.id ? <Check size={13} /> : <Copy size={13} />}
                        </button>
                      </div>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </section>
        )}

        {/* ══ DICTATION ══════════════════════════════════════════════════════ */}
        {on('dictation') && (
          <>
        <Section label={t(uiLang, 'sec.input')}>
          <Row
            label={t(uiLang, 'settings.sensitivity.label')}
            desc={t(uiLang, 'settings.sensitivity.desc')}
            stacked
          >
            <Segmented value={s.micSensitivity} options={sensitivityModes(uiLang)} onChange={(v) => void patch({ micSensitivity: v })} />
          </Row>
          <Row label={t(uiLang, 'settings.recording.label')} desc={t(uiLang, 'settings.recording.desc')} stacked>
            <Segmented value={s.recordingMode} options={recordingModes(uiLang)} onChange={(v) => void patch({ recordingMode: v })} />
            <p className="sv-seg-hint">{recordingModeHint(uiLang, s.recordingMode)}</p>
          </Row>
          <Row label={t(uiLang, 'settings.autostop.label')} desc={t(uiLang, 'settings.autostop.desc')} stacked>
            <Segmented
              value={String(s.autoStopSeconds)}
              options={autostopModes(uiLang)}
              onChange={(v) => void patch({ autoStopSeconds: Number(v) })}
            />
          </Row>
        </Section>

        <Section label={t(uiLang, 'sec.accuracy')}>
          <Row
            label={t(uiLang, 'settings.vocabulary.label')}
            desc={t(uiLang, 'settings.vocabulary.desc')}
            stacked
          >
            <textarea
              className="sv-input sv-textarea"
              rows={3}
              spellCheck={false}
              placeholder="SpaleStudio, GitHub, Kruševac, node-pty"
              value={vocabDraft}
              onChange={(e) => { vocabDirty.current = true; setVocabDraft(e.target.value); }}
              onBlur={() => {
                vocabDirty.current = false;
                if (vocabDraft !== (s.customVocabulary ?? '')) void patch({ customVocabulary: vocabDraft });
              }}
            />
          </Row>
          <SwitchRow
            label={t(uiLang, 'settings.context.label')}
            desc={t(uiLang, 'settings.context.desc')}
            checked={s.contextCarryover}
            onChange={(v) => void patch({ contextCarryover: v })}
          />
          <Row
            label={t(uiLang, 'settings.noise.label')}
            desc={t(uiLang, 'settings.noise.desc')}
            stacked
          >
            <Segmented value={s.noiseSuppression} options={noiseModes(uiLang)} onChange={(v) => void patch({ noiseSuppression: v })} />
            <p className="sv-seg-hint">{noiseModeHint(uiLang, s.noiseSuppression)}</p>
          </Row>
          <SwitchRow
            label={t(uiLang, 'settings.pcsound.label')}
            desc={t(uiLang, 'settings.pcsound.desc')}
            checked={s.removePcSound}
            onChange={(v) => void patch({ removePcSound: v })}
          />
        </Section>
          </>
        )}

        {/* ══ TEXT ═══════════════════════════════════════════════════════════ */}
        {on('text') && (
          <>
        <Section label={t(uiLang, 'sec.output')}>
          <Row label={t(uiLang, 'settings.output.label')} desc={t(uiLang, 'settings.output.desc')} stacked>
            <Segmented value={s.outputMode} options={outputModes(uiLang)} onChange={(v) => void patch({ outputMode: v })} />
            <p className="sv-seg-hint">{outputModeHint(uiLang, s.outputMode)}</p>
          </Row>
          <SwitchRow
            label={t(uiLang, 'settings.fillers.label')}
            desc={t(uiLang, 'settings.fillers.desc')}
            checked={s.removeFillers}
            onChange={(v) => void patch({ removeFillers: v })}
          />
          {s.removeFillers && !query.trim() && (() => {
            const words = s.fillerWords ?? [];
            const add = (raw: string) => {
              const fresh = raw.split(/[,\n]/).map((w) => w.trim()).filter(Boolean)
                .filter((w) => !words.some((x) => x.toLowerCase() === w.toLowerCase()));
              setFillDraft('');
              if (fresh.length) void patch({ fillerWords: [...words, ...fresh] });
            };
            return (
              <div className="sv-fill">
                <div className="sv-fill-line">
                  <div className="sv-fill-text">
                    <span className="sv-fill-label">{t(uiLang, 'settings.fillers.stock')}</span>
                    <span className="sv-fill-sample">{t(uiLang, 'settings.fillers.stock.sample')}</span>
                  </div>
                  <Switch
                    checked={s.fillerStock ?? true}
                    onChange={(v) => void patch({ fillerStock: v })}
                    aria-label={t(uiLang, 'settings.fillers.stock')}
                  />
                </div>
                <div className="sv-fill-line top">
                  <span className="sv-fill-label">{t(uiLang, 'settings.fillers.own')}</span>
                  <div className="sv-tags" onClick={(e) => (e.currentTarget.querySelector('input') as HTMLInputElement | null)?.focus()}>
                    {words.map((w) => (
                      <span key={w} className="sv-tag">
                        {w}
                        <button
                          type="button"
                          aria-label={t(uiLang, 'settings.fillers.remove', { word: w })}
                          title={t(uiLang, 'settings.fillers.remove', { word: w })}
                          onClick={(e) => { e.stopPropagation(); void patch({ fillerWords: words.filter((x) => x !== w) }); }}
                        ><X size={11} /></button>
                      </span>
                    ))}
                    <input
                      className="sv-tag-input"
                      value={fillDraft}
                      spellCheck={false}
                      placeholder={t(uiLang, 'settings.fillers.add')}
                      aria-label={t(uiLang, 'settings.fillers.add')}
                      onChange={(e) => {
                        const v = e.target.value;
                        if (/[,\n]/.test(v)) add(v); else setFillDraft(v);
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') { e.preventDefault(); add(fillDraft); }
                        else if (e.key === 'Backspace' && !fillDraft && words.length) {
                          void patch({ fillerWords: words.slice(0, -1) });
                        }
                      }}
                      onBlur={() => { if (fillDraft.trim()) add(fillDraft); }}
                    />
                  </div>
                </div>
              </div>
            );
          })()}
          {/* Shown as "No punctuation", so on means the marks go; the setting
              underneath is still `autoPunctuation` (true = keep them), so every
              saved config keeps meaning what it meant. */}
          <SwitchRow
            label={t(uiLang, 'settings.punctuation.label')}
            desc={t(uiLang, 'settings.punctuation.desc')}
            keywords="punctuation comma period full stop question mark quotes interpunkcija zarez tacka upitnik navodnici 标点 逗号 句号 问号"
            checked={!s.autoPunctuation}
            onChange={(v) => void patch({ autoPunctuation: !v })}
          />
          <SwitchRow label={t(uiLang, 'settings.enter.label')} desc={t(uiLang, 'settings.enter.desc')} checked={s.pressEnterAfter} onChange={(v) => void patch({ pressEnterAfter: v })} />
          <SwitchRow label={t(uiLang, 'settings.space.label')} desc={t(uiLang, 'settings.space.desc')} checked={s.addSpaceAfter} onChange={(v) => void patch({ addSpaceAfter: v })} />
          <SwitchRow label={t(uiLang, 'settings.notify.label')} desc={t(uiLang, 'settings.notify.desc')} checked={s.desktopNotification} onChange={(v) => void patch({ desktopNotification: v })} />
        </Section>

        {/* Both chimes and their level live together, because "turn that off"
            and "turn that down" are the same thought arriving a second apart.
            Every control here plays what it just changed — nobody should have
            to start a dictation to find out what they have agreed to hear. */}
        <Section
          label={t(uiLang, 'sec.sound')}
          keywords="chime cue beep audio volume loud quiet mute zvuk ton jacina glasnoca tisina 声音 音量"
        >
          <SwitchRow
            label={t(uiLang, 'settings.sound.record.label')}
            desc={t(uiLang, 'settings.sound.record.desc')}
            keywords="record start stop snimanje"
            checked={s.soundOnRecord}
            onChange={(v) => { if (v) playCue('start'); void patch({ soundOnRecord: v }); }}
          />
          <SwitchRow
            label={t(uiLang, 'settings.sound.insert.label')}
            desc={t(uiLang, 'settings.sound.insert.desc')}
            keywords="insert typed confirm umetanje"
            checked={s.soundOnInsert}
            onChange={(v) => { if (v) playCue('confirm'); void patch({ soundOnInsert: v }); }}
          />
          <Row
            label={t(uiLang, 'settings.sound.cue.label')}
            desc={t(uiLang, 'settings.sound.cue.desc')}
            keywords="sound cue chime family voice zvuk melodija 声音"
            stacked
          >
            <Segmented
              value={s.cueSound}
              options={cueSounds(uiLang)}
              onChange={(v) => {
                // Set the family FIRST, then play — otherwise the preview is the
                // sound being replaced, which reads as the control not working.
                setCuePack(v);
                playCue('start');
                void patch({ cueSound: v });
              }}
            />
            <p className="sv-seg-hint">{cueSoundHint(uiLang, s.cueSound)}</p>
          </Row>
          <Row
            label={t(uiLang, 'settings.sound.volume.label')}
            desc={t(uiLang, s.soundOnRecord || s.soundOnInsert
              ? 'settings.sound.volume.desc'
              : 'settings.sound.volume.desc.off')}
            stacked
            keywords="volume level loud quiet jacina glasnoca 音量"
          >
            <Slider
              value={s.soundVolume}
              min={0.05}
              max={1}
              step={0.05}
              ticks={[0.25, 0.5, 0.75]}
              onChange={(v) => { previewVolume(v); void patch({ soundVolume: v }); }}
              readout={`${Math.round(s.soundVolume * 100)}%`}
              ariaLabel={t(uiLang, 'settings.sound.volume.aria')}
            />
          </Row>
        </Section>
          </>
        )}

        {/* ══ MODELS ═════════════════════════════════════════════════════════ */}
        {/* One question, and the answer for the model that was picked: see
            ModelPicker. The heading is the question; the page title above it
            already says "Models". */}
        {on('models') && (
        <Section
          label={t(uiLang, 'models.question')}
          aside={(
            <span className={sourceFault ? 'sv-row-fault' : undefined}>
              {t(uiLang, 'models.state.inuse')}: {modelLabel}
            </span>
          )}
          keywords={[
            'model transcription cloud local offline whisper parakeet cohere download api key openai',
            'own server self-hosted address url endpoint openai-compatible',
            'elevenlabs scribe gpt credentials token privacy prepis kljuc ključ lokalno preuzmi privatnost oblak adresa',
            '模型 本地 云端 密钥 下载 服务器 地址',
            ...CLOUD_MODELS.map((m) => m.label),
            ...(models ?? []).map((m) => m.name),
          ].join(' ')}
        >
          <ModelPicker
            lang={uiLang}
            dictationLang={s.language}
            inUse={modelName}
            picked={pickedModel}
            onPick={setPickedModel}
            cfg={cfg}
            serverUrl={s.serverUrl ?? ''}
            serverModel={s.serverModel ?? ''}
            servers={s.servers ?? []}
            serverId={s.serverId ?? ''}
            onServer={patch}
            models={models}
            sys={sys}
            scan={scan}
            onScan={() => void window.spaleVoice.modelsScan().then(() => window.spaleVoice.modelsScanStatus()).then(setScan).catch(() => { /* an old host */ })}
            refreshConfig={refreshConfig}
            flash={flash}
          />
        </Section>
        )}

        {/* ══ SHORTCUTS ══════════════════════════════════════════════════════ */}
        {on('shortcuts') && (
        <Section label={t(uiLang, 'sec.hotkeys')} plain>
          {!searching && (s.hotkeyProfiles?.length ?? 0) > 0 && (
            <ProfileTabs
              lang={uiLang}
              profiles={s.hotkeyProfiles}
              activeId={s.hotkeyProfileId}
              onSwitch={(id) => void profileOp('switch', id)}
              onAdd={addProfile}
              onRename={(id, name) => void profileOp('rename', id, name)}
              onRemove={(id) => void profileOp('remove', id)}
            />
          )}
          <Row
            label={t(uiLang, 'settings.hotkey.record.label')}
            desc={t(uiLang, 'settings.hotkey.record.desc')}
            keywords="hotkey shortcut mouse button mouse4 mouse5 side thumb middle click several more another add precica tastatura mis dugme bocno vise dodaj 鼠标 快捷键 多个"
          >
            <HotkeyList lang={uiLang} values={s.hotkeyToggleRecord} usedBy={usedBy('hotkeyToggleRecord')} onChange={(next) => setHotkeys('hotkeyToggleRecord', next)} />
          </Row>
          <Row label={t(uiLang, 'settings.hotkey.bubble.label')} desc={t(uiLang, 'settings.hotkey.bubble.desc')}>
            <HotkeyList lang={uiLang} values={s.hotkeyToggleCloud} usedBy={usedBy('hotkeyToggleCloud')} onChange={(next) => setHotkeys('hotkeyToggleCloud', next)} />
          </Row>
          <Row label={t(uiLang, 'settings.hotkey.pause.label')} desc={t(uiLang, 'settings.hotkey.pause.desc')}>
            <HotkeyList lang={uiLang} values={s.hotkeyPauseResume} usedBy={usedBy('hotkeyPauseResume')} onChange={(next) => setHotkeys('hotkeyPauseResume', next)} />
          </Row>
          <Row
            label={t(uiLang, 'settings.hotkey.cancel.label')}
            desc={t(uiLang, 'settings.hotkey.cancel.desc')}
            keywords="cancel escape esc discard throw away undo otkazi ponisti prekid odustani 取消"
          >
            <HotkeyList lang={uiLang} values={s.hotkeyCancel} usedBy={usedBy('hotkeyCancel')} onChange={(next) => setHotkeys('hotkeyCancel', next)}>
              {/* Escape cannot be pressed into a field — pressing it there means
                  "stop capturing" — so the way to it is a link. */}
              {!s.hotkeyCancel.includes('Escape') && (
                <button type="button" className="sv-link sv-hotkey-reset" onClick={() => void setHotkeys('hotkeyCancel', [...s.hotkeyCancel, 'Escape'])}>{t(uiLang, 'settings.hotkey.escape')}</button>
              )}
            </HotkeyList>
          </Row>
        </Section>
        )}

        {/* ══ AI CONTROL ═════════════════════════════════════════════════════ */}
        {on('agent') && (
          <AgentPage
            lang={uiLang}
            s={s}
            patch={patch}
            shortcut={(key) => <HotkeyList lang={uiLang} values={s[key]} usedBy={usedBy(key)} onChange={(next) => setHotkeys(key, next)} />}
          />
        )}

        {/* ══ BUBBLE ═════════════════════════════════════════════════════════ */}
        {on('bubble') && (
        <Section label={t(uiLang, 'sec.bubble')} plain>
          <SwitchRow label={t(uiLang, 'settings.bubble.show.label')} desc={t(uiLang, 'settings.bubble.show.desc')} checked={s.cloudEnabled} onChange={onCloudEnabled} />
          <SwitchRow label={t(uiLang, 'settings.bubble.ontop.label')} desc={t(uiLang, 'settings.bubble.ontop.desc')} checked={s.cloudAlwaysOnTop} onChange={(v) => void patch({ cloudAlwaysOnTop: v })} />
          <SwitchRow label={t(uiLang, 'settings.bubble.autohide.label')} desc={t(uiLang, 'settings.bubble.autohide.desc')} checked={s.cloudAutoHide} onChange={(v) => void patch({ cloudAutoHide: v })} />
          <Row
            label={t(uiLang, 'settings.bubble.size.label')}
            desc={t(uiLang, 'settings.bubble.size.desc')}
            stacked
            keywords="size scale small medium large custom slider velicina mali srednji veliki 大小"
          >
            <div className="sv-sizeset">
              <Segmented value={sizeToSeg(s.cloudSize)} options={sizeModes(uiLang)} onChange={(v) => void patch({ cloudSize: segToSize(v) })} />
              <Slider
                value={s.cloudSize}
                min={0.75}
                max={1.5}
                step={0.05}
                ticks={[SIZE_SMALL, SIZE_MEDIUM, SIZE_LARGE]}
                onChange={(v) => void patch({ cloudSize: v })}
                readout={`${bubblePx(s.cloudSize)} px`}
                ariaLabel={t(uiLang, 'settings.bubble.size.aria')}
              />
            </div>
          </Row>
          <Row
            label={t(uiLang, 'settings.screen.label')}
            desc={t(uiLang, displays.length > 1 ? 'settings.screen.desc.many' : 'settings.screen.desc')}
            stacked
          >
            <select
              className="sv-select"
              value={typeof s.cloudDisplay === 'number' ? String(s.cloudDisplay) : s.cloudDisplay}
              onChange={(e) => {
                const v = e.target.value;
                const next: CloudDisplay = v === 'primary' || v === 'cursor' ? v : Number(v);
                const key = typeof next === 'number'
                  ? (() => { const d = displays.find((x) => x.id === next); return d ? `${d.bounds.x},${d.bounds.y},${d.bounds.width},${d.bounds.height}` : ''; })()
                  : '';
                void patch({ cloudDisplay: next, cloudDisplayKey: key });
              }}
            >
              <option value="primary">{t(uiLang, 'settings.screen.primary')}</option>
              <option value="cursor">{t(uiLang, 'settings.screen.cursor')}</option>
              {displays.map((d, i) => (
                <option key={d.id} value={String(d.id)}>{displayLabel(uiLang, d, i)}</option>
              ))}
            </select>
          </Row>
          <Row label={t(uiLang, 'settings.position.label')} desc={t(uiLang, 'settings.position.desc')}>
            <select className="sv-select" value={s.cloudPosition} onChange={(e) => void patch({ cloudPosition: e.target.value as CloudPosition })}>
              {cloudPositions(uiLang).map((p) => <option key={p.value} value={p.value}>{p.label}</option>)}
            </select>
          </Row>
          <Row label={t(uiLang, 'settings.position.reset.label')} desc={t(uiLang, 'settings.position.reset.desc')}>
            <button className="sv-btn" onClick={() => { try { window.spaleVoice.resetCloudPosition(); } catch { /* noop */ } }}>
              <RotateCcw size={12} /> {t(uiLang, 'action.reset')}
            </button>
          </Row>
        </Section>
        )}

        {/* ══ HISTORY ════════════════════════════════════════════════════════ */}
        {on('history') && (
        <Section label={t(uiLang, 'sec.history')} plain>
          <SwitchRow label={t(uiLang, 'settings.history.save.label')} desc={t(uiLang, 'settings.history.save.desc')} checked={s.saveHistory} onChange={(v) => void patch({ saveHistory: v })} />
          {history.length === 0 ? (
            <p className="sv-none">{t(uiLang, 'settings.history.empty')}</p>
          ) : (
            <>
              {/* One line an entry, so a long history stays a list you can
                  scan; a click opens the whole of one entry. */}
              <ul className="sv-hist compact">
                {history.map((h) => (
                  <li key={h.id} className={`sv-hist-item${openHist === h.id ? ' open' : ''}`}>
                    <button
                      type="button"
                      className="sv-hist-main"
                      aria-expanded={openHist === h.id}
                      title={t(uiLang, 'settings.history.chars', { count: h.chars })}
                      onClick={() => setOpenHist((v) => (v === h.id ? null : h.id))}
                    >
                      <span className="sv-hist-text">{h.text}</span>
                      <span className="sv-hist-meta">{humanizeTime(uiLang, h.ts)}</span>
                    </button>
                    <div className="sv-hist-actions">
                      <button className="sv-icon-btn" title={t(uiLang, 'settings.history.copy')} aria-label={t(uiLang, 'settings.history.copy')} onClick={() => void copyHistory(h)}>
                        {copiedId === h.id ? <Check size={13} /> : <Copy size={13} />}
                      </button>
                      <button className="sv-icon-btn danger" title={t(uiLang, 'settings.history.delete')} aria-label={t(uiLang, 'settings.history.delete')} onClick={() => void deleteHistory(h.id)}>
                        <Trash2 size={13} />
                      </button>
                    </div>
                  </li>
                ))}
              </ul>
              <button className="sv-btn danger full" onClick={() => void clearHistory()}><Trash2 size={12} /> {t(uiLang, 'settings.history.clearall')}</button>
            </>
          )}
        </Section>
        )}

        {/* ══ APP ════════════════════════════════════════════════════════════ */}
        {on('app') && (
          <>
        <Section label={t(uiLang, 'sec.app')} plain>
          <Row
            label={t(uiLang, 'settings.uiLanguage')}
            desc={t(uiLang, 'settings.uiLanguage.desc')}
            keywords="language jezik interface 语言 srpski english chinese"
          >
            <Segmented
              value={uiLang}
              options={UI_LANGS.map((l) => ({ value: l, label: UI_LANG_ENDONYM[l] }))}
              onChange={(v) => void patch({ uiLanguage: v })}
              compact
            />
          </Row>
          <Row label={t(uiLang, 'settings.theme.label')} desc={t(uiLang, 'settings.theme.desc')}>
            <Segmented value={s.theme} options={themeModes(uiLang)} onChange={(v) => void patch({ theme: v })} compact />
          </Row>
          <SwitchRow label={t(uiLang, 'settings.startup.label')} desc={t(uiLang, 'settings.startup.desc')} checked={s.startOnStartup} onChange={(v) => void patch({ startOnStartup: v })} />
          <SwitchRow label={t(uiLang, 'settings.minimized.label')} desc={t(uiLang, 'settings.minimized.desc')} checked={s.launchMinimized} onChange={(v) => void patch({ launchMinimized: v })} />
          <SwitchRow
            label={t(uiLang, 'settings.splash.label')}
            desc={t(uiLang, 'settings.splash.desc')}
            checked={s.showSplash}
            onChange={(v) => void patch({ showSplash: v })}
          />
          <SwitchRow label={t(uiLang, 'settings.fullscreen.label')} desc={t(uiLang, 'settings.fullscreen.desc')} checked={s.pauseOnFullscreen} onChange={(v) => void patch({ pauseOnFullscreen: v })} />
          <Row
            label={t(uiLang, 'settings.counter.label')}
            desc={
              !usage || usage.segments === 0
                ? t(uiLang, 'settings.counter.empty')
                : t(uiLang, 'settings.counter.summary', {
                    count: usage.segments,
                    duration: humanizeDuration(usage.seconds),
                    cost: usage.cost > 0
                      ? t(uiLang, 'settings.counter.cost', { amount: `$${usage.cost.toFixed(usage.cost < 1 ? 3 : 2)}` })
                      : t(uiLang, 'settings.counter.nocost'),
                    date: new Date(usage.since).toLocaleDateString(),
                  })
            }
          >
            <button className="sv-btn" onClick={() => void resetUsage()}><RotateCcw size={12} /> {t(uiLang, 'settings.counter.reset')}</button>
          </Row>
          <VersionRow
            version={version}
            lang={uiLang}
            label={t(uiLang, 'settings.version.label')}
            keywords="check for updates version upgrade nova verzija proveri azuriranja ažuriranja 检查更新 更新 版本"
          />
          <Row label={t(uiLang, 'settings.quit.label')} desc={t(uiLang, 'settings.quit.desc')}>
            <button className="sv-btn danger" onClick={() => { try { window.spaleVoice.quit(); } catch { /* noop */ } }}>
              <Power size={12} /> {t(uiLang, 'action.quit')}
            </button>
          </Row>
        </Section>

          </>
        )}

        {searching && noResults && (
          <p className="sv-none">{t(uiLang, 'settings.search.empty', { query: query.trim() })}</p>
        )}
      </div>
      </main>
      </SearchProvider>

      {toast && <div className={`sv-toast ${toast.kind}`}>{toast.msg}</div>}
    </div>
  );
};

/** A sentence with the hotkey in it, the hotkey drawn as the key it is. The
 *  catalogue owns the sentence — word order differs in every language — so it
 *  is translated around a marker and the marker is replaced here. */
function withCombo(sentence: string, combo: string): React.ReactNode {
  const at = sentence.indexOf(COMBO_SLOT);
  if (at < 0) return sentence;
  return (
    <>
      {sentence.slice(0, at)}
      <kbd className="sv-kbd">{combo}</kbd>
      {sentence.slice(at + COMBO_SLOT.length)}
    </>
  );
}
