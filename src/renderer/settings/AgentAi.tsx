import React, { useCallback, useEffect, useRef, useState } from 'react';
import { Activity, AlertTriangle, Check, Eye, EyeOff, LogIn, Pencil, Plus, Trash2 } from 'lucide-react';
import { Row, Section, Segmented } from './controls';
import type { AgentCheck, AgentEffort, AgentModel, AgentModels, OwnAi, UserSettings } from '../../shared/types';
import { newServerId } from '../../shared/models';
import { t, type UiLang } from '../../shared/i18n';

// ─── Which AI ────────────────────────────────────────────────────────────────
// Every AI remembers what was chosen for it: its model, how long it thinks,
// whether it runs on a plan or on a key, and the key. Going to another one and
// back finds all of it as it was left. Keys are handed to the host and never
// come back; what is known here is only that there is one.

type Patch = (p: Partial<UserSettings>) => Promise<unknown>;

/** Whom an own AI can be from. `levels` is how far its thinking can be set,
 *  `key` and `address` whether it has one at all. */
const MAKERS: { id: string; name: string; levels: 0 | 3 | 4; key: 'yes' | 'maybe' | 'no'; address?: string }[] = [
  { id: 'gemini', name: 'Google Gemini', levels: 3, key: 'yes' },
  { id: 'openai', name: 'OpenAI', levels: 4, key: 'yes' },
  { id: 'anthropic', name: 'Anthropic', levels: 0, key: 'yes' },
  { id: 'openrouter', name: 'OpenRouter', levels: 3, key: 'yes' },
  { id: 'deepseek', name: 'DeepSeek', levels: 0, key: 'yes' },
  { id: 'vercel', name: 'Vercel AI Gateway', levels: 3, key: 'yes' },
  { id: 'ollama', name: 'Ollama', levels: 0, key: 'no', address: 'http://localhost:11434/v1' },
  { id: 'lmstudio', name: 'LM Studio', levels: 3, key: 'maybe', address: 'http://localhost:1234/v1' },
  { id: 'openai-compatible', name: '', levels: 3, key: 'maybe', address: 'https://example.com/v1' },
];
const makerOf = (id: string) => MAKERS.find((m) => m.id === id) ?? MAKERS[0];

const EFFORTS: AgentEffort[] = ['', 'low', 'medium', 'high', 'xhigh', 'max'];
const upTo = (levels: number) => (levels ? EFFORTS.slice(0, levels + 1) : []);

/** The codes the host and Freefall answer with, and the one for all others. */
const CHECK_CODES = [
  'missing', 'old', 'slow', 'client', 'no-claude', 'claude-signed-out', 'claude-unknown',
  'no-codex', 'codex-signed-out', 'codex-api-key', 'codex-unknown', 'no-key', 'bad-key', 'bad-ai', 'no-ai', 'no-model',
  'unreachable', 'bad-address', 'open-address',
];
/** Those that tell the person to sign in, which is done elsewhere for a program used as it is. */
const SIGNED_OUT = ['codex-signed-out', 'codex-api-key'];
const inWords = (lang: UiLang, why: string | undefined, cli: boolean) =>
  t(lang, `agent.check.${cli && why && SIGNED_OUT.includes(why) ? 'cli.' : ''}${why && CHECK_CODES.includes(why) ? why : 'failed'}`);

/** A line of text that is saved when the person is done with it. */
export const Field: React.FC<{
  value: string;
  placeholder: string;
  label: string;
  list?: AgentModel[];
  onSave: (v: string) => void;
}> = ({ value, placeholder, label, list, onSave }) => {
  const [draft, setDraft] = useState(value);
  const id = React.useId();
  useEffect(() => setDraft(value), [value]);
  const save = () => { if (draft.trim() !== value) onSave(draft.trim()); };
  return (
    <>
      <input
        className="sv-input sv-input-mono"
        value={draft}
        spellCheck={false}
        autoComplete="off"
        placeholder={placeholder}
        aria-label={label}
        list={list?.length ? id : undefined}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={save}
        onKeyDown={(e) => { if (e.key === 'Enter') save(); }}
      />
      {!!list?.length && <Models id={id} list={list} />}
    </>
  );
};

