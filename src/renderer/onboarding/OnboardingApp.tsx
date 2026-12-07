import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { Check, ArrowRight, ArrowLeft, KeyRound, Sparkles, X } from 'lucide-react';
import { SpaleLogo } from '../components/SpaleLogo';
import { t, UI_LANGS, UI_LANG_ENDONYM, type UiLang } from '../../shared/i18n';
import { prettyAccelerator } from '../../shared/hotkeys';
import './onboarding.css';

// ─── First run ───────────────────────────────────────────────────────────────
// Language, key, model, done. Four steps because each one is a single decision
// — a form with all four at once is the thing people close.
//
// The motion is a slide-and-fade between steps and nothing else: the design
// language allows exactly one thing that animates forever (the processing
// spinner), and a setup screen is not it. Every animation here is finite and
// caused by the user.

// Each window paints itself: the theme arrives as ?theme= from main, which has
// already resolved 'system' against the OS. Without this the window is dark no
// matter what the person chose, because the dark palette is the :root default.
const URL_THEME = new URLSearchParams(location.search).get('theme');
document.documentElement.setAttribute('data-theme', URL_THEME === 'light' ? 'light' : 'dark');

type Step = 'language' | 'key' | 'model' | 'elevenkey' | 'done';
const ORDER: Step[] = ['language', 'key', 'model', 'elevenkey', 'done'];

/** The three that make sense to offer on day one, each with the one reason
 *  someone would pick it. The full list stays in Settings — a first run is not
 *  the place to compare six models. */
interface Choice {
  value: string;
  name: string;
  tagKey: string;
  price: string;
  /** Whose bill it lands on. Shown because the key they pasted on the previous
   *  screen covers every one of these but the last, and finding that out after
   *  choosing is a bad first minute. */
  via: string;
  ownKey?: boolean;
  detail: Record<UiLang, string>;
}

const CHOICES: Choice[] = [
  {
    value: 'gpt-transcribe',
    name: 'GPT Transcribe',
    tagKey: 'model.tag.smartest',
    price: '$0.27',
    via: 'OpenAI',
    detail: {
      en: 'The safe default. Handles Serbian, English and Chinese well and needs only the key you just entered.',
      sr: 'Sigurna podrazumevana opcija. Dobro hvata srpski, engleski i kineski, i traži samo ključ koji ste uneli.',
      zh: '稳妥的默认选择。塞尔维亚语、英语和中文都表现良好，只需刚才输入的密钥。',
    },
  },
  {
    value: 'scribe-v2',
    name: 'ElevenLabs Scribe v2',
    tagKey: 'model.tag.serbian',
    price: '$0.22',
    via: 'ElevenLabs',
    ownKey: true,
    detail: {
      en: 'The only model with a published Serbian score (4.4% word error rate) — and cheaper. It is a different company, so it needs its own key.',
      sr: 'Jedini model sa objavljenim rezultatom za srpski (4,4% grešaka u rečima) — i jeftiniji. Druga firma, pa traži svoj ključ.',
      zh: '唯一公布了塞尔维亚语成绩的模型（词错误率 4.4%），而且更便宜。属于另一家公司，需要单独的密钥。',
    },
  },
  {
    value: 'gpt-4o-mini-transcribe',
    name: 'GPT-4o Mini Transcribe',
    tagKey: 'model.tag.cheapest',
    price: '$0.18',
    via: 'OpenAI',
    detail: {
      en: 'Quickest and cheapest. Noticeably weaker on accents and on anything that is not English.',
      sr: 'Najbrži i najjeftiniji. Osetno slabiji na naglascima i na svemu što nije engleski.',
      zh: '最快也最便宜。在口音和非英语内容上明显较弱。',
    },
  },
];

