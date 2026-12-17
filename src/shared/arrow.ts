// ─── AI control's arrow ──────────────────────────────────────────────────────
// Freefall draws it (clients/windows/src/arrow.rs there); Settings only shows
// the same shape in the same colours, so what is picked is what will fly.

/** The first one is Freefall's own, and what a new install starts with. */
export const ARROW_PRESETS = [
  { name: 'orange', color: '#FF7246' },
  { name: 'white', color: '#F4F4F6' },
  { name: 'graphite', color: '#2B2E36' },
  { name: 'blue', color: '#4C8DFF' },
  { name: 'violet', color: '#9B6BFF' },
  { name: 'pink', color: '#E84A8A' },
] as const;

/** How many colours of their own a person can keep. */
export const ARROW_OWN = 6;

/** The Drop of Freefall's macOS app: its tip at (3, 3) of a 28 unit box. */
export const ARROW_SHAPE = 'M3 3 L18.43 7.34 A9 9 0 1 1 7.34 18.43 Z';

type Rgb = [number, number, number];
const WHITE: Rgb = [255, 255, 255];
const INK: Rgb = [21, 23, 28];

const parse = (hex: string): Rgb => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as Rgb;
const mix = (a: Rgb, b: Rgb, k: number): Rgb => a.map((v, i) => v + (b[i]! - v) * k) as Rgb;
const css = (c: Rgb) => `rgb(${c.map(Math.round).join(' ')})`;

/** The colours of one arrow, made from the one that was picked. The same sums
 *  as `Paint::new` in Freefall. */
export function arrowPaint(hex: string): { light: string; main: string; deep: string; rim: string; mark: string } {
  const main = parse(hex);
  const [r, g, b] = main.map((c) => {
    const v = c / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  }) as Rgb;
  const light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return {
    light: css(mix(main, WHITE, 0.26)),
    main: css(main),
    deep: css(mix(main, [0, 0, 0], 0.12)),
    rim: css(light > 0.78 ? mix(main, INK, 0.72) : WHITE),
    mark: css(light > 0.42 ? INK : WHITE),
  };
}
