// ─── Hotkey accelerators (SHARED) ─────────────────────────────────────────────
// Electron's globalShortcut speaks keyboard accelerators. SpaleVoice extends
// that vocabulary with mouse buttons — "Mouse4", "Control+Mouse3" — which
// globalShortcut knows nothing about, so main routes anything matching
// isMouseAccelerator() to its own watcher (src/main/mouse-hotkeys.ts) instead.
//
// Both ends parse and print the strings through this file, so a binding
// captured in Settings and a binding registered in main can never disagree
// about what it means.

/** The mouse buttons that may appear in an accelerator, in the numbering people
 *  already use for their mice. Mouse1 — the left button — is deliberately
 *  absent: it is how a person operates the computer, and no setting may take
 *  it away from them. */
export const MOUSE_BUTTONS = ['Mouse2', 'Mouse3', 'Mouse4', 'Mouse5'] as const;
export type MouseButton = (typeof MOUSE_BUTTONS)[number];

/** Right and middle click do a job in every program on the machine, so they
 *  bind only with a modifier held. Mouse4/Mouse5 are the spare side buttons —
 *  the whole point of this feature — and bind bare. */
const NEEDS_MODIFIER = new Set<string>(['Mouse2', 'Mouse3']);

export const MOUSE_LABELS: Record<MouseButton, string> = {
  Mouse2: 'Right click',
  Mouse3: 'Middle click',
  Mouse4: 'Mouse 4',
  Mouse5: 'Mouse 5',
};

export type Modifier = 'Control' | 'Alt' | 'Shift' | 'Super';

/** Settings only ever writes the four canonical names, but config.json is a
 *  text file somebody can edit, so the aliases Electron accepts are understood
 *  too rather than silently turning a binding into "not a hotkey". */
const MODIFIER_ALIASES: Record<string, Modifier> = {
  control: 'Control', ctrl: 'Control', commandorcontrol: 'Control', cmdorctrl: 'Control',
  alt: 'Alt', option: 'Alt', altgr: 'Alt',
  shift: 'Shift',
  super: 'Super', meta: 'Super', cmd: 'Super', command: 'Super',
};

export interface ParsedAccelerator {
  /** Canonical, de-duplicated, in the order Settings writes them. */
  mods: Modifier[];
  /** The tail — a key name for globalShortcut, or a MouseButton for us. */
  key: string;
  /** How many quick presses it takes: 1 for an ordinary binding. Written as
   *  a leading `3x+…`; `Double+…` (how 1.15.23 wrote 2) still reads. */
  presses: number;
}

/** How close together presses have to be to count as one 2×, 3×… press —
 *  the same window the host listens with (hotkeys.rs, PRESS_WINDOW). */
export const PRESS_WINDOW_MS = 400;

/** A leading segment that says how many presses, or null if it is not one. */
function pressesFrom(part: string | undefined): number | null {
  const p = (part ?? '').toLowerCase();
  if (p === 'double') return 2;
  if (p === 'triple') return 3;
  const m = /^(\d+)x$/.exec(p);
  const n = m ? Number(m[1]) : 0;
  return n >= 1 ? n : null;
}

export function parseAccelerator(accel: string): ParsedAccelerator | null {
  const parts = (accel || '').split('+').map((p) => p.trim()).filter(Boolean);
  const counted = pressesFrom(parts[0]);
  if (counted !== null) parts.shift();
  if (!parts.length) return null;
  const key = parts.pop() as string;
  const mods: Modifier[] = [];
  for (const p of parts) {
    const m = MODIFIER_ALIASES[p.toLowerCase()];
    if (!m) return null;              // an unknown lead segment is not an accelerator
    if (!mods.includes(m)) mods.push(m);
  }
  return { mods, key, presses: counted ?? 1 };
}

/** How many quick presses a binding takes; 1 for an ordinary one. */
export function pressesOf(accel: string): number {
  return parseAccelerator(accel)?.presses ?? 1;
}

