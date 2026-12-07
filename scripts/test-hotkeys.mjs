#!/usr/bin/env node
/**
 * The accelerator vocabulary Settings writes and main registers.
 *
 *   node --test scripts/test-hotkeys.mjs
 *
 * Two sides parse these strings — the capture field in the renderer and the
 * registrar in main — and they only agree because they share this module. The
 * rules worth pinning down are the ones that protect the mouse: the left button
 * is never bindable, and the right and middle buttons (which every program on
 * the machine already uses) may not be bound bare.
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import './test-support.mjs';

const {
  isMouseAccelerator, mouseAccelerator, mouseAcceleratorProblem,
  mouseButtonFromEvent, parseAccelerator, prettyAccelerator, sameAccelerator,
  sameKeys, withPresses, pressesOf,
} = await import('../src/shared/hotkeys.ts');

// ── Parsing ─────────────────────────────────────────────────────────────────

test('a keyboard accelerator splits into modifiers and a key', () => {
  assert.deepEqual(parseAccelerator('Control+Alt+K'), { mods: ['Control', 'Alt'], key: 'K', presses: 1 });
});

test('a bare mouse button parses with no modifiers', () => {
  assert.deepEqual(parseAccelerator('Mouse4'), { mods: [], key: 'Mouse4', presses: 1 });
});

test('the aliases a hand-edited config.json might carry still parse', () => {
  assert.deepEqual(parseAccelerator('Ctrl+Cmd+Mouse5'), { mods: ['Control', 'Super'], key: 'Mouse5', presses: 1 });
});

test('a repeated modifier is not counted twice', () => {
  assert.deepEqual(parseAccelerator('Ctrl+Control+Mouse4'), { mods: ['Control'], key: 'Mouse4', presses: 1 });
});

test('junk in the modifier position is not an accelerator', () => {
  assert.equal(parseAccelerator('Wiggle+K'), null);
  assert.equal(parseAccelerator(''), null);
});

// ── Which registrar serves it ───────────────────────────────────────────────

test('only a mouse tail routes to the mouse watcher', () => {
  assert.equal(isMouseAccelerator('Mouse4'), true);
  assert.equal(isMouseAccelerator('Control+Mouse2'), true);
  assert.equal(isMouseAccelerator('Control+Alt+K'), false);
  assert.equal(isMouseAccelerator('Escape'), false);
  // Not a button we bind — main must hand this to globalShortcut, which will
  // refuse it, rather than to a watcher that would silently do nothing.
  assert.equal(isMouseAccelerator('Mouse1'), false);
});

// ── The rules that protect the mouse ────────────────────────────────────────

test('the left button can never become a hotkey', () => {
  assert.equal(mouseButtonFromEvent(0), null);
});

test('the spare side buttons bind on their own', () => {
  assert.equal(mouseButtonFromEvent(3), 'Mouse4');
  assert.equal(mouseButtonFromEvent(4), 'Mouse5');
  assert.equal(mouseAcceleratorProblem('Mouse4'), null);
  assert.equal(mouseAcceleratorProblem('Mouse5'), null);
});

test('right and middle click refuse to bind bare', () => {
  for (const b of ['Mouse2', 'Mouse3']) {
    const why = mouseAcceleratorProblem(b);
    assert.ok(why && /modifier/i.test(why), `${b} bound with nothing held`);
  }
});

test('right and middle click bind once a modifier is held', () => {
  assert.equal(mouseAcceleratorProblem('Control+Mouse2'), null);
  assert.equal(mouseAcceleratorProblem('Alt+Mouse3'), null);
});

test('the capture field builds the same strings the registrar parses', () => {
  assert.equal(mouseAccelerator('Mouse4', {}), 'Mouse4');
  assert.equal(mouseAccelerator('Mouse5', { ctrl: true, shift: true }), 'Control+Shift+Mouse5');
  assert.equal(mouseAccelerator('Mouse3', { alt: true }), 'Alt+Mouse3');
  // Refused at capture time, so an unusable binding never reaches config.json.
  assert.equal(mouseAccelerator('Mouse3', {}), null);
});

// ── Display ─────────────────────────────────────────────────────────────────

test('a binding reads as the thing you press', () => {
  assert.equal(prettyAccelerator('Control+Alt+K'), 'Ctrl + Alt + K');
  assert.equal(prettyAccelerator('Mouse4'), 'Mouse 4');
  assert.equal(prettyAccelerator('Control+Mouse3'), 'Ctrl + Middle click');
  assert.equal(prettyAccelerator(''), '—');
});

// ── Several bindings per action ─────────────────────────────────────────────

test('one binding is the same binding however it was spelled', () => {
  assert.ok(sameAccelerator('Control+Alt+K', 'Alt+Control+K'));
  assert.ok(sameAccelerator('CmdOrCtrl+Alt+k', 'Control+Alt+K'));
  assert.ok(sameAccelerator('Mouse4', 'Mouse4'));
  assert.ok(!sameAccelerator('Mouse4', 'Control+Mouse4'));
  assert.ok(!sameAccelerator('Control+Alt+K', 'Control+Alt+J'));
});

test('a binding can take any number of quick presses', () => {
  assert.deepEqual(parseAccelerator('3x+Control+Alt+K'), { mods: ['Control', 'Alt'], key: 'K', presses: 3 });
  // What 1.15.23 wrote still reads.
  assert.equal(pressesOf('Double+Mouse5'), 2);
  assert.equal(pressesOf('12X+Mouse5'), 12);
  assert.equal(withPresses('Mouse5', 3), '3x+Mouse5');
  assert.equal(withPresses('Double+Mouse5', 4), '4x+Mouse5');
  assert.equal(withPresses('3x+Mouse5', 1), 'Mouse5');
  assert.ok(isMouseAccelerator('5x+Mouse5'));
  // One press and three presses of a button are two bindings on one button.
  assert.ok(!sameAccelerator('Mouse5', '3x+Mouse5'));
  assert.ok(sameKeys('Mouse5', '3x+Mouse5'));
  assert.ok(sameAccelerator('Double+Alt+Control+K', '2x+Control+Alt+K'));
  // The mouse rules hold however many presses.
  assert.ok(mouseAcceleratorProblem('3x+Mouse3'));
  assert.equal(prettyAccelerator('Double+Mouse5'), '2× Mouse 5');
  assert.equal(prettyAccelerator('4x+Control+Alt+K'), '4× Ctrl + Alt + K');
  assert.equal(parseAccelerator('3x'), null);
  assert.equal(pressesOf('0x+Mouse5'), 1);
});