export const OnboardingApp: React.FC = () => {
  const [lang, setLang] = useState<UiLang>('en');
  // ?step= jumps straight to one screen. Nothing in the app ever sets it; it
  // exists so scripts/preview.mjs can photograph a step without clicking.
  const [step, setStep] = useState<Step>(() => {
    const s = new URLSearchParams(location.search).get('step');
    return (ORDER as string[]).includes(s ?? '') ? (s as Step) : 'language';
  });
  const [dir, setDir] = useState<1 | -1>(1);
  const [keyInput, setKeyInput] = useState('');
  const [savedKey, setSavedKey] = useState(false);
  const [model, setModel] = useState('gpt-transcribe');
  const [hotkey, setHotkey] = useState('Ctrl+Alt+K');
  const [elevenInput, setElevenInput] = useState('');
  const [hasElevenKey, setHasElevenKey] = useState(false);
  /** Local models already on this machine. Asked for once; the answer arrives
   *  when it arrives and never holds the screen — the scan behind it is
   *  background work by design. */
  const [localReady, setLocalReady] = useState<{ id: string; name: string } | null>(null);
  const [busy, setBusy] = useState(false);
  // Whether this window is a first run or was opened again later from Settings.
  const [inSetup, setInSetup] = useState(true);

  // Start from whatever the OS suggests, so the first screen is usually already
  // in the reader's language — but still ask.
  useEffect(() => {
    let alive = true;
    void window.spaleVoice.getSettings().then((s) => {
      if (!alive) return;
      if (s.uiLanguage) setLang(s.uiLanguage);
      if (s.model) setModel(s.model);
      // The first of its shortcuts is the one the app names, drawn the way
      // Settings draws it (Ctrl + Alt + K, 2× Mouse 5).
      const first = s.hotkeyToggleRecord?.[0] ?? s.hotkeyStart?.[0];
      if (first) setHotkey(prettyAccelerator(first));
      setInSetup(!s.onboarded);
    }).catch(() => {});
    void window.spaleVoice.getConfig().then((c) => {
      if (!alive) return;
      if (c.hasKey) setSavedKey(true);
      if (c.hasElevenKey) setHasElevenKey(true);
    }).catch(() => {});
    // Does this computer already have a model? Somebody with whisper already on
    // disk should be told so here, not sold a download in Settings later.
    void window.spaleVoice.modelsList?.().then((rows) => {
      if (!alive) return;
      const ready = rows.find((r) => r.id !== '__engine__' && r.installed);
      if (ready) setLocalReady({ id: ready.id, name: ready.name });
    }).catch(() => {});
    return () => { alive = false; };
  }, []);

  // Main can send us straight to a step.
  useEffect(() => window.spaleVoice.onOnboardingGoto((next) => {
    if ((ORDER as string[]).includes(next)) { setDir(1); setStep(next as Step); }
  }), []);

  const tr = useCallback((k: string, v?: Record<string, string | number>) => t(lang, k, v), [lang]);

  const go = useCallback((next: Step) => {
    setDir(ORDER.indexOf(next) > ORDER.indexOf(step) ? 1 : -1);
    setStep(next);
  }, [step]);

  const chooseLanguage = useCallback(async (l: UiLang) => {
    setLang(l);
    try { await window.spaleVoice.patchSettings({ uiLanguage: l }); } catch { /* noop */ }
    go('key');
  }, [go]);

  const saveKey = useCallback(async () => {
    const k = keyInput.trim();
    if (!k) return;
    setBusy(true);
    try {
      await window.spaleVoice.setKey(k);
      setSavedKey(true);
      setKeyInput('');
      go('model');
    } catch { /* the Settings window reports key failures properly */ }
    setBusy(false);
  }, [keyInput, go]);

  const chooseModel = useCallback(async (value: string) => {
    setModel(value);
    try { await window.spaleVoice.patchSettings({ model: value }); } catch { /* noop */ }
    // Scribe bills to ElevenLabs, not to the key on the previous screen. Asking
    // now beats letting the first sentence fail with an authorisation error.
    const needsOwn = CHOICES.find((c) => c.value === value)?.ownKey;
    go(needsOwn && !hasElevenKey ? 'elevenkey' : 'done');
  }, [go, hasElevenKey]);

  const saveElevenKey = useCallback(async () => {
    const k = elevenInput.trim();
    if (!k) { go('done'); return; }
    setBusy(true);
    try {
      await window.spaleVoice.setElevenKey(k);
      setHasElevenKey(true);
      setElevenInput('');
      go('done');
    } catch { /* Settings reports key failures properly */ }
    setBusy(false);
  }, [elevenInput, go]);

  const finish = useCallback(async () => {
    setBusy(true);
    try { await window.spaleVoice.patchSettings({ onboarded: true }); } catch { /* noop */ }
    // Main closes it, as the X does. `window.close()` in this webview only
    // empties the page and leaves the window standing, blank.
    window.spaleVoice.closeWindow();
  }, []);

  const index = ORDER.indexOf(step);
  const progress = useMemo(() => ORDER.map((s, i) => (
    <span key={s} className={`sv-ob-tick${i <= index ? ' on' : ''}`} />
  )), [index]);

  // Every step except the first can be walked back out of.
  const canGoBack = inSetup && index > 0;

  return (
    <div className="sv-ob" data-step={step}>
      {/* This is the title bar. There is no system frame — the whole strip
          drags the window, and the X is ours, in our colours.

          Back lives up here rather than beside each step's own buttons: the
          steps have bodies with nothing in common (a language list, a key
          field, cards, a farewell), and a
          way out that moves around is a way out people stop trusting. Left is
          back, right is close, on every screen, always in the same place. */}
      <header className="sv-ob-head">
        {canGoBack && (
          <button
            className="sv-ob-back"
            onClick={() => go(ORDER[index - 1])}
            aria-label={tr('onboard.back')}
            title={tr('onboard.back')}
          >
            <ArrowLeft size={15} />
          </button>
        )}
        <SpaleLogo size={28} className="sv-ob-mark" />
        <span className="sv-ob-word">SPALEVOICE</span>
        <div className="sv-ob-progress">{progress}</div>
        <button
          className="sv-ob-x"
          onClick={() => window.spaleVoice.closeWindow()}
          aria-label={tr('account.close')}
          title={tr('account.close')}
        >
          <X size={15} />
        </button>
      </header>

      <main className={`sv-ob-stage ${dir > 0 ? 'fwd' : 'back'}`} key={step}>
        {step === 'language' && (
          <section className="sv-ob-step">
            <h1>{tr('onboard.language.title')}</h1>
            <p className="sv-ob-sub">{tr('onboard.language.sub')}</p>
            <div className="sv-ob-langs">
              {UI_LANGS.map((l) => (
                <button
                  key={l}
                  className={`sv-ob-lang${lang === l ? ' on' : ''}`}
                  onClick={() => void chooseLanguage(l)}
                >
                  <span className="sv-ob-lang-name">{UI_LANG_ENDONYM[l]}</span>
                  {lang === l && <Check size={14} />}
                </button>
              ))}
            </div>
          </section>
        )}

        {step === 'key' && (
          <section className="sv-ob-step">
            <h1><KeyRound size={20} /> {tr('onboard.key.title')}</h1>
            <p className="sv-ob-sub">{tr('onboard.key.sub')}</p>
            <div className="sv-ob-keyrow">
              <input
                className="sv-ob-input"
                type="password"
                placeholder={savedKey ? '••••••••••••' : tr('onboard.key.placeholder')}
                value={keyInput}
                onChange={(e) => setKeyInput(e.target.value)}
                onKeyDown={(e) => { if (e.key === 'Enter') void saveKey(); }}
                autoFocus
              />
              <button className="sv-ob-btn solid" disabled={!keyInput.trim() || busy} onClick={() => void saveKey()}>
                {tr('action.save')}
              </button>
            </div>
            <p className="sv-ob-hint">{tr('onboard.key.where')}</p>
            <div className="sv-ob-nav end">
              <button className="sv-ob-btn ghost" onClick={() => go('model')}>
                {savedKey ? tr('onboard.next') : tr('onboard.key.skip')} <ArrowRight size={13} />
              </button>
            </div>
          </section>
        )}

        {step === 'model' && (
          <section className="sv-ob-step">
            <h1><Sparkles size={20} /> {tr('onboard.model.title')}</h1>
            <p className="sv-ob-sub">{tr('onboard.model.sub')}</p>
            <div className="sv-ob-cards">
              {CHOICES.map((c) => (
                <button
                  key={c.value}
                  className={`sv-ob-card${model === c.value ? ' on' : ''}`}
                  onClick={() => void chooseModel(c.value)}
                >
                  <span className="sv-ob-tag">{tr(c.tagKey)}</span>
                  <span className="sv-ob-card-name">{c.name}</span>
                  <span className="sv-ob-card-price">{tr('model.perHour', { price: c.price })} · {c.via}</span>
                  <span className="sv-ob-card-detail">{c.detail[lang]}</span>
                  {c.ownKey && <span className="sv-ob-card-warn">{tr('model.needsOwnKey')}</span>}
                </button>
              ))}
              {/* Only when it is true. A card offering something this computer
                  does not have would be an advert, and setup is not the place. */}
              {localReady && (
                <button
                  className={`sv-ob-card${model === `local-${localReady.id}` ? ' on' : ''}`}
                  onClick={() => void chooseModel(`local-${localReady.id}`)}
                >
                  <span className="sv-ob-tag">{tr('model.tag.private')}</span>
                  <span className="sv-ob-card-name">{localReady.name}</span>
                  <span className="sv-ob-card-price">{tr('model.free')} · {tr('model.onThisComputer')}</span>
                  <span className="sv-ob-card-detail">{tr('model.local.detail')}</span>
                </button>
              )}
            </div>
          </section>
        )}

        {step === 'elevenkey' && (
          <section className="sv-ob-step">
            <h1><KeyRound size={20} /> {tr('onboard.eleven.title')}</h1>
            <p className="sv-ob-sub">{tr('onboard.eleven.sub')}</p>
            <div className="sv-ob-keyrow">
              <input
                className="sv-ob-input"
                type="password"
                placeholder={tr('onboard.eleven.placeholder')}
                value={elevenInput}
                onChange={(e) => setElevenInput(e.target.value)}
                onKeyDown={(e) => { if (e.key === 'Enter') void saveElevenKey(); }}
                autoFocus
              />
              <button className="sv-ob-btn solid" disabled={!elevenInput.trim() || busy} onClick={() => void saveElevenKey()}>
                {tr('action.save')}
              </button>
            </div>
            <p className="sv-ob-hint">{tr('onboard.eleven.where')}</p>
            <div className="sv-ob-nav end">
              <button className="sv-ob-btn ghost" onClick={() => go('done')}>
                {tr('onboard.key.skip')} <ArrowRight size={13} />
              </button>
            </div>
          </section>
        )}

        {step === 'done' && (
          <section className="sv-ob-step center">
            <SpaleLogo size={64} className="sv-ob-bigmark sv-mark-draw-run" draw />
            <h1>{tr('onboard.done.title')}</h1>
            <p className="sv-ob-sub">{tr('onboard.done.sub', { hotkey })}</p>
            <button className="sv-ob-btn solid big" disabled={busy} onClick={() => void finish()}>
              {tr('onboard.start')}
            </button>
          </section>
        )}
      </main>
    </div>
  );
};
