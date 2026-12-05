// ─── SpaleVoice brand mark — the single source of geometry ───────────────────
//
// THE SAME MARK AS SPALESTUDIO, IN A DIFFERENT MATERIAL.
//
// The two programs sat side by side looking
// like they came from different companies: SpaleStudio a brass tile with a
// geometric S cut into it, SpaleVoice a calligraphic letter at another weight
// on a plain dark square. Measured, one glyph filled 82% of its tile and the
// other 66%, so even the sizes disagreed.
//
// This is SpaleStudio's geometry, unchanged — the same tile, the same corner
// radius, the same stroked S at the same proportion. Only the material is
// SpaleVoice's: graphite instead of brass, a white letter instead of a dark
// one. Two objects out of one workshop rather than two logos.
//
// If the shape ever changes, it changes in SpaleStudio first and is copied
// here. This file follows; it does not lead.
//
// This file exists because the mark used to live in two places: the React
// component (src/renderer/components/common/SpaleLogo.tsx) and the OS-icon
// generator (scripts/generate-app-icon.mjs), each with its own hand-copied
// copy of the path data. They drifted — the shipped taskbar icon was a
// visibly different drawing from the one in the sidebar (rounder corners, a
// 21% taller S, a darker bottom stop) because one file was edited and the
// other was not. Hand-copied geometry always drifts eventually.
//
// So the mark is described ONCE, here, as data:
//
//   • the component builds an SVG `d` string from it   → glyphPath()
//   • the icon generator evaluates it as a signed       → GLYPH primitives
//     distance field to rasterise PNG/ICO directly
//
// Two very different renderers, one description. Change a number here and
// both move together; there is no way to change one and not the other.
//
// Plain .mjs (not .ts) on purpose: `scripts/generate-app-icon.mjs` runs on a
// bare checkout under plain `node`, before any TypeScript build exists. Types
// for the renderer live in brand-mark.d.mts alongside.
//
// ── The design grid ──────────────────────────────────────────────────────────
// Everything below is in a 100×100 viewBox. The tile is inset and sits
// slightly high (y 4..90, not 7..93) so its contact shadow fits inside the
// viewport without being clipped; that puts the tile centre at (50, 47), and
// the glyph is centred on the same point rather than on the geometric middle
// of the box.

// ─── palette ─────────────────────────────────────────────────────────────────
// Mirrors --brass-* in src/renderer/styles/tokens.css and --text-on-accent in
// themes.css. These are safe to hard-code: the brass ramp lives in tokens.css
// :root and is never overridden per-theme, and both themes set
// --text-on-accent to the same ink. If you change them there, change them
// here. They must move together.
/**
 * Graphite, lit from above exactly as the brass is — light at the top,
 * saturated through the middle, shaded at the bottom.
 *
 * The export keeps the name BRASS on purpose. scripts/generate-app-icon.mjs is
 * shared verbatim between the two programs and reads these five steps by name;
 * renaming them here would mean maintaining two generators, which is how the
 * two marks drifted apart in the first place.
 */
export const BRASS = {
  200: '#3c4046',
  300: '#33373c',
  400: '#2a2d32',
  500: '#212429',
  600: '#191b1f',
};

/** --text-on-accent. The dark S cut into the brass. */
/** The letter. White on graphite, where SpaleStudio has near-black on brass:
 *  the same contrast, the other way up. */
export const INK = '#f2f4f7';

// ─── the tile ────────────────────────────────────────────────────────────────
export const TILE = { x: 7, y: 4, w: 86, h: 86, rx: 22 };

export const TILE_CENTRE = {
  x: TILE.x + TILE.w / 2,
  y: TILE.y + TILE.h / 2,
};

/**
 * Vertical brass face, following the .btn-primary recipe in primitives.css:
 * light at the top, saturated through the middle, shaded at the bottom.
 */
export const TILE_GRADIENT = {
  from: { x: 50, y: TILE.y },
  to: { x: 50, y: TILE.y + TILE.h },
  stops: [
    [0, BRASS[200]],
    [0.45, BRASS[400]],
    [1, BRASS[600]],
  ],
};

