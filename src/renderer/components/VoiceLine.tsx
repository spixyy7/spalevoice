import React from 'react';

// ─── The voice line ──────────────────────────────────────────────────────────
// A row of bars, each as tall as one moment of sound. It is the one drawing
// SpaleVoice owns, and it appears in two places with one meaning — what was
// heard, left to right:
//
//   • on the settings home it is the live microphone level, the newest sample
//     on the right, flat while nobody is speaking;
//   • on the launch plate it is a fixed phrase and the PROGRESS: `lit` bars are
//     drawn in ink, the rest in the rule colour, and the count only moves when
//     the host reports a real phase.
//
// Styling lives in global.css (.sv-vline) because both windows use it; each
// surface adds its own colours through `className`.

export const VoiceLine: React.FC<{
  /** One value per bar, 0..1. */
  levels: ReadonlyArray<number>;
  /** How many bars, from the left, count as done. Omit for a live line. */
  lit?: number;
  className?: string;
}> = ({ levels, lit, className }) => (
  <div className={`sv-vline${className ? ` ${className}` : ''}`} aria-hidden="true">
    {levels.map((h, i) => (
      <i
        key={i}
        className={lit !== undefined && i < lit ? 'on' : undefined}
        style={{ ['--h' as string]: h.toFixed(3), ['--i' as string]: i } as React.CSSProperties}
      />
    ))}
  </div>
);

/** The phrase the launch plate draws: two words, a breath between them. Fixed
 *  numbers rather than a formula, so the shape was chosen and does not change
 *  with a refactor of some envelope function. */
export const LAUNCH_PHRASE: ReadonlyArray<number> = [
  0.10, 0.22, 0.46, 0.78, 0.94, 0.70, 0.52, 0.66, 0.86, 0.60, 0.34, 0.18,
  0.08, 0.06,
  0.14, 0.38, 0.72, 1.00, 0.82, 0.56, 0.74, 0.90, 0.64, 0.42, 0.58, 0.36,
  0.20, 0.12, 0.08, 0.05,
];
