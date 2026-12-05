#!/usr/bin/env node
// ─── App / tray icon generator ────────────────────────────────────────────────
//
// Why this exists: electron-builder's `build.<platform>.icon` and the runtime
// lookups in src/main/main.ts (BrowserWindow `icon:`) and
// src/main/tray-service.ts (resolveTrayIcon) all point into `assets/`. Rather
// than commit opaque binary blobs with no provenance, every OS-level icon is
// generated from the app's own design tokens so it can be re-derived, tweaked,
// or re-rendered at a different size at any time.
//
// WHAT IT DRAWS — the "Ink & Brass" mark: a warm brass gradient rounded tile
// with the dark "S" monogram cut into it. This is the SAME object as the
// in-app <SpaleAppIcon> (src/renderer/components/common/SpaleLogo.tsx), and
// it is the same object BY CONSTRUCTION, not by transcription: both read
// their geometry and palette from src/shared/brand-mark.mjs.
//
// That indirection is not decoration. This file used to carry its own
// hand-copied copy of the path, the tile rect and the gradient stops, and it
// drifted from the component — the shipped taskbar icon was a visibly
// different drawing (rounder corners, an S 21% taller relative to its width,
// a bottom stop a full brass step darker) from the one in the sidebar. It
// also carried a hand-computed centring constant whose arithmetic was wrong
// by one design unit, pushing the glyph ~11px off-centre at 1024px. Both
// classes of bug are structurally impossible now: the path is data, and the
// centre is derived from it.
//
// OUTPUTS (default run, all into assets/):
//   icon.png            1024x1024  app icon: BrowserWindow, linux, mac (builder
//                                  converts to .icns)
//   icon.ico            multi-size Windows icon (16/24/32/48/64/128/256) for
//                                  the NSIS installer, taskbar and shell
//   tray.png            16x16      tray glyph, plus @2x (32) and @3x (48)
//                                  HiDPI representations Electron picks up
//                                  automatically from the filename convention
//   trayTemplate.png    16x16      macOS menu-bar template (monochrome, alpha
//                                  only), plus @2x
//
// The "tray" variant is NOT just the app icon shrunk — a 16px full-colour tile
// with a fine gradient and a 9-unit margin turns to mud. It drops the margin,
// flattens the gradient, thickens the stroke and scales the glyph up so the
// mark survives at 16 physical pixels.
//
// Usage:
//   node scripts/generate-app-icon.mjs                 # everything, into assets/
//   node scripts/generate-app-icon.mjs --size 512 --out assets/icon.png
//                                                      # single app icon only
//
// No dependencies: PNG and ICO are encoded by hand (zlib is a Node builtin), so
// this runs on a bare checkout before `npm install`.

import { deflateSync } from 'node:zlib';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  BRASS,
  GLYPH,
  GLYPH_STROKE,
  INK,
  TILE,
  TILE_CENTRE,
  TILE_GRADIENT,
  glyphCentre,
  glyphPath,
} from '../src/shared/brand-mark.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..');
const ASSETS = path.join(REPO_ROOT, 'assets');

// ─── palette ──────────────────────────────────────────────────────────────────
// Hexes come from brand-mark.mjs, which mirrors tokens.css. Nothing here.
const hex = (s) => [
  parseInt(s.slice(1, 3), 16),
  parseInt(s.slice(3, 5), 16),
  parseInt(s.slice(5, 7), 16),
];

const BRASS_300 = hex(BRASS[300]);
const BRASS_500 = hex(BRASS[500]);
const BRASS_600 = hex(BRASS[600]);
const GLYPH_INK = hex(INK);
const WHITE = [255, 255, 255];

/** [offset, '#rrggbb'][] → [offset, [r,g,b]][], the form gradientAt wants. */
const rampFrom = (stops) => stops.map(([offset, colour]) => [offset, hex(colour)]);

// ─── tiny math helpers ────────────────────────────────────────────────────────
const clamp01 = (v) => (v < 0 ? 0 : v > 1 ? 1 : v);
const mix = (a, b, t) => a + (b - a) * t;
const mixRgb = (a, b, t) => [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)];
const DEG = Math.PI / 180;

