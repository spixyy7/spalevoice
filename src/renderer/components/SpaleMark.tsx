import React from 'react';

// ─── SpaleVoice app mark ─────────────────────────────────────────────────────
// The letter off the program's own icon — the one on the taskbar, in the tray
// and on the shortcut — as a single filled path in currentColor.
//
// WHY THIS EXISTS BESIDE SpaleLogo. SpaleLogo is a different letter: a
// calligraphic S with heavy shoulders and a thin waist, authored as a spine and
// an amplitude envelope. The icon is not that. Its stroke is one constant
// width, its waist is a diagonal rather than a horizontal bar, its arms fall
// away at an angle and its terminals are cut square with rounded ends. Somebody
// looking at the bubble was looking at a different mark from the one on their
// taskbar, and neither was wrong — they were just two.
//
// WHERE IT CAME FROM, AND WHY IT IS A POLYGON. It was traced out of
// assets/icon.png rather than drawn from a description of it. The description
// was tried first: three bars, one stroke width, rounded corners, fitted to the
// artwork by coordinate descent. It got to 10.8% of the glyph wrong and stopped
// improving, because those rules are not what the mark is. Reading the picture
// instead — walk the boundary between the pale pixels and the tile, then
// simplify — lands at 0.34%, which over a 542x563 master is less than a fifth
// of a pixel along the edge. The straight segments are invisible at every size
// this is drawn, from 15px in the popup to 64px on the onboarding screen, and
// unlike refitted Beziers they cannot introduce a curve the original has not
// got.
//
// SO DO NOT EDIT THE PATH BY HAND. If the icon is ever redrawn, trace it again
// from the new icon.png; a mark half-corrected by hand is worse than either.
//
// NO PLATE. The icon is a pale letter on a dark rounded tile, and only the
// letter is here: every surface that draws this already has a background of its
// own, and the bubble in particular IS the tile — a round button that paints
// the glyph with its own currentColor so it can dim when idle and brighten
// under the pointer. Drawing the tile as well would be a second, smaller,
// wrong-shaped tile sitting inside the real one.

