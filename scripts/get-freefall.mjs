#!/usr/bin/env node
/**
 * Puts Freefall into src-tauri/freefall, where the installer takes it from.
 *
 *   node scripts/get-freefall.mjs            the pinned release, checked by hash
 *   node scripts/get-freefall.mjs <folder>   a build of your own instead
 *                                            (clients/windows/packaging/out/stage)
 *
 * A download that is already there is not fetched again.
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const VERSION = '0.2.0-windows.4';
const SHA256 = 'a4a1e6e3b2d79bac6a0f1b6263bf97f451e279c7a030be340dcab470bb7cfc55';
const URL_ = `https://github.com/spixyy7/freefall-windows/releases/download/v${VERSION}/freefall-${VERSION}-x64.zip`;

const TARGET = fileURLToPath(new URL('../src-tauri/freefall', import.meta.url));
const MARK = path.join(TARGET, '.version');
const CLIENT = path.join('bin', 'freefall-windows.exe');
const PYTHON = path.join('brain', 'python', 'python.exe');

const own = process.argv[2];
const want = own ? `${path.resolve(own)}` : `${VERSION} ${SHA256}`;
if (!own && fs.existsSync(MARK) && fs.readFileSync(MARK, 'utf8') === want) {
  console.log(`Freefall ${VERSION} is in place`);
  process.exit(0);
}

const fresh = `${TARGET}.new`;
fs.rmSync(fresh, { recursive: true, force: true });
fs.mkdirSync(fresh, { recursive: true });
if (own) {
  fs.cpSync(own, fresh, { recursive: true });
} else {
  console.log(`fetching ${URL_}`);
  const r = await fetch(URL_);
  if (!r.ok) throw new Error(`Freefall could not be fetched: HTTP ${r.status}`);
  const zip = Buffer.from(await r.arrayBuffer());
  const got = createHash('sha256').update(zip).digest('hex');
  if (got !== SHA256) throw new Error(`Freefall ${VERSION}: the hash is ${got}, not ${SHA256}`);
  const file = `${fresh}.zip`;
  fs.writeFileSync(file, zip);
  // Windows' own tar, which reads zip files; the one Git brings does not.
  execFileSync(path.join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'tar.exe'), ['-xf', file, '-C', fresh]);
  fs.rmSync(file);
}
for (const part of [CLIENT, PYTHON]) {
  if (!fs.existsSync(path.join(fresh, part))) throw new Error(`that is not a packed Freefall: ${part} is missing`);
}
fs.writeFileSync(path.join(fresh, '.version'), want);
fs.rmSync(TARGET, { recursive: true, force: true });
fs.renameSync(fresh, TARGET);
console.log(`Freefall is in ${TARGET}`);