/** Sample a sorted [offset, rgb] stop list at t. */
function gradientAt(stops, t) {
  const u = clamp01(t);
  for (let i = 1; i < stops.length; i++) {
    if (u <= stops[i][0]) {
      const [p0, c0] = stops[i - 1];
      const [p1, c1] = stops[i];
      const span = p1 - p0 || 1;
      return mixRgb(c0, c1, (u - p0) / span);
    }
  }
  return stops[stops.length - 1][1];
}

/** Signed distance to a rounded rectangle centred at (cx, cy). Negative inside. */
function sdRoundedRect(px, py, cx, cy, halfW, halfH, r) {
  const qx = Math.abs(px - cx) - (halfW - r);
  const qy = Math.abs(py - cy) - (halfH - r);
  const outside = Math.hypot(Math.max(qx, 0), Math.max(qy, 0));
  return outside + Math.min(Math.max(qx, qy), 0) - r;
}

/** Signed distance to a line segment (unstroked). */
function sdSegment(px, py, ax, ay, bx, by) {
  const vx = bx - ax;
  const vy = by - ay;
  const wx = px - ax;
  const wy = py - ay;
  const len2 = vx * vx + vy * vy;
  const t = len2 > 0 ? clamp01((wx * vx + wy * vy) / len2) : 0;
  return Math.hypot(wx - vx * t, wy - vy * t);
}

/**
 * Distance to a circular arc (unstroked): the arc of circle (cx, cy, r) spanning
 * [a0, a1] radians. The sample angle is normalised into [a0, a0 + 2pi) then
 * clamped to the span — clamping rather than discarding is what gives round
 * terminals for free once a stroke half-width is subtracted.
 */
function sdArc(px, py, cx, cy, r, a0, a1) {
  const TAU = Math.PI * 2;
  let phi = Math.atan2(py - cy, px - cx);
  while (phi < a0) phi += TAU;
  while (phi >= a0 + TAU) phi -= TAU;
  if (phi > a1) {
    const toEnd = phi - a1;
    const toStart = a0 + TAU - phi;
    phi = toEnd <= toStart ? a1 : a0;
  }
  return Math.hypot(px - (cx + r * Math.cos(phi)), py - (cy + r * Math.sin(phi)));
}

/** Antialiased coverage from a signed distance. */
const coverage = (sd, feather) => clamp01(0.5 - sd / feather);

/** Source-over composite of a straight (non-premultiplied) RGB + alpha. */
function over(dst, rgb, alpha) {
  if (!(alpha > 0)) return;
  const a = clamp01(alpha);
  const outA = a + dst[3] * (1 - a);
  if (outA <= 0) {
    dst[0] = dst[1] = dst[2] = dst[3] = 0;
    return;
  }
  for (let c = 0; c < 3; c++) {
    dst[c] = (rgb[c] * a + dst[c] * dst[3] * (1 - a)) / outA;
  }
  dst[3] = outA;
}

// ─── the mark, in <SpaleAppIcon>'s 100x100 design grid ────────────────────────
// The primitives come straight from brand-mark.mjs, so this renderer and the
// React one are drawing the same curve by definition. Round caps and joins
// fall out of stroking a distance field, which is why the primitives only
// have to describe the centreline.
const GLYPH_HALF_W = GLYPH_STROKE / 2;

// Derived, never transcribed: the exact centre of the stroked glyph.
const { x: GLYPH_CX, y: GLYPH_CY } = glyphCentre();

/** Unstroked distance to the "S" centreline, in design units. */
function sdGlyphCore(x, y) {
  let d = Infinity;
  for (const p of GLYPH) {
    d = Math.min(
      d,
      p.kind === 'segment'
        ? sdSegment(x, y, p.from[0], p.from[1], p.to[0], p.to[1])
        : sdArc(x, y, p.centre[0], p.centre[1], p.r, p.span[0] * DEG, p.span[1] * DEG),
    );
  }
  return d;
}

