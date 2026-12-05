import assert from 'node:assert/strict';
import test from 'node:test';
import fs from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';

const source = fs.readFileSync(new URL('../src/renderer/audio/cues.ts', import.meta.url), 'utf8');
const compiled = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS } }).outputText;

function instrument() {
  const oscillators = [];
  const param = () => ({ value: 0, events: [],
    setValueAtTime(value, time) { this.events.push({ value, time }); },
    linearRampToValueAtTime(value, time) { this.events.push({ value, time }); },
    exponentialRampToValueAtTime(value, time) { this.events.push({ value, time }); },
  });
  const node = () => ({ connect() {}, disconnect() { this.disconnected = true; },
    gain: param(), frequency: param(), Q: param(), threshold: param(), knee: param(),
    ratio: param(), attack: param(), release: param(), start(time) { this.started = time; },
    stop(time) { this.stopped = time; },
  });
  class Context {
    currentTime = 1;
    sampleRate = 24000;
    state = 'running';
    destination = node();
    createGain = node;
    createBiquadFilter = node;
    createConvolver = node;
    createDynamicsCompressor = node;
    createBufferSource = node;
    createOscillator() { const value = node(); oscillators.push(value); return value; }
    createBuffer(channels, length, sampleRate) {
      const data = Array.from({ length: channels }, () => new Float32Array(length));
      return { numberOfChannels: channels, sampleRate, getChannelData: i => data[i] };
    }
  }
  const exports = {};
  vm.runInNewContext(compiled, { exports, window: { AudioContext: Context }, Float32Array });
  return { exports, oscillators };
}

test('existing default selection plays the new single-voice signal for every event', () => {
  for (const kind of ['start', 'stop', 'confirm']) {
    const { exports, oscillators } = instrument();
    exports.setCuePack('bridge'); // saved setting from existing installations
    exports.playCue(kind);
    assert.equal(oscillators.length, 1);
    const osc = oscillators[0];
    assert.ok(osc.stopped > osc.started && osc.stopped - osc.started < 0.5);
    const [from, to] = osc.frequency.events;
    assert.ok(kind === 'stop' ? to.value < from.value : to.value > from.value);
    osc.onended();
    assert.equal(osc.disconnected, true);
  }
});

test('other saved sound selections still play and unknown selections are ignored', () => {
  for (const family of ['spale', 'chime', 'click']) {
    const { exports, oscillators } = instrument();
    exports.setCuePack(family);
    exports.setCuePack('unknown');
    exports.playCue('start');
    assert.ok(oscillators.length > 1);
    assert.ok(oscillators.every(osc => osc.stopped > osc.started));
  }
});

test('unavailable audio is a silent no-op', () => {
  const exports = {};
  vm.runInNewContext(compiled, { exports, window: {} });
  assert.doesNotThrow(() => exports.playCue('start'));
});
