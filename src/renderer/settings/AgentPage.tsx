import React, { useEffect, useRef, useState } from 'react';
import { Activity, AlertTriangle, Check, X } from 'lucide-react';
import { Row, Section, Segmented, SwitchRow } from './controls';
import type { AgentCheck, UserSettings } from '../../shared/types';
import { t, type UiLang } from '../../shared/i18n';

// ─── AI control ──────────────────────────────────────────────────────────────
// Off until somebody switches it on, and everything it is allowed is on this one
// page, readable BEFORE the switch is touched: which AI, which apps, what it may
// see of them and what it may do there. The host enforces the app lists and
// Freefall the rest; nothing here is a request to the AI to behave.

type Patch = (p: Partial<UserSettings>) => Promise<unknown>;

const sameApp = (a: string, b: string) => {
  const bare = (x: string) => x.trim().toLowerCase().replace(/\.exe$/, '');
  return bare(a) === bare(b);
};

/** Programs by name, as the tags the filler words are. While something is being
 *  typed it offers the open programs that fit, because nobody should have to
 *  know that Word is called WINWORD. */
const AppNames: React.FC<{
  lang: UiLang;
  names: string[];
  label: string;
  onChange: (next: string[]) => void;
}> = ({ lang, names, label, onChange }) => {
  const [draft, setDraft] = useState('');
  const [open, setOpen] = useState<string[] | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const add = (raw: string) => {
    setDraft('');
    const next = [...names];
    for (const n of raw.split(/[,\n]/).map((x) => x.trim().replace(/\.exe$/i, '')).filter(Boolean)) {
      if (!next.some((x) => sameApp(x, n))) next.push(n);
    }
    if (next.length !== names.length) onChange(next);
  };
  const typed = draft.trim().toLowerCase();
  const offer = !typed ? [] : (open ?? []).filter((a) => a.toLowerCase().includes(typed) && !names.some((n) => sameApp(n, a)));
  return (
    <div
      className="sv-apps"
      ref={box}
      onFocus={() => {
        if (!open) void window.spaleVoice.agentApps?.().then(setOpen).catch(() => setOpen([]));
      }}
      onBlur={(e) => {
        if (box.current?.contains(e.relatedTarget as Node | null)) return;
        setOpen(null);
        if (draft.trim()) add(draft);
      }}
    >
      <div className="sv-tags" onClick={(e) => (e.currentTarget.querySelector('input') as HTMLInputElement | null)?.focus()}>
        {names.map((n) => (
          <span key={n} className="sv-tag">
            {n}
            <button
              type="button"
              aria-label={t(lang, 'agent.apps.remove', { app: n })}
              title={t(lang, 'agent.apps.remove', { app: n })}
              // Taking one away is not the beginning of adding another.
              onClick={(e) => { e.stopPropagation(); onChange(names.filter((x) => x !== n)); }}
            ><X size={11} /></button>
          </span>
        ))}
        <input
          className="sv-tag-input"
          value={draft}
          spellCheck={false}
          placeholder={t(lang, 'agent.apps.add')}
          aria-label={label}
          onChange={(e) => (/[,\n]/.test(e.target.value) ? add(e.target.value) : setDraft(e.target.value))}
          onKeyDown={(e) => {
            if (e.key === 'Enter') { e.preventDefault(); add(draft); }
            else if (e.key === 'Backspace' && !draft && names.length) onChange(names.slice(0, -1));
          }}
        />
      </div>
      {offer.length > 0 && (
        <div className="sv-apps-open">
          <span>{t(lang, 'agent.apps.open')}</span>
          {offer.map((a) => (
            // Pressed, not clicked: the press would take the focus off the
            // field, and the list would be gone before the click landed.
            <button key={a} type="button" className="sv-link" onMouseDown={(e) => { e.preventDefault(); add(a); }}>{a}</button>
          ))}
        </div>
      )}
    </div>
  );
};