const Models: React.FC<{ id: string; list: AgentModel[] }> = ({ id, list }) => (
  <datalist id={id}>{list.map((m) => <option key={m.id} value={m.id}>{m.name}</option>)}</datalist>
);

/** A key being typed, with the eye that shows it. */
const KeyInput: React.FC<{
  lang: UiLang;
  id?: string;
  value: string;
  placeholder: string;
  onChange: (v: string) => void;
  onEnter: () => void;
}> = ({ lang, id, value, placeholder, onChange, onEnter }) => {
  const [seen, setSeen] = useState(false);
  return (
    <div className="sv-keyinput">
      <input
        id={id}
        type={seen ? 'text' : 'password'}
        className="sv-input sv-input-mono"
        placeholder={placeholder}
        autoComplete="off"
        spellCheck={false}
        aria-label={t(lang, 'agent.key')}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => { if (e.key === 'Enter') onEnter(); }}
      />
      <button className="sv-eye" type="button" onClick={() => setSeen((v) => !v)} aria-label={t(lang, seen ? 'settings.key.hide' : 'settings.key.show')}>
        {seen ? <EyeOff size={13} /> : <Eye size={13} />}
      </button>
    </div>
  );
};

/** One choice of an AI: its name at the left and the control after it. */
const Line: React.FC<{ label: string; children: React.ReactNode }> = ({ label, children }) => (
  <div className="sv-ai-line"><span className="sv-ai-name">{label}</span><div className="sv-ai-what">{children}</div></div>
);

