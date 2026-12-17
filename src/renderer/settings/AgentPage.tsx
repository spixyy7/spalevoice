import React, { useRef, useState } from 'react';
import { X } from 'lucide-react';
import { Row, Section, Segmented, SwitchRow } from './controls';
import { AgentAi, AgentNotes } from './AgentAi';
import { ArrowColors } from './ArrowColors';
import type { UserSettings } from '../../shared/types';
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

export const AgentPage: React.FC<{
  lang: UiLang;
  s: UserSettings;
  patch: Patch;
  /** The shortcut list of an action; it belongs to the window, which knows what
   *  every other shortcut is. */
  shortcut: (key: 'hotkeyAgent' | 'hotkeyAgentMute' | 'hotkeyAgentStop') => React.ReactNode;
}> = ({ lang, s, patch, shortcut }) => {
  // The person's own mouse and keyboard on the whole screen, as the host reads it.
  const anywhere = s.agentHands === 'screen' && s.agentSight === 'screen' && s.agentPictures && s.agentSwitch;
  const may = [
    { value: 'ask' as const, label: t(lang, 'agent.ask') },
    { value: 'always' as const, label: t(lang, 'agent.always') },
    { value: 'never' as const, label: t(lang, 'agent.never') },
  ];

  return (
    <>
      <Section label={t(lang, 'nav.agent')} plain keywords={t(lang, 'agent.keywords')}>
        <SwitchRow
          label={<>{t(lang, 'agent.on.label')} <span className="sv-nav-tag">{t(lang, 'agent.test')}</span></>}
          desc={t(lang, 'agent.on.desc')}
          checked={s.agentEnabled}
          onChange={(v) => void patch({ agentEnabled: v })}
        />
        <Row label={t(lang, 'agent.key.label')} desc={t(lang, s.agentTalk ? 'agent.key.desc.talk' : 'agent.key.desc')}>{shortcut('hotkeyAgent')}</Row>
        <SwitchRow label={t(lang, 'agent.talk.label')} desc={t(lang, 'agent.talk.desc')} checked={s.agentTalk} onChange={(v) => void patch({ agentTalk: v })} />
        {s.agentTalk && (
          <SwitchRow label={t(lang, 'agent.realtime.label')} desc={t(lang, 'agent.realtime.desc')} checked={s.agentRealtime} onChange={(v) => void patch({ agentRealtime: v })} />
        )}
        {s.agentTalk && !s.agentRealtime && (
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
      </Section>

      <AgentAi lang={lang} s={s} patch={patch} />

      <Section label={t(lang, 'agent.memory')} keywords={t(lang, 'agent.keywords')}>
        <SwitchRow label={t(lang, 'agent.memory.label')} desc={t(lang, 'agent.memory.desc')} checked={s.agentMemory} onChange={(v) => void patch({ agentMemory: v })} />
        {(s.agentMemory || s.agentNotes.length > 0) && (
          <Row label={t(lang, 'agent.memory.notes')} desc={t(lang, s.agentNotes.length ? 'agent.memory.notes.desc' : 'agent.memory.none')} stacked keywords="remember memorize note forget">
            <AgentNotes lang={lang} notes={s.agentNotes} onChange={(v) => void patch({ agentNotes: v })} />
          </Row>
        )}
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
        {s.agentSight === 'screen' && (
          <Row label={t(lang, 'agent.hands.label')} desc={t(lang, `agent.hands.desc.${anywhere ? 'screen' : 'app'}`)} stacked keywords="anywhere mouse keyboard taskbar whole control">
            <Segmented
              value={anywhere ? 'screen' : 'app'}
              options={[
                { value: 'app', label: t(lang, 'agent.hands.app') },
                { value: 'screen', label: t(lang, 'agent.hands.screen') },
              ]}
              // Anywhere means other apps too.
              onChange={(v) => void patch(v === 'screen' ? { agentHands: v, agentSwitch: true } : { agentHands: v })}
            />
          </Row>
        )}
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
        <SwitchRow label={t(lang, 'agent.arrow.label')} desc={t(lang, 'agent.arrow.desc')} checked={s.agentArrow} onChange={(v) => void patch({ agentArrow: v })} />
        {s.agentArrow && (
          <Row label={t(lang, 'agent.arrow.color')} keywords={t(lang, 'agent.arrow.label')}>
            <ArrowColors lang={lang} value={s.agentArrowColor} own={s.agentArrowColors} onChange={(v) => void patch(v)} />
          </Row>
        )}
        <SwitchRow label={t(lang, 'agent.frame.label')} desc={t(lang, 'agent.frame.desc')} checked={s.agentFrame} onChange={(v) => void patch({ agentFrame: v })} />
      </Section>

      <Section label={t(lang, 'agent.does')} keywords={t(lang, 'agent.keywords')}>
        <Row label={t(lang, 'agent.switch.label')} desc={t(lang, anywhere ? 'agent.switch.desc.anywhere' : s.agentSwitch && !s.agentSwitchAsk ? 'agent.switch.desc.always' : 'agent.switch.desc')}>
          <Segmented
            value={!s.agentSwitch ? 'never' : anywhere || !s.agentSwitchAsk ? 'always' : 'ask'}
            // Anywhere on the screen, it goes to another app by clicking it.
            options={anywhere ? may.slice(1) : may}
            onChange={(v) => void patch(v === 'never' ? { agentSwitch: false } : { agentSwitch: true, agentSwitchAsk: v === 'ask' })}
          />
        </Row>
        <SwitchRow label={t(lang, 'agent.press.label')} desc={t(lang, 'agent.press.desc')} checked={s.agentPress} onChange={(v) => void patch({ agentPress: v })} />
        <SwitchRow label={t(lang, 'agent.type.label')} desc={t(lang, 'agent.type.desc')} checked={s.agentType} onChange={(v) => void patch({ agentType: v })} />
        <SwitchRow label={t(lang, 'agent.keys.label')} desc={t(lang, 'agent.keys.desc')} checked={s.agentKeys} onChange={(v) => void patch({ agentKeys: v })} />
        <SwitchRow label={t(lang, 'agent.scroll.label')} desc={t(lang, 'agent.scroll.desc')} checked={s.agentScroll} onChange={(v) => void patch({ agentScroll: v })} />
        <Row label={t(lang, 'agent.send.label')} desc={t(lang, 'agent.send.desc')}>
          <Segmented value={s.agentSend} options={may} onChange={(v) => void patch({ agentSend: v })} />
        </Row>
        <Row label={t(lang, 'agent.delete.label')} desc={t(lang, 'agent.delete.desc')}>
          <Segmented value={s.agentDelete} options={may} onChange={(v) => void patch({ agentDelete: v })} />
        </Row>
        <Row label={t(lang, 'agent.pay.label')} desc={t(lang, 'agent.pay.desc')}>
          <Segmented value={s.agentPay} options={may} onChange={(v) => void patch({ agentPay: v })} />
        </Row>
        <Row label={t(lang, 'agent.other.label')} desc={t(lang, 'agent.other.desc')}>
          <Segmented value={s.agentOther} options={may} onChange={(v) => void patch({ agentOther: v })} />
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
