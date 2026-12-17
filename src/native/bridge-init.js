
(() => {
  const core = () => window.__TAURI__ && window.__TAURI__.core;
  const call = (method, args) => core().invoke('bridge', { method, args });

  const log = (level, message, fault) => {
    try {
      const args = { level, message: String(message).slice(0, 400) };
      if (fault !== undefined) args.fault = String(fault || 'Error').slice(0, 40);
      core().invoke('jslog', args);
    } catch {}
  };
  // Uncaught: logged, and counted as a problem code by its class name only.
  window.addEventListener('error', (e) => log('error', e.message + ' @ ' + e.filename + ':' + e.lineno,
    (e.error && e.error.name) || 'Error'));
  window.addEventListener('unhandledrejection', (e) => log('reject', (e.reason && e.reason.message) || e.reason,
    (e.reason && e.reason.name) || 'rejection'));

  // THE RENDERER'S OWN CONSOLE, IN THE SAME LOG.
  //
  // Under Electron the recorder's warnings — "the runtime refused 16 kHz",
  // "auto-stop: silence limit reached" — went to a terminal somebody could see.
  // In a windowless tray app there is no such terminal, so a question like "why
  // did it stop listening" had no evidence at all on this side.
  //
  // Only warn and error, plus the engine's own [engine]/[recorder] lines: a
  // renderer that logged every frame would fill boot.log in a minute, and the
  // 1 MB cap would then throw away the launch it was written to explain.
  for (const level of ['warn', 'error', 'log']) {
    const original = console[level].bind(console);
    console[level] = (...args) => {
      original(...args);
      try {
        const text = args.map((a) => (typeof a === 'string' ? a : JSON.stringify(a))).join(' ');
        if (level !== 'log' || /^\[(engine|recorder|output|inject)\]/.test(text)) {
          log(level, text);
        }
      } catch { /* an argument that will not stringify is not worth a crash */ }
    };
  }

  // NO BROWSER MENU ON RIGHT-CLICK.
  //
  // WebView2 brings its own — Back, Refresh, Save as, Print — which is a
  // browser's menu inside an application that is not a browser. Electron has
  // none, so every right-click there was the app's own. The bubble draws its
  // own menu (voice:buttonContextMenu) and calls preventDefault itself; this
  // only catches the clicks nothing claimed.
  //
  // A text input keeps its menu: that one is genuinely useful, and Settings is
  // full of fields where copy/paste is the obvious thing to want.
  document.addEventListener('contextmenu', (e) => {
    const el = e.target;
    const editable = el && el.closest && el.closest('input, textarea, [contenteditable="true"]');
    if (!editable) e.preventDefault();
  });

  // ── DRAGGING A FRAMELESS PANEL ────────────────────────────────────────────
  //
  // The onboarding and popup windows draw their own header and drag
  // by `-webkit-app-region: drag` on it. That is a Chromium property Electron
  // acts on; Tauri acts on a `data-tauri-drag-region` attribute instead, which
  // this renderer does not have and must not have to grow.
  //
  // MEASURED: WebView2 does NOT drop the property. getComputedStyle returns
  // "drag" for it (normalised to the unprefixed `app-region`, with both spellings
  // reading back), and it survives in cssText and in cssRules. So the handles can
  // be found at the moment of the press, exactly where the CSS put them, and the
  // renderer ships byte-identical.
  //
  // The walk stops at the FIRST region it meets, so a `no-drag` control sitting
  // inside a drag header — a close button, a tab — is not a drag handle. That
  // ordering is the whole reason to walk rather than to ask the target alone.
  //
  // The bubble is deliberately untouched by this: its CSS uses no app-region,
  // because a non-activating window cannot be moved this way at all. It has its
  // own IPC drag (buttonDragStart/Move/End).
  document.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    let el = e.target;
    while (el && el.nodeType === 1) {
      const cs = getComputedStyle(el);
      const region = (cs.getPropertyValue('app-region')
                   || cs.getPropertyValue('-webkit-app-region') || '').trim();
      if (region === 'no-drag') return;
      if (region === 'drag') { call('__startDrag', []); return; }
      el = el.parentElement;
    }
  });

  // ── THE ONE METHOD THAT MUST NOT RETURN A PROMISE ─────────────────────────
  //
  // main.tsx:15 is `(window.spaleVoice?.role?.() ?? 'engine')`. A Promise is
  // truthy, so handing one back makes EVERY window think it is the engine and
  // mount a second microphone recorder — in the settings window, in the
  // splash, in the crash reporter. The preload answered this from
  // location.search without touching IPC, and so does this.
  //
  // Only a bare URL defaults to the engine. Preserve an explicit unknown
  // role so main.tsx can reject it instead of mounting another recorder.
  //
  // NULL PROTOTYPE, and the lookup below is an OWN-property test. `name in SYNC`
  // walks the prototype chain, so `toString`, `valueOf`, `constructor`,
  // `hasOwnProperty` and `__proto__` all answered TRUE and handed the renderer
  // Object.prototype's builtin instead of forwarding the call — quietly breaking
  // the one invariant this Proxy exists for, that it cannot forget a method.
  const SYNC = Object.assign(Object.create(null), {
    role: () => {
      const r = new URLSearchParams(window.location.search).get('role');
      return r ?? 'engine';
    },
  });

  // ── events ────────────────────────────────────────────────────────────────
  //
  // `onX` in the renderer, a channel name on the wire. The names on the right
  // are what the host emits and must stay byte-identical — they are the
  // contract, colons and all.
  const EVENT_OF = Object.assign(Object.create(null), {
    // engine ⇄ main
    onDictationToggle: 'dictation:toggle',
    onDictationStart: 'dictation:start',
    onDictationStop: 'dictation:stop',
    onDictationCancel: 'dictation:cancel',
    onDictationMute: 'dictation:mute',
    onEngineSetMic: 'engine:setMic',
    // bubble ⇄ main
    onMicLevel: 'voice:micLevel',
    onVoiceStateUpdate: 'voice:stateUpdate',
    // language
    onDictationLang: 'voice:dictationLang',
    // config / settings
    onConfigChanged: 'config:changed',
    onSettingsChanged: 'settings:changed',
    // displays
    onDisplaysChanged: 'displays:changed',
    // splash
    onSplashPhase: 'splash:phase',
    // transcript popup
    onPopupText: 'popup:text',
    // AI control's pill
    onAgentState: 'agent:state',
    onAgentLevel: 'agent:level',
    // local models
    onModelsChanged: 'models:changed',
    // a newer version on its way
    onUpdateProgress: 'update:progress',
    // first run
    onOnboardingGoto: 'onboarding:goto',
  });

  const listeners = new Map();
  let channelOpen = false;

  const openChannel = () => {
    if (channelOpen) return;
    channelOpen = true;
    const ch = new (core().Channel)();
    ch.onmessage = (m) => {
      if (!m || !m.event) return;
      const set = listeners.get(m.event);
      if (!set) return;
      // A copy, so a callback that unsubscribes itself does not disturb the
      // iteration it is being called from.
      //
      // Every SpaleVoice event carries at most ONE value — a level, a state, a
      // settings tree — so the payload goes through whole. The zero-argument
      // triggers (dictation:toggle and friends) send null, and their callbacks
      // take no arguments, so handing one over is harmless.
      for (const cb of Array.from(set)) {
        try { cb(m.payload); } catch (e) { log('event', m.event + ': ' + e); }
      }
    };
    core().invoke('events_subscribe', { channel: ch }).catch(() => { channelOpen = false; });
  };

  const subscribe = (name, cb) => {
    if (typeof cb !== 'function') return () => {};
    const event = EVENT_OF[name] || name;
    let set = listeners.get(event);
    if (!set) { set = new Set(); listeners.set(event, set); }
    set.add(cb);
    openChannel();
    // Synchronous, and it must be: the renderer stores this as a useEffect
    // cleanup.
    return () => { set.delete(cb); };
  };

  const handler = {
    get(_t, name) {
      if (typeof name !== 'string') return undefined;
      // Never look thenable, or `await window.spaleVoice` hangs.
      if (name === 'then' || name === 'toJSON') return undefined;
      if (SYNC[name] !== undefined) return SYNC[name];
      if (/^on[A-Z]/.test(name)) return (cb) => subscribe(name, cb);
      return (...args) => call(name, args);
    },
    // `'role' in window.spaleVoice` and the like, so feature checks behave.
    has(_t, name) { return typeof name === 'string' && name !== 'then'; },
  };

  window.spaleVoice = new Proxy({}, handler);
})();