export const AgentAi: React.FC<{ lang: UiLang; s: UserSettings; patch: Patch }> = ({ lang, s, patch }) => {
  const [keys, setKeys] = useState<string[]>([]);
  const [draft, setDraft] = useState('');
  const [check, setCheck] = useState<AgentCheck | null>(null);
  const [busy, setBusy] = useState<'' | 'check' | 'sign'>('');
  const [last, setLast] = useState<'check' | 'sign'>('check'); // which button the answer belongs to
  const asked = useRef(0);

  const own = s.agentAis.find((a) => a.id === s.agentAiId);
  const access = s.agentAi === 'claude' ? s.agentAccess : s.agentAi === 'chatgpt' ? s.agentChatgptAccess : 'key';
  const plan = access === 'plan';
  const program = access !== 'key'; // Claude Code or Codex does it, and not a key of one's own
  const who = s.agentAi === 'other' ? s.agentAiId : s.agentAi;

  const loadKeys = useCallback(async () => {
    try { setKeys((await window.spaleVoice.agentKeys?.()) ?? []); } catch { /* none known */ }
  }, []);
  useEffect(() => { void loadKeys(); }, [loadKeys]);

  const run = async (what: 'check' | 'sign') => {
    const mine = ++asked.current;
    setBusy(what);
    setLast(what);
    setCheck(null);
    let r: AgentCheck;
    try { r = what === 'sign' ? await window.spaleVoice.agentSignIn(s.agentAi) : await window.spaleVoice.agentCheck(); }
    catch { r = { ok: false, why: 'failed' }; }
    if (mine !== asked.current) return;
    setCheck(r);
    setBusy('');
  };

  // An answer about one AI says nothing about another. While the feature is on
  // the new one is asked by itself; while it is off nothing of it runs.
  const about = [s.agentAi, access, who, s.agentCommand, s.agentAi === 'other' ? `${own?.maker} ${own?.model} ${own?.address}` : '',
    s.agentAi === 'chatgpt' && !program ? s.agentOpenaiModel : ''].join('|');
  const before = useRef(about);
  const was = useRef(s.agentEnabled);
  useEffect(() => {
    if (before.current === about && was.current === s.agentEnabled) return;
    before.current = about;
    was.current = s.agentEnabled;
    asked.current += 1;
    setCheck(null);
    setBusy('');
    setDraft('');
    if (s.agentEnabled) void run('check');
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [about, s.agentEnabled]);

  // Who is signed in already is told so, instead of being asked to sign in.
  useEffect(() => {
    if (s.agentEnabled && program) void run('check');
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const saveKey = async (id: string, key: string) => {
    await window.spaleVoice.setAgentKey(id, key);
    setDraft('');
    await loadKeys();
  };

  // ── ChatGPT's models: those of the plan, or those of the key ──
  const hasKey = keys.includes(who);
  const [list, setList] = useState<{ of: string; got: AgentModels | null }>({ of: '', got: null });
  const listOf = s.agentAi === 'chatgpt' ? (program ? 'plan' : hasKey ? 'key' : '') : '';
  useEffect(() => {
    if (!listOf) return undefined;
    let live = true;
    setList((l) => (l.of === listOf ? l : { of: listOf, got: null }));
    void window.spaleVoice.agentModels({ who: 'chatgpt', access: listOf })
      .then((got) => { if (live) setList({ of: listOf, got }); })
      .catch(() => { if (live) setList({ of: listOf, got: { ok: false } }); });
    return () => { live = false; };
  // Signed in or checked: there may be a list now where there was none.
  }, [listOf, check?.ok]);
  const models = (list.of === listOf && list.got?.models) || [];
  const chosen = models.find((m) => m.id === s.agentChatgptModel);

  const efforts: AgentEffort[] = s.agentAi === 'claude' ? EFFORTS
    : s.agentAi === 'other' ? upTo(own ? makerOf(own.maker).levels : 0)
    : program && chosen?.efforts?.length ? EFFORTS.filter((e) => !e || chosen.efforts!.includes(e))
    : EFFORTS.slice(0, 5);
  const set: AgentEffort = s.agentAi === 'claude' ? s.agentEffort : s.agentAi === 'other' ? own?.effort ?? ''
    : program ? s.agentChatgptEffort : s.agentOpenaiEffort;
  // A model that does not go as far gets its furthest.
  const effort = efforts.includes(set) ? set : efforts[efforts.length - 1] ?? '';
  const setEffort = (v: AgentEffort) => void patch(
    s.agentAi === 'claude' ? { agentEffort: v }
      : s.agentAi === 'other' ? { agentAis: s.agentAis.map((a) => (a.id === own?.id ? { ...a, effort: v } : a)) }
      : program ? { agentChatgptEffort: v } : { agentOpenaiEffort: v },
  );

  const said = !check ? '' : !check.ok ? inWords(lang, check.why, access === 'cli')
    : t(lang, `agent.check.ok.${program ? s.agentAi : 'key'}`);
  const answer = (of: 'check' | 'sign') => (
    <>
      {busy === of && <span className="sv-check-line" role="status">{t(lang, of === 'sign' ? 'agent.sign.busy' : 'agent.check.busy')}</span>}
      {said && last === of && (
        <span className={`sv-check-line${check?.ok ? '' : ' fault'}`} role="status">
          {check?.ok ? <Check size={13} /> : <AlertTriangle size={13} />} {said}
        </span>
      )}
    </>
  );
  const wherefound = !!s.agentCommand || check?.why === 'missing' || check?.why === 'old';

  return (
    <Section label={t(lang, 'agent.ai.label')} keywords={t(lang, 'agent.keywords')}>
      <Row
        label={t(lang, 'agent.ai.which')}
        desc={t(lang, `agent.ai.desc.${s.agentAi}${s.agentAi === 'other' || plan ? '' : `.${access}`}`)}
        stacked
        keywords="claude chatgpt codex gemini ollama openrouter anthropic openai model sonnet opus haiku api key sign in plan cli"
      >
        <Segmented
          value={s.agentAi}
          options={[
            { value: 'claude', label: 'Claude' },
            { value: 'chatgpt', label: 'ChatGPT' },
            { value: 'other', label: t(lang, 'agent.ai.other') },
          ]}
          onChange={(v) => void patch({ agentAi: v })}
        />
        {s.agentAi !== 'other' && (
          <div className="sv-ai">
            <Line label={t(lang, 'agent.access')}>
              <Segmented
                compact
                value={access}
                options={[
                  { value: 'cli', label: 'CLI' },
                  // Anthropic lets no other app offer a sign-in with a Claude plan.
                  ...(s.agentAi === 'claude' ? [] : [{ value: 'plan' as const, label: t(lang, 'agent.access.plan') }]),
                  { value: 'key', label: t(lang, 'agent.access.key') },
                ]}
                onChange={(v) => void patch(s.agentAi === 'claude' ? { agentAccess: v === 'key' ? 'key' : 'cli' } : { agentChatgptAccess: v })}
              />
            </Line>
            {plan && (
              <Line label={t(lang, 'agent.account')}>
                {check?.ok ? (
                  <span className="sv-check-line" role="status"><Check size={13} /> {t(lang, 'agent.sign.in')}</span>
                ) : (
                  <button type="button" className="sv-btn solid" disabled={busy === 'check'} onClick={() => void run('sign')}>
                    <LogIn size={13} /> {t(lang, busy === 'sign' ? 'agent.sign.again' : 'agent.sign.do')}
                  </button>
                )}
                {!check?.ok && answer('sign')}
              </Line>
            )}
            {!program && (
              <Line label={t(lang, 'agent.key')}>
                <KeyInput
                  lang={lang}
                  value={draft}
                  placeholder={hasKey ? t(lang, 'models.state.key') : s.agentAi === 'claude' ? 'sk-ant-…' : 'sk-…'}
                  onChange={setDraft}
                  onEnter={() => { if (draft.trim()) void saveKey(who, draft).then(() => run('check')); }}
                />
                {draft.trim() || !hasKey
                  ? <button type="button" className="sv-btn solid" disabled={!draft.trim()} onClick={() => void saveKey(who, draft).then(() => run('check'))}>{t(lang, 'action.save')}</button>
                  : <button type="button" className="sv-btn danger" onClick={() => { asked.current += 1; setCheck(null); setBusy(''); void saveKey(who, ''); }}>{t(lang, 'models.key.remove')}</button>}
              </Line>
            )}
            <Line label={t(lang, 'agent.model')}>
              {s.agentAi === 'claude' ? (
                <>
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
                  <span className="sv-ai-note">{t(lang, `agent.model.${s.agentModel}`)}</span>
                </>
              ) : program ? (
                <select className="sv-select" aria-label={t(lang, 'agent.model')} value={s.agentChatgptModel} onChange={(e) => void patch({ agentChatgptModel: e.target.value })}>
                  <option value="">{t(lang, 'agent.model.auto')}</option>
                  {models.map((m) => <option key={m.id} value={m.id}>{m.name}</option>)}
                  {s.agentChatgptModel && !chosen && <option value={s.agentChatgptModel}>{s.agentChatgptModel}</option>}
                </select>
              ) : (
                <Field
                  value={s.agentOpenaiModel}
                  placeholder="gpt-6-luna"
                  label={t(lang, 'agent.model')}
                  list={models}
                  onSave={(v) => void patch({ agentOpenaiModel: v })}
                />
              )}
            </Line>
            {s.agentAi === 'chatgpt' && program && (
              // The plan's own words about a model; they come in English.
              <span className="sv-ai-about">{chosen ? chosen.about : t(lang, 'agent.model.auto.desc')}</span>
            )}
          </div>
        )}
        {s.agentAi === 'other' && <OwnAis lang={lang} s={s} patch={patch} keys={keys} saveKey={saveKey} recheck={() => void run('check')} />}
      </Row>
      {s.agentAi === 'chatgpt' && program && (
        <Row label={t(lang, 'agent.speed.label')} desc={t(lang, 'agent.speed.desc')} stacked keywords="speed fast priority codex">
          <Segmented<UserSettings['agentChatgptSpeed']>
            value={s.agentChatgptSpeed ?? 'auto'}
            options={[
              { value: 'auto', label: t(lang, 'agent.effort.auto') },
              { value: 'standard', label: t(lang, 'agent.speed.standard') },
              { value: 'fast', label: t(lang, 'agent.speed.fast') },
            ]}
            onChange={(agentChatgptSpeed) => void patch({ agentChatgptSpeed })}
          />
        </Row>
      )}
      {(s.agentAi !== 'other' || own) && (
        <Row
          label={t(lang, 'agent.effort.label')}
          desc={t(lang, efforts.length ? `agent.effort.desc.${effort ? (program ? 'set' : 'set.key') : s.agentAi === 'chatgpt' && !program ? 'other' : s.agentAi}` : 'agent.effort.desc.none')}
          stacked
          keywords="thinking effort reasoning"
        >
          {efforts.length > 0 && (
            <Segmented value={effort} options={efforts.map((e) => ({ value: e, label: t(lang, `agent.effort.${e || 'auto'}`) }))} onChange={setEffort} />
          )}
        </Row>
      )}
      <Row label={t(lang, 'agent.check.label')} desc={t(lang, plan ? 'agent.check.desc' : `agent.check.desc.${access}`)} stacked>
        <div className="sv-check">
          <button type="button" className="sv-btn" disabled={busy === 'check'} onClick={() => void run('check')}>
            <Activity size={13} /> {t(lang, 'agent.check.do')}
          </button>
          {answer('check')}
        </div>
        {wherefound && (
          <Field value={s.agentCommand} placeholder="C:\...\freefall.exe" label={t(lang, 'agent.command')} onSave={(v) => void patch({ agentCommand: v })} />
        )}
      </Row>
    </Section>
  );
};

const NEW: OwnAi = { id: '', name: '', maker: 'gemini', model: '', effort: '', address: '' };

/** The person's own AIs: as many as they like, named as they like, one of them
 *  in use. The list of saved speech servers, with other things in it. */
const OwnAis: React.FC<{
  lang: UiLang;
  s: UserSettings;
  patch: Patch;
  keys: string[];
  saveKey: (id: string, key: string) => Promise<void>;
  recheck: () => void;
}> = ({ lang, s, patch, keys, saveKey, recheck }) => {
  const ais = s.agentAis;
  const [form, setForm] = useState<OwnAi | null>(null);
  const [key, setKey] = useState('');
  const [found, setFound] = useState<{ of: string; got: AgentModels | null }>({ of: '', got: null });
  const at = React.useId();
  const draft = form ?? (ais.length ? null : NEW);
  const maker = makerOf(draft?.maker ?? '');
  const nameOf = (m: (typeof MAKERS)[number]) => m.name || t(lang, 'agent.own.compatible');
  const label = (a: OwnAi) => a.name || a.model;
  const close = () => { setForm(null); setKey(''); };
  const change = (p: Partial<OwnAi>) => draft && setForm({ ...draft, ...p });

  // What there is to choose from, once it can be asked: the maker lists its
  // models only to a key, a server only at its address.
  const hasKey = !!draft?.id && keys.includes(draft.id);
  const can = !!draft && (maker.key !== 'yes' || hasKey || key.trim().length > 12) && (maker.id !== 'openai-compatible' || /^https?:\/\/.+/i.test(draft.address.trim()));
  const of = can ? JSON.stringify([draft!.id, maker.id, draft!.address.trim(), key.trim()]) : '';
  useEffect(() => {
    if (!of) { setFound({ of: '', got: null }); return undefined; }
    let live = true;
    const [who, m, address, typed] = JSON.parse(of) as string[];
    // Not at every letter of an address that is being typed.
    const timer = setTimeout(() => {
      void window.spaleVoice.agentModels({ who, maker: m, address }, typed)
        .then((got) => { if (live) setFound({ of, got }); })
        .catch(() => { if (live) setFound({ of, got: { ok: false } }); });
    }, 600);
    return () => { live = false; clearTimeout(timer); };
  }, [of]);
  const models = (found.of === of && found.got?.models) || [];
  const fault = found.of === of && found.got && !found.got.ok ? inWords(lang, found.got.why, false) : '';

  const ready = !!draft && !!draft.model.trim() && (maker.id !== 'openai-compatible' || !!draft.address.trim());
  const save = async () => {
    if (!draft || !ready) return;
    const id = draft.id || newServerId();
    const ai: OwnAi = { ...draft, id, name: draft.name.trim(), model: draft.model.trim(), address: maker.address ? draft.address.trim() : '' };
    // The key first, so that the AI is never in use without it.
    if (key.trim()) await saveKey(id, key);
    const same = ais.find((a) => a.id === id);
    const again = !!key.trim() && id === s.agentAiId && same?.maker === ai.maker && same.model === ai.model && same.address === ai.address;
    await patch(draft.id ? { agentAis: ais.map((a) => (a.id === id ? ai : a)) } : { agentAis: [...ais, ai], agentAiId: id });
    close();
    if (again) recheck(); // nothing else changed that would have it asked
  };
  const remove = async (a: OwnAi) => {
    await patch({ agentAis: ais.filter((x) => x.id !== a.id) });
    await saveKey(a.id, '');
    close();
  };
  const onEnter = (e: React.KeyboardEvent) => { if (e.key === 'Enter') void save(); };

  return (
    <div className="sv-ai">
      {ais.length > 0 && (
        <div className="sv-mp-srvlist" role="list">
          {ais.map((a) => {
            const on = a.id === s.agentAiId;
            return (
              <div key={a.id} role="listitem" className={`sv-mp-srv${on ? ' on' : ''}${a.id === draft?.id ? ' sel' : ''}`}>
                <button type="button" className="sv-mp-srv-main" aria-pressed={on} aria-label={t(lang, 'models.server.use', { name: label(a) })} onClick={() => { if (!on) void patch({ agentAiId: a.id }); }}>
                  <span className={`sv-mp-srv-dot${on ? ' on' : ''}`} aria-hidden="true" />
                  <span className="sv-mp-srv-text">
                    <span className="sv-mp-srv-name">{label(a)}</span>
                    <span className="sv-mp-srv-addr">{nameOf(makerOf(a.maker))} · {a.model}</span>
                  </span>
                </button>
                <button type="button" className="sv-icon-btn" title={t(lang, 'models.server.edit', { name: label(a) })} aria-label={t(lang, 'models.server.edit', { name: label(a) })} onClick={() => { setKey(''); setForm(form?.id === a.id ? null : a); }}><Pencil size={13} /></button>
                <button type="button" className="sv-icon-btn danger" title={t(lang, 'models.server.forget', { name: label(a) })} aria-label={t(lang, 'models.server.forget', { name: label(a) })} onClick={() => void remove(a)}><Trash2 size={13} /></button>
              </div>
            );
          })}
        </div>
      )}
      {draft ? (
        <div className="sv-mp-server">
          <div className="sv-mp-srv-head">{draft.id ? t(lang, 'models.server.editing', { name: label(ais.find((a) => a.id === draft.id) ?? draft) }) : t(lang, 'agent.own.new')}</div>
          <div className="sv-mp-fields">
            <label className="sv-mp-field-label" htmlFor={`${at}n`}>{t(lang, 'models.server.label')}</label>
            <input id={`${at}n`} type="text" className="sv-input" placeholder={t(lang, 'agent.own.name')} autoComplete="off" spellCheck={false} maxLength={60} value={draft.name} onChange={(e) => change({ name: e.target.value })} onKeyDown={onEnter} />
            <label className="sv-mp-field-label" htmlFor={`${at}f`}>{t(lang, 'agent.own.from')}</label>
            <select id={`${at}f`} className="sv-select" value={draft.maker} onChange={(e) => change({ maker: e.target.value, model: '', address: '' })}>
              {MAKERS.map((m) => <option key={m.id} value={m.id}>{nameOf(m)}</option>)}
            </select>
            {maker.address && (
              <>
                <label className="sv-mp-field-label" htmlFor={`${at}a`}>{t(lang, 'models.server.address')}</label>
                <input id={`${at}a`} type="text" className="sv-input sv-input-mono" placeholder={maker.address} autoComplete="off" spellCheck={false} value={draft.address} onChange={(e) => change({ address: e.target.value })} onKeyDown={onEnter} />
              </>
            )}
            {maker.key !== 'no' && (
              <>
                <label className="sv-mp-field-label" htmlFor={`${at}k`}>{t(lang, 'agent.key')}</label>
                <KeyInput lang={lang} id={`${at}k`} value={key} placeholder={hasKey ? t(lang, 'models.state.key') : maker.key === 'maybe' ? t(lang, 'models.server.key.optional') : ''} onChange={setKey} onEnter={() => void save()} />
              </>
            )}
            <label className="sv-mp-field-label" htmlFor={`${at}m`}>{t(lang, 'agent.model')}</label>
            <div>
              <input id={`${at}m`} type="text" className="sv-input sv-input-mono" list={models.length ? `${at}l` : undefined} placeholder={t(lang, models.length ? 'agent.own.pick' : 'agent.own.model')} autoComplete="off" spellCheck={false} value={draft.model} onChange={(e) => change({ model: e.target.value })} onKeyDown={onEnter} />
              {models.length > 0 && <Models id={`${at}l`} list={models} />}
            </div>
          </div>
          {fault && <span className="sv-check-line fault" role="status"><AlertTriangle size={13} /> {fault}</span>}
          <div className="sv-btnrow">
            <button type="button" className="sv-btn solid" disabled={!ready} onClick={() => void save()}>{t(lang, 'action.save')}</button>
            {hasKey && <button type="button" className="sv-btn danger" onClick={() => void saveKey(draft.id, '')}>{t(lang, 'models.key.remove')}</button>}
            {ais.length > 0 && <button type="button" className="sv-btn" onClick={close}>{t(lang, 'action.cancel')}</button>}
          </div>
        </div>
      ) : (
        <button type="button" className="sv-btn sv-ai-add" onClick={() => { setKey(''); setForm(NEW); }}><Plus size={13} /> {t(lang, 'agent.own.add')}</button>
      )}
    </div>
  );
};

/** What it was told to remember. Every note can be read, changed and removed
 *  here, and is never anything the person cannot see. */
export const AgentNotes: React.FC<{ lang: UiLang; notes: string[]; onChange: (next: string[]) => void }> = ({ lang, notes, onChange }) => {
  const [add, setAdd] = useState('');
  const [editing, setEditing] = useState<{ was: string; now: string } | null>(null);
  const clean = (x: string) => x.trim().replace(/\s+/g, ' ').slice(0, 1000);
  const put = () => {
    const note = clean(add);
    setAdd('');
    if (note && !notes.includes(note)) onChange([...notes, note]);
  };
  const keep = () => {
    if (!editing) return;
    const now = clean(editing.now);
    setEditing(null);
    if (now && now !== editing.was) onChange(notes.filter((n) => n !== now).map((n) => (n === editing.was ? now : n)));
  };
  return (
    <div className="sv-ai">
      {notes.length > 0 && (
        <div className="sv-mp-srvlist" role="list">
          {notes.map((n) => (
            <div key={n} role="listitem" className="sv-mp-srv sv-note">
              {editing?.was === n ? (
                <input
                  className="sv-input"
                  autoFocus
                  maxLength={1000}
                  aria-label={t(lang, 'agent.memory.edit')}
                  value={editing.now}
                  onChange={(e) => setEditing({ was: n, now: e.target.value })}
                  onBlur={keep}
                  onKeyDown={(e) => { if (e.key === 'Enter') keep(); else if (e.key === 'Escape') { e.stopPropagation(); setEditing(null); } }}
                />
              ) : <span className="sv-note-text">{n}</span>}
              <button type="button" className="sv-icon-btn" title={t(lang, 'agent.memory.edit')} aria-label={t(lang, 'agent.memory.edit')} onClick={() => setEditing({ was: n, now: n })}><Pencil size={13} /></button>
              <button type="button" className="sv-icon-btn danger" title={t(lang, 'agent.memory.forget')} aria-label={t(lang, 'agent.memory.forget')} onClick={() => onChange(notes.filter((x) => x !== n))}><Trash2 size={13} /></button>
            </div>
          ))}
        </div>
      )}
      {notes.length < 100 && (
        <div className="sv-note-add">
          <input className="sv-input" maxLength={1000} placeholder={t(lang, 'agent.memory.add')} aria-label={t(lang, 'agent.memory.add')} value={add} onChange={(e) => setAdd(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') put(); }} />
          <button type="button" className="sv-btn" disabled={!add.trim()} onClick={put}><Plus size={13} /> {t(lang, 'agent.memory.put')}</button>
        </div>
      )}
    </div>
  );
};
