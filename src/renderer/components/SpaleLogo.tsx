import React, { useId } from 'react';

// ─── SpaleVoice brand mark ───────────────────────────────────────────────────
// A custom "S" with modulated stress: heavy on the two shoulders, thin at the
// waist and at both terminals. It is a single FILLED path rather than a stroked
// one, because SVG has no variable-width stroke and a monoline S is a default,
// not a decision.
//
// The geometry was authored as a four-segment cubic SPINE plus an amplitude
// envelope, then offset into contours and refit as Beziers, so the shape stays
// smooth from 16px in the tray up to the splash. MARK_SPINE is that same
// centreline, kept here because it is what makes the mark draw itself: clip a
// thick stroke of the spine to the mark, animate the dash, and the letter is
// written on rather than faded in — which is the right gesture for a product
// whose whole idea is speech becoming text.
//
// Everything is currentColor by default so callers style it with CSS.

const MARK = 'M 80.22 32.08 C 79.17 30.35, 76.68 24.35, 73.95 21.69 C 71.22 19.03, 67.38 17.47, 63.85 16.13 C 60.32 14.79, 56.57 13.98, 52.76 13.65 C 48.96 13.32, 44.98 13.21, 41.02 14.14 C 37.07 15.06, 32.22 15.88, 29.03 19.2 C 25.83 22.53, 21.63 29.55, 21.85 34.07 C 22.08 38.6, 27.19 43.61, 30.38 46.36 C 33.57 49.1, 37.61 49.34, 40.98 50.54 C 44.35 51.75, 47.63 52.22, 50.58 53.6 C 53.53 54.97, 56.38 57.01, 58.68 58.79 C 60.97 60.56, 63.43 62.9, 64.35 64.24 C 65.28 65.57, 64.62 65.79, 64.22 66.8 C 63.81 67.82, 63.37 69.2, 61.93 70.34 C 60.5 71.47, 58.01 72.76, 55.6 73.61 C 53.19 74.47, 50.27 75.11, 47.49 75.46 C 44.71 75.81, 41.75 75.93, 38.93 75.73 C 36.12 75.52, 33.28 75.09, 30.61 74.23 C 27.95 73.37, 24.22 71.19, 22.94 70.58 C 21.04 68, 17.17 70.84, 19.06 73.42 C 20.3 74.89, 23.52 79.98, 26.49 82.24 C 29.45 84.49, 33.28 85.87, 36.86 86.92 C 40.44 87.98, 44.22 88.48, 47.97 88.59 C 51.72 88.69, 55.54 88.53, 59.37 87.56 C 63.2 86.59, 67.61 85.64, 70.95 82.75 C 74.28 79.87, 78.86 74.92, 79.36 70.25 C 79.86 65.58, 76.65 58.21, 73.95 54.75 C 71.24 51.29, 66.63 50.75, 63.14 49.48 C 59.64 48.21, 56.17 48.13, 52.98 47.12 C 49.79 46.11, 46.58 44.99, 44.02 43.42 C 41.46 41.85, 38.89 39.34, 37.62 37.68 C 36.35 36.01, 36.25 34.45, 36.37 33.45 C 36.5 32.45, 37.05 32.44, 38.38 31.69 C 39.71 30.93, 42.04 29.57, 44.35 28.91 C 46.67 28.25, 49.53 27.85, 52.24 27.72 C 54.96 27.59, 57.91 27.74, 60.66 28.14 C 63.41 28.54, 66.22 29.17, 68.74 30.13 C 71.27 31.1, 74.61 33.29, 75.78 33.92 C 77.02 36.88, 81.45 35.03, 80.22 32.08 Z';

/** The centreline the mark was built from — top-right terminal to bottom-left. */
export const MARK_SPINE = 'M 78 33 C 73 21, 45 16, 33 26 C 25 33, 29 43, 48 49 C 68 56, 75 61, 71 71 C 66 84, 32 87, 21 72';

/** Wide enough that a stroke of the spine covers the whole mark once clipped. */
const SPINE_COVER_WIDTH = 24;

export interface SpaleLogoProps {
  size?: number;
  className?: string;
  /** Write the letter on along its own spine instead of just appearing.
   *  Timing is owned by global.css: add `.sv-mark-draw-run` to any ANCESTOR to
   *  start it, and override `--sv-mark-draw-delay` / `--sv-mark-draw-dur` to
   *  place it in a longer sequence. There is deliberately no colour prop — the
   *  mark is always currentColor, because the design has no gradients and the
   *  one thing its colour must track is the state of the surface it sits on. */
  draw?: boolean;
  title?: string;
}

export const SpaleLogo: React.FC<SpaleLogoProps> = ({
  size = 28, className, draw, title,
}) => {
  // Several marks can share a page (readout, popup, splash), and duplicate SVG
  // ids silently cross-wire the clip paths.
  const uid = useId().replace(/:/g, '');
  const clipId = `svc-${uid}`;

  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox="0 0 100 100"
      role={title ? 'img' : undefined}
      aria-hidden={title ? undefined : true}
      aria-label={title}
    >
      {title && <title>{title}</title>}
      {draw ? (
        <>
          <defs>
            <clipPath id={clipId}><path d={MARK} /></clipPath>
          </defs>
          <g clipPath={`url(#${clipId})`}>
            {/* pathLength=1 normalises the dash maths, so no runtime measuring. */}
            <path
              className="sv-mark-draw"
              d={MARK_SPINE}
              fill="none"
              stroke="currentColor"
              strokeWidth={SPINE_COVER_WIDTH}
              strokeLinecap="round"
              pathLength={1}
            />
          </g>
        </>
      ) : (
        <path d={MARK} fill="currentColor" />
      )}
    </svg>
  );
};