/** The same keys, pressed `n` times ("Mouse5", 3 → "3x+Mouse5"). */
export function withPresses(accel: string, n: number): string {
  const parts = (accel || '').split('+').map((p) => p.trim()).filter(Boolean);
  if (pressesFrom(parts[0]) !== null) parts.shift();
  const base = parts.join('+');
  return n > 1 ? `${n}x+${base}` : base;
}

/** Whether two accelerators press the same keys or button, however each was
 *  spelled — "Control+Alt+K", "Alt+Ctrl+K" and "CmdOrCtrl+Alt+k" all do —
 *  and however many times. */
export function sameKeys(a: string, b: string): boolean {
  const pa = parseAccelerator(a);
  const pb = parseAccelerator(b);
  if (!pa || !pb) return a === b;
  return pa.key.toLowerCase() === pb.key.toLowerCase()
    && pa.mods.length === pb.mods.length
    && pa.mods.every((m) => pb.mods.includes(m));
}

/** Whether two accelerators are the same binding: the same keys, pressed the
 *  same number of times. One press and three presses of a button are two
 *  bindings, and may belong to two actions. No binding may belong to two. */
export function sameAccelerator(a: string, b: string): boolean {
  return sameKeys(a, b) && pressesOf(a) === pressesOf(b);
}

function isMouseKey(key: string): key is MouseButton {
  return (MOUSE_BUTTONS as readonly string[]).includes(key);
}

/** Whether main should hand this binding to the mouse watcher instead of
 *  globalShortcut. */
export function isMouseAccelerator(accel: string): boolean {
  const p = parseAccelerator(accel);
  return !!p && isMouseKey(p.key);
}

/** null when the binding is usable, otherwise the reason — one sentence, the
 *  same one Settings shows and main logs. */
export function mouseAcceleratorProblem(accel: string): string | null {
  const p = parseAccelerator(accel);
  if (!p || !isMouseKey(p.key)) return 'That is not a mouse button.';
  if (NEEDS_MODIFIER.has(p.key) && !p.mods.length) {
    return `${MOUSE_LABELS[p.key]} needs a modifier (Ctrl, Alt, Shift or ⌘) — on its own it would fire every time you used the mouse.`;
  }
  return null;
}

/** A DOM MouseEvent.button number → the name we bind. Null for the left button
 *  and for anything past the fifth, which no accelerator may name. */
export function mouseButtonFromEvent(button: number): MouseButton | null {
  switch (button) {
    case 1: return 'Mouse3';   // middle
    case 2: return 'Mouse2';   // right
    case 3: return 'Mouse4';   // back / side 1
    case 4: return 'Mouse5';   // forward / side 2
    default: return null;      // 0 is the left button
  }
}

/** Build an accelerator from a mouse button plus whichever modifiers were held
 *  when it went down. Returns null if that combination is not bindable. */
export function mouseAccelerator(button: MouseButton, mods: { ctrl?: boolean; alt?: boolean; shift?: boolean; meta?: boolean }): string | null {
  const parts: string[] = [];
  if (mods.ctrl) parts.push('Control');
  if (mods.alt) parts.push('Alt');
  if (mods.shift) parts.push('Shift');
  if (mods.meta) parts.push('Super');
  const accel = [...parts, button].join('+');
  return mouseAcceleratorProblem(accel) ? null : accel;
}

/** Pretty an accelerator for display (Control → Ctrl, Mouse4 → Mouse 4). */
export function prettyAccelerator(accel: string): string {
  if (!accel) return '—';
  const p = parseAccelerator(accel);
  if (!p) return accel;
  const mods = p.mods.map((m) => (m === 'Control' ? 'Ctrl' : m === 'Super' ? '⌘/Win' : m));
  const key = isMouseKey(p.key) ? MOUSE_LABELS[p.key] : p.key;
  return (p.presses > 1 ? `${p.presses}× ` : '') + [...mods, key].join(' + ');
}