// ─── variants ─────────────────────────────────────────────────────────────────
// Every distance below is in design units (1/100 of the raster edge).
const VARIANTS = {
  /**
   * Full-colour app tile: desktop, taskbar, dock, installer. Tile rect and
   * ramp are <SpaleAppIcon>'s, verbatim from the shared module — including
   * the fact that the tile sits slightly high, centred on y 47 rather than
   * 50, which is also where the glyph is centred.
   */
  app: {
    tile: {
      cx: TILE_CENTRE.x,
      cy: TILE_CENTRE.y,
      halfW: TILE.w / 2,
      halfH: TILE.h / 2,
      r: TILE.rx,
    },
    tileStops: rampFrom(TILE_GRADIENT.stops),
    gradFrom: [TILE_GRADIENT.from.x, TILE_GRADIENT.from.y],
    gradTo: [TILE_GRADIENT.to.x, TILE_GRADIENT.to.y],
    glyphScale: 1,
    glyphExtraHalf: 0,
    topHighlight: 0.55, // bright hairline inside the top edge
    topSheen: 0.07, // broad wash over the upper half
    bottomShade: 0.22, // shaded hairline inside the bottom edge
    engrave: 0.3, // light band under the glyph → "cut into" the metal
  },

  /**
   * Home-screen icon for the LAN web client (iOS "Add to Home Screen",
   * Android maskable). Full-bleed: both platforms mask the image to their own
   * shape, so an icon that brings its own rounded corners and margin ends up
   * as a small tile floating inside a bigger one. The glyph is scaled down
   * instead, to stay inside the maskable safe area.
   */
  touch: {
    tile: { cx: 50, cy: 50, halfW: 50, halfH: 50, r: 0 },
    tileStops: rampFrom(TILE_GRADIENT.stops),
    gradFrom: [50, 0],
    gradTo: [50, 100],
    glyphScale: 0.86,
    glyphExtraHalf: 0,
    topHighlight: 0,
    topSheen: 0.07,
    bottomShade: 0,
    engrave: 0.3,
  },

  /**
   * System tray / menu bar. Same object, tuned for 16 physical pixels: the
   * margin is dropped so the mark actually fills the slot, the gradient is
   * flattened (a 3-stop ramp across 16px is just noise), and the stroke is
   * thickened so the dark S survives the downscale. It is centred on the
   * raster (50,50) rather than inheriting the app tile's optical lift —
   * there is no drop shadow here to make room for.
   */
  tray: {
    tile: {
      cx: 50,
      cy: 50,
      halfW: 48.5,
      halfH: 48.5,
      // Keep the in-app corner ratio so it still reads as the same object
      // rather than a different, rounder tile.
      r: (TILE.rx / TILE.w) * 97,
    },
    tileStops: [
      [0.0, BRASS_300],
      [1.0, BRASS_500],
    ],
    gradFrom: [50, 1.5],
    gradTo: [50, 98.5],
    glyphScale: 1.16,
    glyphExtraHalf: 0.9,
    topHighlight: 0.35,
    topSheen: 0,
    bottomShade: 0.34,
    engrave: 0,
  },
};

/**
 * Render a variant to a straight-RGBA pixel buffer (size*size*4).
 */
