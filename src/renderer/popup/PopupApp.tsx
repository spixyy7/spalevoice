import React, { useEffect, useState } from 'react';
import { Copy, CornerDownLeft, X, Check } from 'lucide-react';
import { SpaleLogo } from '../components/SpaleLogo';
import './popup.css';

// The theme rides in on the URL because main resolves it (settings + OS) before
// this window is even created, and asking for it over IPC would mean painting
// one frame of the wrong one. Applied from the component body, which runs
// before React commits anything to the screen — so it is genuinely pre-paint —
// and latched so StrictMode's double render does not repeat the work.
// Not done at module scope on purpose: main.tsx imports every role's app, so a
// side effect out here would also run in the bubble and engine windows.
let themeApplied = false;
function applyUrlTheme(): void {
  if (themeApplied) return;
  themeApplied = true;
  const t = new URLSearchParams(window.location.search).get('theme');
  document.documentElement.setAttribute('data-theme', t === 'light' ? 'light' : 'dark');
}

/**
 * Transcript popup (outputMode === 'popup'). A small frameless plate that shows
 * the recognised transcript with Copy / Insert / Dismiss. The text is pushed in
 * by main once this window has loaded. Esc dismisses.
 *
 * The header strip is the drag region; the close button and every action button
 * opt back out with -webkit-app-region: no-drag (in popup.css). Losing either
 * half of that makes the window either immovable or unclickable, so treat the
 * region rules as load-bearing.
 */
export const PopupApp: React.FC = () => {
  applyUrlTheme();

  const [text, setText] = useState('');
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    document.body.style.background = 'transparent';
    document.documentElement.style.background = 'transparent';
    document.body.style.overflow = 'hidden';
    const off = window.spaleVoice?.onPopupText?.((t) => setText(t || ''));
    return () => { off?.(); };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') window.spaleVoice?.popupDismiss?.(); };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const copy = () => {
    window.spaleVoice?.popupCopy?.(text);
    setCopied(true);
    setTimeout(() => setCopied(false), 1200);
  };
  const insert = () => window.spaleVoice?.popupInsert?.(text);
  const dismiss = () => window.spaleVoice?.popupDismiss?.();

  return (
    <div className="pp-card">
      {/* Silkscreen header: the mark, then the machine naming what this plate
          holds. Mono because it is the app talking about itself. */}
      <div className="pp-head">
        <span className="pp-brand">
          <SpaleLogo size={15} className="pp-mark" />
          <span className="pp-label">Transcript</span>
        </span>
        <button className="pp-x" onClick={dismiss} aria-label="Dismiss"><X size={14} /></button>
      </div>

      {/* The readout. Sans, sentence case: this is your language, not ours. */}
      <div className="pp-body">
        <p className={`pp-text${text ? '' : ' pp-text-empty'}`}>{text || 'Waiting for the transcript…'}</p>
      </div>

      <div className="pp-actions">
        <button className={`pp-btn${copied ? ' pp-btn-done' : ''}`} onClick={copy}>
          {copied ? <Check size={13} /> : <Copy size={13} />}
          {copied ? 'Copied' : 'Copy'}
        </button>
        <button className="pp-btn pp-btn-primary" onClick={insert}>
          <CornerDownLeft size={13} /> Insert
        </button>
        <button className="pp-btn pp-btn-ghost" onClick={dismiss}>Dismiss</button>
      </div>
    </div>
  );
};
