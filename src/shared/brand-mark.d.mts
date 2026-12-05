// Types for brand-mark.mjs. The implementation is plain .mjs so that
// scripts/generate-app-icon.mjs can import it under bare `node` on a fresh
// checkout, before any TypeScript build exists.

export type Point = [number, number];

export interface GlyphSegment {
  kind: 'segment';
  from: Point;
  to: Point;
}

export interface GlyphArc {
  kind: 'arc';
  centre: Point;
  r: number;
  /** Angular interval occupied, degrees, y-down. Always span[0] < span[1]. */
  span: [number, number];
  /** True when traversed span[0] → span[1] (SVG sweep-flag 1). */
  forward: boolean;
}

export type GlyphPrimitive = GlyphSegment | GlyphArc;

export interface Bounds {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}

export declare const BRASS: Record<200 | 300 | 400 | 500 | 600, string>;
export declare const INK: string;

export declare const TILE: { x: number; y: number; w: number; h: number; rx: number };
export declare const TILE_CENTRE: { x: number; y: number };
export declare const TILE_GRADIENT: {
  from: { x: number; y: number };
  to: { x: number; y: number };
  stops: Array<[number, string]>;
};

export declare const GLYPH_STROKE: number;
export declare const GLYPH: GlyphPrimitive[];

export declare function glyphPath(): string;
export declare function glyphStrokedBounds(strokeWidth?: number): Bounds;
export declare function glyphCentre(strokeWidth?: number): { x: number; y: number };