/** A line of text that is saved when the person is done with it. */
const Field: React.FC<{ value: string; placeholder: string; label: string; onSave: (v: string) => void }> = ({ value, placeholder, label, onSave }) => {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const save = () => { if (draft.trim() !== value) onSave(draft.trim()); };
  return (
    <input
      className="sv-input sv-input-mono"
      value={draft}
      spellCheck={false}
      placeholder={placeholder}
      aria-label={label}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={save}
      onKeyDown={(e) => { if (e.key === 'Enter') save(); }}
    />
  );
};

type Effort = UserSettings['agentEffort'];

/** How much each AI can be told to think. Not all of them know every step. */
const EFFORTS: Record<UserSettings['agentAi'], Effort[]> = {
  claude: ['', 'low', 'medium', 'high', 'xhigh', 'max'],
  chatgpt: ['', 'low', 'medium', 'high', 'xhigh'],
  other: ['', 'low', 'medium', 'high'],
};

/** The codes the host and Freefall answer a check with, and the one for all
 *  the others. */
const CHECK_CODES = [
  'missing', 'old', 'slow', 'client', 'no-claude', 'claude-signed-out', 'claude-unknown',
  'no-codex', 'codex-signed-out', 'codex-api-key', 'codex-unknown', 'no-key', 'bad-ai',
];