// ─── the glyph ───────────────────────────────────────────────────────────────
// The skeleton of an S: two half-round bowls, the upper one bulging left, the
// lower one right, joined by a waist and capped by two horizontal bars.
//
// Arcs are described by the angular interval they occupy (`span`, in degrees,
// always a0 < a1, y-down screen convention where 90° points DOWN) plus the
// direction they are traversed. `forward: true` walks a0 → a1, which is
// clockwise on screen and therefore SVG sweep-flag 1.
//
// Describing arcs by interval rather than by endpoints is what lets the
// generator compute a distance field and an exact bounding box from the same
// data the component turns into a path.
export const GLYPH_STROKE = 11;

export const GLYPH = [
  { kind: 'segment', from: [71, 25], to: [46, 25] },
  { kind: 'arc', centre: [46, 36], r: 11, span: [90, 270], forward: false },
  { kind: 'segment', from: [46, 47], to: [56, 47] },
  { kind: 'arc', centre: [56, 58], r: 11, span: [-90, 90], forward: true },
  { kind: 'segment', from: [56, 69], to: [29, 69] },
];

const RAD = Math.PI / 180;
const round = (n) => Math.round(n * 1000) / 1000;

/** Point on a circle at `deg`, in the y-down screen convention. */
function polar(centre, r, deg) {
  return [centre[0] + r * Math.cos(deg * RAD), centre[1] + r * Math.sin(deg * RAD)];
}

/** Where a primitive starts and ends, in traversal order. */
function endpoints(p) {
  if (p.kind === 'segment') return { start: p.from, end: p.to };
  const [a0, a1] = p.span;
  const [from, to] = p.forward ? [a0, a1] : [a1, a0];
  return { start: polar(p.centre, p.r, from), end: polar(p.centre, p.r, to) };
}

/**
 * Build the SVG `d` string. Absolute commands only — relative arcs are how
 * the two copies of this mark drifted apart in the first place, because a
 * relative `a` hides its endpoint behind arithmetic nobody re-checks.
 */
export function glyphPath() {
  const first = endpoints(GLYPH[0]).start;
  let d = `M${round(first[0])} ${round(first[1])}`;
  for (const p of GLYPH) {
    const { end } = endpoints(p);
    if (p.kind === 'segment') {
      d += ` L${round(end[0])} ${round(end[1])}`;
    } else {
      const large = p.span[1] - p.span[0] > 180 ? 1 : 0;
      d += ` A${p.r} ${p.r} 0 ${large} ${p.forward ? 1 : 0} ${round(end[0])} ${round(end[1])}`;
    }
  }
  return d;
}

/**
 * Exact bounding box of the STROKED glyph, round caps included.
 *
 * Computed, never transcribed. The previous generator carried a hand-written
 * `GLYPH_CX = 51` whose comment showed the arithmetic going wrong by one unit
 * (it took the bottom bar's endpoint as the leftmost point instead of the
 * upper bowl's tangent), which pushed the S off-centre in every raster it
 * ever produced. Deriving it removes the opportunity.
 */
export function glyphStrokedBounds(strokeWidth = GLYPH_STROKE) {
  const half = strokeWidth / 2;
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;

  const include = (x, y) => {
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  };

  for (const p of GLYPH) {
    if (p.kind === 'segment') {
      include(p.from[0], p.from[1]);
      include(p.to[0], p.to[1]);
      continue;
    }
    // Endpoints, plus any axis-aligned extreme the arc actually sweeps
    // through — an arc's bbox is not the bbox of its endpoints.
    const [a0, a1] = p.span;
    include(...polar(p.centre, p.r, a0));
    include(...polar(p.centre, p.r, a1));
    for (let deg = -360; deg <= 720; deg += 90) {
      if (deg >= a0 && deg <= a1) include(...polar(p.centre, p.r, deg));
    }
  }

  return {
    minX: minX - half,
    minY: minY - half,
    maxX: maxX + half,
    maxY: maxY + half,
  };
}

/** Optical centre of the stroked glyph. Should land on TILE_CENTRE. */
export function glyphCentre(strokeWidth = GLYPH_STROKE) {
  const b = glyphStrokedBounds(strokeWidth);
  return { x: (b.minX + b.maxX) / 2, y: (b.minY + b.maxY) / 2 };
}