function renderRgba(variantName, size) {
  const v = VARIANTS[variantName];
  const U = size / 100; // pixels per design unit
  const feather = 1.15 / U; // ~1.15px AA band, expressed in design units

  const gdx = v.gradTo[0] - v.gradFrom[0];
  const gdy = v.gradTo[1] - v.gradFrom[1];
  const glen2 = gdx * gdx + gdy * gdy;

  const tileTop = v.tile.cy - v.tile.halfH;
  const tileBottom = v.tile.cy + v.tile.halfH;
  const glyphHalf = (GLYPH_HALF_W + v.glyphExtraHalf) * v.glyphScale;

  // Glyph sampling: map tile space → design space, centring the glyph bbox on
  // the tile centre and applying the variant scale. Distances come back in
  // design-space units, so multiply by the scale to get tile-space distance.
  const glyphSd = (x, y) => {
    const gx = (x - v.tile.cx) / v.glyphScale + GLYPH_CX;
    const gy = (y - v.tile.cy) / v.glyphScale + GLYPH_CY;
    return sdGlyphCore(gx, gy) * v.glyphScale - glyphHalf;
  };

  const out = Buffer.alloc(size * size * 4);
  const px = [0, 0, 0, 0];

  for (let y = 0; y < size; y++) {
    const fy = (y + 0.5) / U;
    for (let x = 0; x < size; x++) {
      const fx = (x + 0.5) / U;
      px[0] = px[1] = px[2] = px[3] = 0;

      // 1. The brass tile.
      const tileSd = sdRoundedRect(
        fx, fy, v.tile.cx, v.tile.cy, v.tile.halfW, v.tile.halfH, v.tile.r,
      );
      const tileA = coverage(tileSd, feather);
      if (tileA > 0) {
        const t = glen2 > 0
          ? ((fx - v.gradFrom[0]) * gdx + (fy - v.gradFrom[1]) * gdy) / glen2
          : 0;
        over(px, gradientAt(v.tileStops, t), tileA);

        const depth = -tileSd; // how far inside the tile edge we are

        // 2. Broad sheen over the upper half — keeps the gold from reading flat.
        if (v.topSheen > 0) {
          const s = clamp01(1 - (fy - tileTop) / 46);
          over(px, WHITE, s * s * v.topSheen * tileA);
        }

        // 3. Inner highlight hairline along the top edge (and upper corners).
        if (v.topHighlight > 0) {
          const band = clamp01(1 - Math.abs(depth - 2.2) / 2.0);
          const facing = clamp01(1 - (fy - tileTop) / 30);
          over(px, WHITE, band * facing * facing * v.topHighlight * tileA);
        }

        // 4. Shaded hairline along the bottom edge — gives the tile an edge on
        //    light backgrounds instead of dissolving into them.
        if (v.bottomShade > 0) {
          const band = clamp01(1 - Math.abs(depth - 1.6) / 2.2);
          const facing = clamp01(1 - (tileBottom - fy) / 26);
          over(px, BRASS_600, band * facing * facing * v.bottomShade * tileA);
        }
      }

      // 5. The dark "S", clipped to the tile so it never bleeds past the corners.
      if (tileA > 0) {
        const gsd = glyphSd(fx, fy);

        // Engraved lip: a thin light band immediately below the glyph, so the
        // monogram reads as cut INTO the metal rather than painted on it.
        if (v.engrave > 0) {
          const above = coverage(glyphSd(fx, fy - 1.3), feather);
          const here = coverage(gsd, feather);
          over(px, WHITE, Math.max(0, above - here) * v.engrave * tileA);
        }

        over(px, GLYPH_INK, coverage(gsd, feather) * tileA);
      }

      const o = (y * size + x) * 4;
      out[o] = Math.round(clamp01(px[0] / 255) * 255);
      out[o + 1] = Math.round(clamp01(px[1] / 255) * 255);
      out[o + 2] = Math.round(clamp01(px[2] / 255) * 255);
      out[o + 3] = Math.round(clamp01(px[3]) * 255);
    }
  }
  return out;
}

/**
 * macOS menu-bar template: alpha-only, pure black. Template images are tinted
 * by AppKit to match the menu bar, so a full-colour tile is wrong here — the
 * bare monogram silhouette is the convention and stays legible at 16px.
 */
function renderTemplateRgba(size) {
  const U = size / 100;
  const feather = 1.15 / U;
  const scale = 1.42; // fill the slot: no tile to sit inside
  const glyphHalf = (GLYPH_HALF_W + 0.7) * scale;

  const out = Buffer.alloc(size * size * 4);
  for (let y = 0; y < size; y++) {
    const fy = (y + 0.5) / U;
    for (let x = 0; x < size; x++) {
      const fx = (x + 0.5) / U;
      const gx = (fx - 50) / scale + GLYPH_CX;
      const gy = (fy - 50) / scale + GLYPH_CY;
      const sd = sdGlyphCore(gx, gy) * scale - glyphHalf;
      const o = (y * size + x) * 4;
      out[o] = out[o + 1] = out[o + 2] = 0;
      out[o + 3] = Math.round(coverage(sd, feather) * 255);
    }
  }
  return out;
}

