#!/usr/bin/env node
/**
 * Cross-platform dev launcher for SpaleVoice — the Tauri one.
 *
 * 1. Starts the Vite renderer dev server on the first free port from 5190.
 * 2. Waits until it is reachable, then runs `cargo tauri dev` with that port
 *    injected as `build.devUrl`.
 *
 * WHAT WENT AWAY WITH ELECTRON. The two blocking `vite build` runs at the top
 * of the old script are gone: the main process is Rust now and there is no
 * preload bundle, so there is nothing to build before the app can start. cargo
 * builds the host, and it watches and rebuilds on its own.
 *
 * WHY THE PORT DANCE SURVIVED VERBATIM. Tauri's `build.devUrl` is a static
 * string in tauri.conf.json, so a dynamic port has to be merged in on the
 * command line (`--config`, the only supported way). Everything about FINDING
 * that port is unchanged from the Electron script, because both probes in it
 * were written against measured Windows behaviour and both are still true:
 * a bind test cannot see an abandoned Vite holding [::1]:5190, and a connect
 * test cannot see a reserved TCP range (`netsh int ipv4 show excludedportrange`)
 * where nothing is listening and binding still fails. Either one alone hands
 * Vite a port it dies on with --strictPort.
 */

import { spawn } from 'node:child_process';
import path from 'node:path';
import net from 'node:net';
import http from 'node:http';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const TAURI_DIR = path.join(ROOT, 'src-tauri');
const IS_WINDOWS = process.platform === 'win32';

const log = (line) => console.log(`[spalevoice] ${line}`);
const logErr = (line) => console.error(`[spalevoice] ${line}`);

/**
 * `shell` is a PER-CALL choice and it matters.
 *
 * npx is a .cmd on Windows and cannot be spawned without one. cargo is a real
 * .exe and must NOT have one: the Tauri host is launched with a JSON argument,
 * and cmd.exe strips the double quotes out of it on the way through — which
 * produces `{build:{devUrl:http://localhost:5190}}` and the tauri CLI refusing
 * it with "key must be a string at line 1 column 2". Measured, not guessed;
 * that is exactly how this failed the first time.
 */
function spawnTree(cmd, args, opts = {}) {
  return spawn(cmd, args, {
    cwd: ROOT,
    stdio: 'inherit',
    detached: !IS_WINDOWS,
    ...opts,
  });
}

function killTree(child) {
  if (!child || child.killed || child.exitCode !== null) return;
  try {
    if (IS_WINDOWS) spawn('taskkill', ['/pid', String(child.pid), '/f', '/t'], { stdio: 'ignore' });
    else process.kill(-child.pid, 'SIGTERM');
  } catch { /* already exited */ }
}

/** Is anybody answering on this port, on either IP family? */
function portAnswers(host, port) {
  return new Promise((resolve) => {
    const s = new net.Socket();
    const done = (v) => { s.destroy(); resolve(v); };
    s.setTimeout(400);
    s.once('connect', () => done(true));
    s.once('timeout', () => done(false));
    s.once('error', () => done(false));
    s.connect(port, host);
  });
}

/** Can this process actually take the port? Windows reserves whole TCP ranges
 *  where nothing is listening — so nobody answers — and binding still fails. */
function canBind(port) {
  return new Promise((resolve) => {
    const s = net.createServer();
    s.unref();
    s.once('error', () => resolve(false));
    s.listen(port, () => s.close(() => resolve(true)));
  });
}

/**
 * A port that is both unanswered and takeable.
 *
 * Neither test is sufficient alone, and each fails in the opposite direction:
 *
 *   · bind alone says free when an abandoned Vite holds ::1 — Windows lets a
 *     new process bind the :: wildcard underneath it.
 *   · connect alone says free for a reserved range nobody is listening on.
 *
 * Both, in that order: connect first because it is the cheap common case.
 */