const MARK = 'M 40.41 0 L 89.61 0 L 91.74 0.53 L 93.52 1.42 L 94.4 2.31 L 94.76 2.31 L 96.71 4.62 L 97.6 6.39 L 98.13 8.53 L 98.13 11.37 L 97.6 13.5 L 96.71 15.28 L 95.83 16.16 L 95.83 16.52 L 94.05 18.12 L 91.74 19.36 L 89.61 19.89 L 40.41 20.07 L 37.39 21.31 L 34.9 23.45 L 33.13 26.64 L 32.59 29.48 L 32.77 31.97 L 34.01 35.17 L 36.5 38.01 L 36.86 38.01 L 37.03 38.37 L 38.63 39.25 L 41.12 39.96 L 62.43 39.96 L 65.81 40.32 L 69.01 41.03 L 72.56 42.27 L 73.27 42.81 L 73.8 42.81 L 75.22 43.52 L 75.4 43.87 L 76.47 44.23 L 76.64 44.58 L 78.6 45.65 L 78.95 46.18 L 79.31 46.18 L 79.84 46.89 L 80.2 46.89 L 83.93 50.62 L 83.93 50.98 L 84.64 51.51 L 84.64 51.87 L 85.17 52.22 L 85.17 52.58 L 86.59 54.35 L 88.37 57.73 L 88.37 58.26 L 88.72 58.61 L 89.79 61.63 L 90.85 67.5 L 90.85 72.47 L 89.79 78.33 L 87.3 84.37 L 86.94 84.55 L 86.59 85.61 L 86.23 85.79 L 85.17 87.74 L 83.75 89.17 L 83.75 89.52 L 80.37 92.9 L 80.02 92.9 L 79.48 93.61 L 79.13 93.61 L 77.53 95.03 L 76.82 95.2 L 76.11 95.91 L 72.56 97.69 L 69.54 98.76 L 65.63 99.64 L 61.72 100 L 11.28 100 L 9.15 99.64 L 6.31 98.4 L 3.82 96.09 L 3.82 95.74 L 3.46 95.56 L 2.58 93.96 L 1.87 91.3 L 1.87 88.63 L 2.93 85.26 L 3.29 85.08 L 4 83.66 L 5.6 82.06 L 8.08 80.64 L 10.04 80.11 L 61.37 80.11 L 64.74 79.4 L 66.7 78.33 L 67.05 77.8 L 67.41 77.8 L 68.83 76.38 L 70.6 73 L 70.96 71.4 L 70.96 68.56 L 70.43 66.43 L 68.83 63.59 L 66.16 61.28 L 63.68 60.21 L 61.72 59.86 L 39.88 59.86 L 36.32 59.33 L 32.59 58.26 L 26.73 55.42 L 26.55 55.06 L 25.13 54.35 L 24.78 53.82 L 24.42 53.82 L 23.89 53.11 L 23.53 53.11 L 22.47 51.87 L 22.11 51.87 L 18.38 47.6 L 18.38 47.25 L 16.96 45.47 L 16.61 44.4 L 16.25 44.23 L 15.54 42.81 L 15.54 42.27 L 15.01 41.56 L 13.77 38.01 L 12.88 33.39 L 12.88 26.47 L 13.59 22.56 L 13.94 22.02 L 14.65 19.18 L 17.32 13.85 L 18.56 12.43 L 18.56 12.08 L 19.09 11.72 L 19.09 11.37 L 19.8 10.83 L 19.8 10.48 L 23.18 7.1 L 23.53 7.1 L 24.07 6.39 L 24.42 6.39 L 24.96 5.68 L 25.31 5.68 L 27.09 4.26 L 28.15 3.91 L 28.33 3.55 L 30.11 2.66 L 30.64 2.66 L 31.35 2.13 L 31.88 2.13 L 33.84 1.24 L 37.57 0.36 Z';

/**
 * The box the letter is drawn in, and why it is bigger than the letter.
 *
 * MARK is normalised to fill 0..100 exactly. That is what the tracer produces
 * and it is worth keeping, because it means a redrawn icon can be traced
 * straight back in without anything else being touched.
 *
 * But every call site passes the same `size` it used to pass SpaleLogo, whose
 * letter fills only 74.9 of its 100 box. Drawn edge to edge at that size, this
 * mark comes out a third taller than the one it replaces — and the bubble it
 * sits in was balanced around the old one.
 *
 * So the letter keeps its own coordinates and the viewBox grows around it,
 * putting it at exactly the height SpaleLogo's letter had. Matching HEIGHT and
 * not width or area is the decision: these are two cuts of one letter, and
 * letters are sized optically by their height. (This one is the squarer of the
 * two — 96x100 against 61x75 — so it will read a little wider. That is the mark
 * being what it is, not the framing being wrong.)
 */
const LETTER_HEIGHT = 74.9;
const BOX = 100 / (LETTER_HEIGHT / 100);
const ORIGIN = -(BOX - 100) / 2;
const VIEW_BOX = `${ORIGIN.toFixed(2)} ${ORIGIN.toFixed(2)} ${BOX.toFixed(2)} ${BOX.toFixed(2)}`;

export interface SpaleMarkProps {
  size?: number;
  className?: string;
  title?: string;
}

export const SpaleMark: React.FC<SpaleMarkProps> = ({ size = 28, className, title }) => (
  <svg
    className={className}
    width={size}
    height={size}
    viewBox={VIEW_BOX}
    role={title ? 'img' : undefined}
    aria-hidden={title ? undefined : true}
    aria-label={title}
  >
    {title && <title>{title}</title>}
    <path d={MARK} fill="currentColor" />
  </svg>
);