// ─── PNG encoder ──────────────────────────────────────────────────────────────
const CRC_TABLE = (() => {
  const t = new Int32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c;
  }
  return t;
})();

function crc32(buf) {
  let c = -1;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

function encodePng(rgba, size) {
  const stride = size * 4;
  const raw = Buffer.alloc(size * (stride + 1));
  for (let y = 0; y < size; y++) {
    raw[y * (stride + 1)] = 0; // filter: None
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // colour type: RGBA
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

// ─── ICO encoder ──────────────────────────────────────────────────────────────
// Windows .ico = ICONDIR + n * ICONDIRENTRY + n payloads. Payloads are either a
// bottom-up 32bpp BMP (BITMAPINFOHEADER with a doubled height: XOR bitmap then
// a 1bpp AND mask) or, for 256x256, an embedded PNG — the standard since Vista
// and what keeps the file from ballooning past a megabyte.
function encodeBmpDib(rgba, size) {
  const rowXor = size * 4;
  const maskStride = ((((size + 31) / 32) | 0) * 4); // 1bpp, 4-byte aligned rows
  const header = Buffer.alloc(40);
  header.writeUInt32LE(40, 0); // biSize
  header.writeInt32LE(size, 4); // biWidth
  header.writeInt32LE(size * 2, 8); // biHeight (XOR + AND)
  header.writeUInt16LE(1, 12); // biPlanes
  header.writeUInt16LE(32, 14); // biBitCount
  header.writeUInt32LE(0, 16); // biCompression = BI_RGB
  header.writeUInt32LE(rowXor * size + maskStride * size, 20); // biSizeImage

  const xor = Buffer.alloc(rowXor * size);
  const mask = Buffer.alloc(maskStride * size); // 0 = opaque
  for (let y = 0; y < size; y++) {
    const srcRow = (size - 1 - y) * size * 4; // BMP rows run bottom-up
    const dstRow = y * rowXor;
    const maskRow = y * maskStride;
    for (let x = 0; x < size; x++) {
      const s = srcRow + x * 4;
      const d = dstRow + x * 4;
      xor[d] = rgba[s + 2]; // B
      xor[d + 1] = rgba[s + 1]; // G
      xor[d + 2] = rgba[s]; // R
      xor[d + 3] = rgba[s + 3]; // A
      if (rgba[s + 3] === 0) {
        mask[maskRow + (x >> 3)] |= 0x80 >> (x & 7); // 1 = transparent
      }
    }
  }
  return Buffer.concat([header, xor, mask]);
}

function encodeIco(images) {
  const count = images.length;
  const dir = Buffer.alloc(6);
  dir.writeUInt16LE(0, 0); // reserved
  dir.writeUInt16LE(1, 2); // type: icon
  dir.writeUInt16LE(count, 4);

  const entries = [];
  let offset = 6 + count * 16;
  for (const img of images) {
    const e = Buffer.alloc(16);
    e[0] = img.size >= 256 ? 0 : img.size; // 0 means 256
    e[1] = img.size >= 256 ? 0 : img.size;
    e[2] = 0; // palette size
    e[3] = 0; // reserved
    e.writeUInt16LE(1, 4); // colour planes
    e.writeUInt16LE(32, 6); // bits per pixel
    e.writeUInt32LE(img.data.length, 8);
    e.writeUInt32LE(offset, 12);
    entries.push(e);
    offset += img.data.length;
  }

  return Buffer.concat([dir, ...entries, ...images.map((i) => i.data)]);
}

// ─── output helpers ───────────────────────────────────────────────────────────
const written = [];
function emit(file, buf) {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, buf);
  written.push({ file: path.relative(REPO_ROOT, file).replace(/\\/g, '/'), bytes: buf.length });
}

// ─── favicon ──────────────────────────────────────────────────────────────────
// The browser-tab mark, inlined into index.html as a data: URI rather than
// shipped as a file: the Electron renderer and the LAN web client are served
// from different roots, and `data:` is the one form that cannot 404 for either.
//
// It is GENERATED into the HTML, between markers, for the same reason this
// whole file reads from brand-mark.mjs — it was previously a third hand-copy
// of the mark and would have drifted like the others.
//
// Two deliberate differences from <SpaleAppIcon>: no contact shadow (invisible
// at 16px, and it only costs bytes), and because nothing has to make room for
// that shadow, the tile is centred in the box and the glyph moves with it.
const FAVICON_MARK = '<!-- generated: npm run build:icons -->';

function faviconSvg() {
  const inset = TILE.x;
  const far = inset + TILE.w;
  const dy = 50 - glyphCentre().y; // re-centre: the tile no longer sits high
  const stops = (extra) =>
    TILE_GRADIENT.stops.map(([o, c]) => `<stop offset='${o}' stop-color='${c}'${extra}/>`).join('');

  return (
    `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 100'>` +
    `<defs>` +
    `<linearGradient id='f' x1='50' y1='${inset}' x2='50' y2='${far}' gradientUnits='userSpaceOnUse'>${stops('')}</linearGradient>` +
    `<linearGradient id='r' x1='50' y1='${inset}' x2='50' y2='${far}' gradientUnits='userSpaceOnUse'>` +
    `<stop offset='0' stop-color='#ffffff' stop-opacity='.5'/>` +
    `<stop offset='.5' stop-color='#ffffff' stop-opacity='0'/>` +
    `<stop offset='1' stop-color='#000000' stop-opacity='.18'/>` +
    `</linearGradient>` +
    `</defs>` +
    `<rect x='${inset}' y='${inset}' width='${TILE.w}' height='${TILE.h}' rx='${TILE.rx}' fill='url(#f)'/>` +
    `<rect x='${inset + 1}' y='${inset + 1}' width='${TILE.w - 2}' height='${TILE.h - 2}' rx='${TILE.rx - 1}' fill='none' stroke='url(#r)' stroke-width='2'/>` +
    `<path transform='translate(0 ${dy})' d='${glyphPath()}' fill='none' stroke='${INK}' stroke-width='${GLYPH_STROKE}' stroke-linecap='round' stroke-linejoin='round'/>` +
    `</svg>`
  );
}

/** Percent-encode only what an HTML attribute in a data: URI cannot carry. */
const faviconDataUri = () =>
  'data:image/svg+xml,' +
  faviconSvg().replace(/[#<>"%{}|\\^`]/g, (c) => '%' + c.charCodeAt(0).toString(16).toUpperCase());

/** Replace the generated <link rel="icon"> in index.html. */
function writeFavicon() {
  const file = path.join(REPO_ROOT, 'src', 'renderer', 'index.html');
  const html = readFileSync(file, 'utf8');
  const link = `  ${FAVICON_MARK}\n  <link rel="icon" type="image/svg+xml" href="${faviconDataUri()}" />`;
  const re = new RegExp(
    `[ \\t]*${FAVICON_MARK.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\s*\\n[ \\t]*<link rel="icon"[\\s\\S]*?/>`,
  );
  if (!re.test(html)) {
    throw new Error(
      `index.html has no generated favicon block.\n` +
        `Expected a line containing ${FAVICON_MARK} followed by <link rel="icon" … />.`,
    );
  }
  const next = html.replace(re, link);
  if (next !== html) {
    writeFileSync(file, next);
    written.push({ file: 'src/renderer/index.html', bytes: Buffer.byteLength(next) });
  }
}

// ─── CLI ──────────────────────────────────────────────────────────────────────
function argValue(flag, fallback) {
  const i = process.argv.indexOf(flag);
  return i !== -1 && process.argv[i + 1] ? process.argv[i + 1] : fallback;
}

const explicitSize = process.argv.includes('--size');
const explicitOut = process.argv.includes('--out');

if (explicitSize || explicitOut) {
  // Backwards-compatible single-file mode.
  const size = Number(argValue('--size', '1024'));
  if (!Number.isFinite(size) || size < 16) {
    throw new Error(`--size must be a number >= 16, got "${argValue('--size', '1024')}"`);
  }
  const out = path.resolve(REPO_ROOT, argValue('--out', path.join('assets', 'icon.png')));
  emit(out, encodePng(renderRgba('app', size), size));
} else {
  // ── app icon: 1024 for macOS .icns (needs >= 512) and Linux ────────────────
  emit(path.join(ASSETS, 'icon.png'), encodePng(renderRgba('app', 1024), 1024));

  // ── Windows .ico: real multi-size, so the shell and the NSIS installer pick
  //    a hand-tuned raster instead of box-filtering 1024 down to 16 ───────────
  const ICO_SIZES = [16, 24, 32, 48, 64, 128, 256];
  const icoImages = ICO_SIZES.map((size) => {
    // The two smallest entries are where the app tile's 9-unit margin and fine
    // gradient collapse, so they use the tray treatment. 32+ keeps the full
    // app tile, which is what the taskbar and Alt-Tab actually show.
    const rgba = renderRgba(size <= 24 ? 'tray' : 'app', size);
    return {
      size,
      data: size >= 256 ? encodePng(rgba, size) : encodeBmpDib(rgba, size),
    };
  });
  emit(path.join(ASSETS, 'icon.ico'), encodeIco(icoImages));

  // ── tray: 16 + HiDPI representations. Electron's nativeImage.createFromPath
  //    loads name@2x.png / name@3x.png automatically when they sit alongside ──
  emit(path.join(ASSETS, 'tray.png'), encodePng(renderRgba('tray', 16), 16));
  emit(path.join(ASSETS, 'tray@2x.png'), encodePng(renderRgba('tray', 32), 32));
  emit(path.join(ASSETS, 'tray@3x.png'), encodePng(renderRgba('tray', 48), 48));

  // ── macOS menu bar: monochrome template ────────────────────────────────────
  emit(path.join(ASSETS, 'trayTemplate.png'), encodePng(renderTemplateRgba(16), 16));
  emit(path.join(ASSETS, 'trayTemplate@2x.png'), encodePng(renderTemplateRgba(32), 32));

  // ── LAN web client: home-screen icons ──────────────────────────────────────
  // src/renderer/public is Vite's publicDir, copied verbatim to dist/renderer,
  // which is BOTH what Electron loads from disk and what the embedded server
  // serves (src/server/start.ts express.static). With `base: './'` one relative
  // path therefore resolves for both — no data: URI needed, unlike the favicon.
  //
  // Without these, "Add to Home Screen" on the phone client saves a screenshot
  // of whatever page was open (usually the login form) as the icon.
  const PUBLIC_DIR = path.join(REPO_ROOT, 'src', 'renderer', 'public');
  emit(path.join(PUBLIC_DIR, 'apple-touch-icon.png'), encodePng(renderRgba('touch', 180), 180));
  emit(path.join(PUBLIC_DIR, 'icon-192.png'), encodePng(renderRgba('touch', 192), 192));
  emit(path.join(PUBLIC_DIR, 'icon-512.png'), encodePng(renderRgba('touch', 512), 512));
  emit(
    path.join(PUBLIC_DIR, 'manifest.webmanifest'),
    Buffer.from(
      JSON.stringify(
        {
          name: 'SpaleStudio',
          short_name: 'SpaleStudio',
          start_url: './',
          scope: './',
          display: 'standalone',
          orientation: 'any',
          // Track --bg-primary (dark) in styles/themes.css and the
          // theme-color meta in index.html.
          background_color: '#131211',
          theme_color: '#131211',
          icons: [
            { src: './icon-192.png', sizes: '192x192', type: 'image/png', purpose: 'any maskable' },
            { src: './icon-512.png', sizes: '512x512', type: 'image/png', purpose: 'any maskable' },
          ],
        },
        null,
        2,
      ) + '\n',
    ),
  );

  // ── browser tab: regenerate the inline favicon in index.html ───────────────
  // No favicon step here: SpaleVoice has no web build to point one at.
  // (SpaleStudio patches its index.html; this repo has no such marker.)
}

const pad = Math.max(...written.map((w) => w.file.length));
for (const w of written) {
  console.log(`  ${w.file.padEnd(pad)}  ${w.bytes.toLocaleString('en-US')} bytes`);
}
console.log(`wrote ${written.length} file${written.length === 1 ? '' : 's'}`);