async function findFreePort(start) {
  for (let port = start; port < start + 40; port++) {
    if (await portAnswers('127.0.0.1', port)) continue;
    if (await portAnswers('::1', port)) continue;
    if (await canBind(port)) return port;
  }
  throw new Error(`No free port between ${start} and ${start + 39}.`);
}

function waitForServer(port, timeoutMs = 30000) {
  const start = Date.now();
  return new Promise((resolve, reject) => {
    const tick = () => {
      const req = http.get({ host: 'localhost', port, path: '/', timeout: 1000, family: 0 }, (res) => {
        res.resume();
        resolve();
      });
      req.on('error', () => {
        if (Date.now() - start > timeoutMs) { reject(new Error(`Vite dev server did not respond on :${port}`)); return; }
        setTimeout(tick, 250);
      });
      req.on('timeout', () => req.destroy());
    };
    tick();
  });
}

async function main() {
  let renderer = null;
  let host = null;
  let shuttingDown = false;

  const shutdown = (code = 0) => {
    if (shuttingDown) return;
    shuttingDown = true;
    killTree(renderer);
    killTree(host);
    setTimeout(() => process.exit(code), 100).unref();
  };

  process.on('SIGINT', () => shutdown(0));
  process.on('SIGTERM', () => shutdown(0));

  const port = await findFreePort(5190);
  log(`Starting renderer dev server on port ${port}...`);
  // npx is a .cmd on Windows — it needs the shell.
  renderer = spawnTree('npx', ['vite', '--config', 'vite.renderer.config.ts', '--port', String(port), '--strictPort'], { shell: IS_WINDOWS });

  // A Vite that dies while starting used to be invisible for the full 30 s
  // waitForServer timeout, which then blamed the wrong thing — "did not
  // respond" rather than "it exited two seconds ago". Watched from the moment
  // it is spawned and raced against the wait.
  const rendererDied = new Promise((_resolve, reject) => {
    renderer.once('close', (code) => {
      reject(new Error(`The renderer dev server exited (code ${code ?? 0}) before it was ready.`));
    });
  });
  // If the wait wins the race this promise is still pending and rejects later,
  // during a normal shutdown — an unhandled rejection that would take the script
  // down at the moment it is trying to exit cleanly.
  rendererDied.catch(() => { /* the race handled it, or it no longer matters */ });

  try {
    await Promise.race([waitForServer(port), rendererDied]);
  } catch (err) {
    logErr(err.message);
    shutdown(1);
    return;
  }

  log('Launching the Tauri host...');
  // The port reaches the app as `build.devUrl`. Passed as a JSON string rather
  // than written to a second config file, so nothing is left on disk to be
  // picked up by a later `cargo tauri build` and ship a release pointing at
  // localhost.
  const devConfig = JSON.stringify({ build: { devUrl: `http://localhost:${port}` } });
  // NO SHELL HERE — see spawnTree. The JSON below must reach cargo intact.
  host = spawnTree('cargo', ['tauri', 'dev', '--config', devConfig], { cwd: TAURI_DIR });

  const launchedAt = Date.now();
  host.on('close', (code) => {
    log(`The host exited (code ${code ?? 0}).`);
    // Quitting within a couple of seconds of a clean start is almost always the
    // single-instance lock: another SpaleVoice already has it, so this one
    // handed over and left. Without saying so, the whole run looks like it
    // silently did nothing — while the copy that already exists sits there
    // being mistaken for this one.
    if (code === 0 && Date.now() - launchedAt < 2500) {
      log('It quit immediately — another SpaleVoice is already running. Close that one first.');
    }
    shutdown(code ?? 0);
  });
  renderer.on('close', (code) => {
    if (!shuttingDown) { logErr(`Renderer exited unexpectedly (code ${code ?? 0}).`); shutdown(code ?? 1); }
  });
}

main().catch((err) => { console.error(`[spalevoice] Error: ${err.message}`); process.exit(1); });