export const AgentPage: React.FC<{
  lang: UiLang;
  s: UserSettings;
  patch: Patch;
  /** The shortcut list of an action; it belongs to the window, which knows what
   *  every other shortcut is. */
  shortcut: (key: 'hotkeyAgent' | 'hotkeyAgentMute' | 'hotkeyAgentStop') => React.ReactNode;
}> = ({ lang, s, patch, shortcut }) => {
  const [check, setCheck] = useState<AgentCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const asked = useRef(0);

  // An answer about Claude says nothing about ChatGPT.
  useEffect(() => { asked.current += 1; setCheck(null); setChecking(false); }, [s.agentAi, s.agentProvider, s.agentCommand]);

  const runCheck = async () => {
    const mine = ++asked.current;
    setChecking(true);
    setCheck(null);
    let r: AgentCheck;
    try { r = await window.spaleVoice.agentCheck(); } catch { r = { ok: false, why: 'missing' }; }
    if (mine !== asked.current) return;
    setCheck(r);
    setChecking(false);
  };

  const checkLine = !check ? '' : check.ok
    ? t(lang, `agent.check.ok.${s.agentAi}`)
    : t(lang, `agent.check.${CHECK_CODES.includes(check.why ?? '') ? check.why : 'failed'}`);
  const efforts = EFFORTS[s.agentAi];
  // Chosen for another AI that goes further: this one's furthest is what it gets.
  const effort = efforts.includes(s.agentEffort) ? s.agentEffort : efforts[efforts.length - 1];
  const askOrNever = [
    { value: 'ask' as const, label: t(lang, 'agent.ask') },
    { value: 'never' as const, label: t(lang, 'agent.never') },
  ];
  const wherefound = !!s.agentCommand || check?.why === 'missing' || check?.why === 'old';

  return (
    <>
      <Section label={t(lang, 'nav.agent')} plain keywords={t(lang, 'agent.keywords')}>
        <SwitchRow
          label={<>{t(lang, 'agent.on.label')} <span className="sv-nav-tag">{t(lang, 'agent.test')}</span></>}
          desc={t(lang, 'agent.on.desc')}
          checked={s.agentEnabled}
          onChange={(v) => { void patch({ agentEnabled: v }); if (v) void runCheck(); }}
        />
        <Row label={t(lang, 'agent.key.label')} desc={t(lang, s.agentTalk ? 'agent.key.desc.talk' : 'agent.key.desc')}>{shortcut('hotkeyAgent')}</Row>
        <SwitchRow label={t(lang, 'agent.talk.label')} desc={t(lang, 'agent.talk.desc')} checked={s.agentTalk} onChange={(v) => void patch({ agentTalk: v })} />
        {s.agentTalk && (
          <Row label={t(lang, 'agent.pause.label')} desc={t(lang, 'agent.pause.desc')}>
            <Segmented
              value={String(s.agentPause)}
              options={['1', '2', '3'].map((n) => ({ value: n, label: t(lang, 'agent.pause.s', { n }) }))}
              onChange={(v) => void patch({ agentPause: Number(v) })}
            />
          </Row>
        )}
        <Row label={t(lang, 'agent.mutekey.label')} desc={t(lang, 'agent.mutekey.desc')}>{shortcut('hotkeyAgentMute')}</Row>
        <Row label={t(lang, 'agent.stopkey.label')} desc={t(lang, 'agent.stopkey.desc')}>{shortcut('hotkeyAgentStop')}</Row>
        <Row label={t(lang, 'agent.ai.label')} desc={t(lang, `agent.ai.desc.${s.agentAi}`)} stacked keywords="claude chatgpt codex gemini ollama openrouter anthropic openai model sonnet opus haiku">
          <Segmented
            value={s.agentAi}
            options={[
              { value: 'claude', label: 'Claude' },
              { value: 'chatgpt', label: 'ChatGPT' },
              { value: 'other', label: t(lang, 'agent.ai.other') },
            ]}
            onChange={(v) => void patch({ agentAi: v })}
          />
          {s.agentAi === 'claude' && (
            <div className="sv-fill-line sv-agent-model">
              <span className="sv-fill-label">{t(lang, 'agent.model')}</span>
              <Segmented
                compact
                value={s.agentModel}
                options={[
                  { value: 'haiku', label: 'Haiku' },
                  { value: 'sonnet', label: 'Sonnet' },
                  { value: 'opus', label: 'Opus' },
                ]}
                onChange={(v) => void patch({ agentModel: v })}
              />
              <span className="sv-fill-sample">{t(lang, `agent.model.${s.agentModel}`)}</span>
            </div>
          )}
          {s.agentAi === 'other' && (
            <Field value={s.agentProvider} placeholder="gemini:gemini-3-flash" label={t(lang, 'agent.ai.other')} onSave={(v) => void patch({ agentProvider: v })} />
          )}
        </Row>
        <Row label={t(lang, 'agent.effort.label')} desc={t(lang, `agent.effort.desc.${effort ? 'set' : s.agentAi}`)} stacked keywords="thinking effort reasoning">
          <Segmented
            value={effort}
            options={efforts.map((e) => ({ value: e, label: t(lang, `agent.effort.${e || 'auto'}`) }))}
            onChange={(v) => void patch({ agentEffort: v })}
          />
        </Row>
        <Row label={t(lang, 'agent.check.label')} desc={t(lang, 'agent.check.desc')} stacked>
          <div className="sv-check">
            <button type="button" className="sv-btn" disabled={checking} onClick={() => void runCheck()}>
              <Activity size={13} /> {t(lang, 'agent.check.do')}
            </button>
            {checking && <span className="sv-check-line">{t(lang, 'agent.check.busy')}</span>}
            {checkLine && (
              <span className={`sv-check-line${check?.ok ? '' : ' fault'}`} role="status">
                {check?.ok ? <Check size={13} /> : <AlertTriangle size={13} />} {checkLine}
              </span>
            )}
          </div>
          {wherefound && (
            <Field value={s.agentCommand} placeholder="C:\...\freefall.exe" label={t(lang, 'agent.command')} onSave={(v) => void patch({ agentCommand: v })} />
          )}
        </Row>
      </Section>

      <Section label={t(lang, 'agent.sees')} keywords={t(lang, 'agent.keywords')}>
        <Row label={t(lang, 'agent.sight.label')} desc={t(lang, `agent.sight.desc.${s.agentSight}`)} stacked keywords="whole entire full screen one app window">
          <Segmented
            value={s.agentSight}
            options={[
              { value: 'app', label: t(lang, 'agent.sight.app') },
              { value: 'screen', label: t(lang, 'agent.sight.screen') },
            ]}
            // The screen is only there as a picture.
            onChange={(v) => void patch(v === 'screen' ? { agentSight: v, agentPictures: true } : { agentSight: v })}
          />
        </Row>
        <Row label={t(lang, 'agent.apps.label')} desc={t(lang, 'agent.apps.desc')} stacked>
          <Segmented
            value={s.agentAppsMode}
            options={[
              { value: 'any', label: t(lang, 'agent.apps.any') },
              { value: 'listed', label: t(lang, 'agent.apps.listed') },
            ]}
            onChange={(v) => void patch({ agentAppsMode: v })}
          />
          {s.agentAppsMode === 'listed' && (
            <AppNames lang={lang} names={s.agentApps} label={t(lang, 'agent.apps.listed')} onChange={(v) => void patch({ agentApps: v })} />
          )}
        </Row>
        <Row label={t(lang, 'agent.blocked.label')} desc={t(lang, 'agent.blocked.desc')} stacked>
          <AppNames lang={lang} names={s.agentBlockedApps} label={t(lang, 'agent.blocked.label')} onChange={(v) => void patch({ agentBlockedApps: v })} />
        </Row>
        <SwitchRow
          label={t(lang, 'agent.pictures.label')}
          desc={t(lang, 'agent.pictures.desc')}
          checked={s.agentPictures}
          onChange={(v) => void patch(v ? { agentPictures: v } : { agentPictures: v, agentSight: 'app' })}
        />
        <SwitchRow label={t(lang, 'agent.frame.label')} desc={t(lang, 'agent.frame.desc')} checked={s.agentFrame} onChange={(v) => void patch({ agentFrame: v })} />
      </Section>

      <Section label={t(lang, 'agent.does')} keywords={t(lang, 'agent.keywords')}>
        <SwitchRow label={t(lang, 'agent.switch.label')} desc={t(lang, 'agent.switch.desc')} checked={s.agentSwitch} onChange={(v) => void patch({ agentSwitch: v })} />
        <SwitchRow label={t(lang, 'agent.press.label')} desc={t(lang, 'agent.press.desc')} checked={s.agentPress} onChange={(v) => void patch({ agentPress: v })} />
        <SwitchRow label={t(lang, 'agent.type.label')} desc={t(lang, 'agent.type.desc')} checked={s.agentType} onChange={(v) => void patch({ agentType: v })} />
        <SwitchRow label={t(lang, 'agent.keys.label')} desc={t(lang, 'agent.keys.desc')} checked={s.agentKeys} onChange={(v) => void patch({ agentKeys: v })} />
        <SwitchRow label={t(lang, 'agent.scroll.label')} desc={t(lang, 'agent.scroll.desc')} checked={s.agentScroll} onChange={(v) => void patch({ agentScroll: v })} />
        <Row label={t(lang, 'agent.send.label')} desc={t(lang, 'agent.send.desc')}>
          <Segmented value={s.agentSend} options={askOrNever} onChange={(v) => void patch({ agentSend: v })} />
        </Row>
        <Row label={t(lang, 'agent.delete.label')} desc={t(lang, 'agent.delete.desc')}>
          <Segmented value={s.agentDelete} options={askOrNever} onChange={(v) => void patch({ agentDelete: v })} />
        </Row>
        <Row label={t(lang, 'agent.pay.label')} desc={t(lang, 'agent.pay.desc')}>
          <Segmented value={s.agentPay} options={askOrNever} onChange={(v) => void patch({ agentPay: v })} />
        </Row>
        <Row label={t(lang, 'agent.time.label')} desc={t(lang, 'agent.time.desc')}>
          <Segmented
            value={String(s.agentMaxMinutes)}
            options={['1', '2', '5'].map((n) => ({ value: n, label: t(lang, 'agent.time.min', { n }) }))}
            onChange={(v) => void patch({ agentMaxMinutes: Number(v) })}
          />
        </Row>
        <p className="sv-seg-hint sv-agent-note">{t(lang, 'agent.note')}</p>
      </Section>
    </>
  );
};
