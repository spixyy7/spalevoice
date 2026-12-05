import React from 'react';

/**
 * The live level meter — and the only thing in the product painted in the
 * signal colour, because it is the only thing showing sound actually entering
 * the machine.
 *
 * `level` (0..1) drives the bar heights in real time through a fixed per-bar
 * amplitude profile, so the row peaks in the middle the way a spectrum does.
 * Nothing here runs on a timer: the bars used to also "breathe" on an infinite
 * keyframe, which meant a silent room still looked like it was being recorded.
 * At level 0 the row sits flat at its resting height and stays there; movement
 * only ever means the NUMBER changed.
 */

/** Height at silence, as a fraction of the meter. Not zero: a meter that
 *  disappears reads as a dead input rather than a quiet one. */
const REST = 0.22;

export const EqualizerBars: React.FC<{
  level: number;
  active: boolean;
  bars?: number;
  variant?: 'bar' | 'wave';
}> = ({ level, active, bars = 6, variant = 'wave' }) => {
  const profile = bars >= 6
    ? [0.5, 0.74, 0.95, 1, 0.72, 0.46]
    : [0.58, 0.82, 1, 0.82, 0.58];
  const lvl = Math.max(0, Math.min(1, level));

  return (
    <div className={`eq-bars eq-${variant}${active ? ' eq-active' : ''}`} aria-hidden="true">
      {Array.from({ length: bars }).map((_, i) => {
        const g = profile[i % profile.length];
        const h = active ? Math.round((REST + lvl * g * (1 - REST)) * 100) : 18;
        return <span key={i} className="eq-bar" style={{ height: `${h}%` }} />;
      })}
    </div>
  );
};
