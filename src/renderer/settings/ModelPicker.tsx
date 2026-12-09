import React, { useCallback, useEffect, useRef, useState } from 'react';
import { Activity, AlertTriangle, Check, Cpu, Download, Eye, EyeOff, HardDrive, Pencil, Plus, RotateCcw, Search, Trash2 } from 'lucide-react';
import { Disclosure, Row, Segmented, useSearchQuery } from './controls';
import type { DictationLang, LocalModelInfo, PublicConfig, SavedServer, ScanStatus, ServerCheck, ServerModel, SystemCheck, UserSettings } from '../../shared/types';
import { t, type UiLang } from '../../shared/i18n';
import { isLocalModel, isServerModel, newServerId, providerFor, serverBase, serverLabel, SERVER_DEFAULT_MODEL, SERVER_MODEL } from '../../shared/models';
import { codesOf, langName, supportFor } from '../../shared/languages';

// ─── Choosing a model ────────────────────────────────────────────────────────
// The page used to be three stacked groups: a dropdown of cloud models, two
// API-key boxes that were always there, and a table of models kept on this
// computer with a separate "speech engine" to install first. Somebody who only
// wanted a model on their own machine read two password fields and a red "needs
// an API key" before they reached it, and then had three buttons to press in
// the right order (engine, download, use).
//
// It asks one question now — which model — and answers it for the model that
// was picked and for no other: a model kept here says "download it", a cloud
// model says "paste this vendor's key". Nothing else is on the screen. The
// engine arrives with the first Whisper model instead of being a step of its
// own, and the model becomes the one in use the moment what it needs is here.

/** Cloud models, in accuracy order. Only models that actually cover Serbian
 *  are offered — a few that top the English leaderboards (Microsoft
 *  MAI-Transcribe, Deepgram Nova-3) don't list Serbian at all, so picking one
 *  would be a downgrade here, not an upgrade.
 *
 *  The person's own server is not in this list: it is one row with a name of
 *  its own in every language, and it is drawn after these.
 *
 *  The names stay as the provider writes them in every language. The line under
 *  each one is a sentence, and lives in the catalogue as
 *  `settings.model.hint.<value>`. */
export const CLOUD_MODELS: ReadonlyArray<{ value: string; label: string }> = [
  { value: 'gpt-transcribe', label: 'GPT Transcribe' },
  { value: 'gpt-4o-transcribe', label: 'GPT-4o Transcribe' },
  { value: 'gpt-4o-mini-transcribe', label: 'GPT-4o Mini Transcribe' },
  { value: 'scribe-v2', label: 'ElevenLabs Scribe v2' },
];
export const DEFAULT_MODEL: string = CLOUD_MODELS[0].value;

export const ENGINE_ID = '__engine__';

type Where = 'local' | 'cloud';

/** How many languages a model hears, for the corner of its row: "100 languages",
 *  or the one it knows ("English only"). The dictation picker on Home lists
 *  exactly these, so the number here is what somebody will find there. */
const langsLabel = (lang: UiLang, model: string, serverModel = '') => {
  const s = supportFor(model, serverModel);
  const codes = codesOf(s.set);
  return s.auto || codes.length > 1
    ? t(lang, 'models.langs.many', { n: codes.length })
    : t(lang, 'models.langs.one', { language: langName(lang, codes[0], true) });
};

/** A model name as a server compares it: no publisher, no case, `_` as `-`
 *  (`modelKey` in transcribe.rs, which the check uses). */
/** How often the open settings read the own server's model list again. */
const SRV_MODELS_EVERY = 20_000;
const modelKey = (name: string) => (name || '').trim().split('/').pop()!.trim().toLowerCase().replace(/_/g, '-');

const fmtSize = (bytes: number) => {
  const gb = bytes / 1024 ** 3;
  return gb >= 1 ? `${gb.toFixed(1)} GB` : `${Math.round(bytes / 1024 ** 2)} MB`;
};

/** A model kept here can run: the file is whole, and so is the program that
 *  runs it. Parakeet and Cohere bring their own with the download. */
const localReady = (m: LocalModelInfo, engineReady: boolean) =>
  m.installed && (m.engine === 'sherpa' || engineReady);

/** Whether this model could take the next sentence right now — the one
 *  question that decides between "use it" and "here is what it still needs".
 *  Exported because the window keeps the pick while the page is closed and
 *  switches to it when this turns true. */
export function modelReady(value: string, models: LocalModelInfo[] | null, cfg: PublicConfig | null): boolean {
  if (!value) return false;
  if (isLocalModel(value)) {
    const m = models?.find((x) => `local-${x.id}` === value);
    return !!m && localReady(m, !!models?.some((x) => x.id === ENGINE_ID && x.installed));
  }
  switch (providerFor(value)) {
    case 'elevenlabs': return !!cfg?.hasElevenKey;
    // An address is all a server of one's own needs. Its key is optional.
    case 'server': return !!cfg?.hasServer;
    default: return !!cfg?.hasKey;
  }
}

/** The catalogue key for what the provider last said about `model`. The
 *  sentences were written about a vendor's API key, and two of them are wrong
 *  for a server of one's own: nothing has been asked yet is not "API key
 *  saved" when no key is needed, and a 401 is the server refusing whatever key
 *  it was or was not sent. */
export function apiStatusKey(model: string, status: string): string {
  return isServerModel(model) && (status === 'unknown' || status === 'invalid_key')
    ? `settings.api.server.${status}`
    : `settings.api.${status}`;
}

/** The one to take if you do not want to read eight descriptions. It repeats
 *  what the catalogue already says about each model ("the most accurate for
 *  Serbian", "more accurate at English than any Whisper here") for the language
 *  being dictated, and steps down when this computer is too small for it. */
function recommendedFor(lang: DictationLang, where: Where, locals: LocalModelInfo[]): string | null {
  if (where === 'cloud') return lang === 'sr' ? 'scribe-v2' : 'gpt-transcribe';
  const order = lang === 'sr' ? ['large-v3-sr', 'small-sr', 'small']
    : lang === 'en' ? ['parakeet-v2', 'large-v3-turbo', 'small']
    : ['large-v3-turbo', 'medium', 'small'];
  const id = order.find((x) => locals.some((m) => m.id === x && m.enoughRam && (m.installed || m.enoughDisk)));
  return id ? `local-${id}` : null;
}

export const ModelPicker: React.FC<{
  lang: UiLang;
  dictationLang: DictationLang;
  /** The model the next sentence goes to. */
  inUse: string;
  /** The model the person asked for, when it is not in use yet because it is
   *  still waiting for a download or a key. Owned by the window, so leaving
   *  this page during a long download does not forget it. */
  picked: string | null;
  onPick: (value: string) => void;
  cfg: PublicConfig | null;
  /** The person's own server, as saved: its address and the model name it is
   *  asked for. Ordinary settings — only its key is a secret. */
  serverUrl: string;
  serverModel: string;
  /** The servers saved by name, and which one is in use. */
  servers: SavedServer[];
  serverId: string;
  /** Save those. Answers false when it could not, having said so itself. */
  onServer: (p: Partial<Pick<UserSettings, 'serverUrl' | 'serverModel' | 'serverId' | 'servers'>>) => Promise<boolean>;
  models: LocalModelInfo[] | null;
  sys: SystemCheck | null;
  scan: ScanStatus | null;
  onScan: () => void;
  refreshConfig: () => Promise<void>;
  flash: (kind: 'ok' | 'err', msg: string) => void;
}> = ({ lang, dictationLang, inUse, picked, onPick, cfg, serverUrl, serverModel, servers, serverId, onServer, models, sys, scan, onScan, refreshConfig, flash }) => {
  const q = useSearchQuery();
  const [tab, setTab] = useState<Where | null>(null);
  const [keyDraft, setKeyDraft] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [editKey, setEditKey] = useState(false);
  // What is being typed for the server, or null while the field still shows
  // what is saved.
  const [addressDraft, setAddressDraft] = useState<string | null>(null);
  const [nameDraft, setNameDraft] = useState<string | null>(null);
  const [labelDraft, setLabelDraft] = useState<string | null>(null);
  /** The saved server the fields show: its id, 'new' for one being added, or
   *  null for the one in use. */
  const [editing, setEditing] = useState<string | null>(null);
  /** Which saved servers have a key. Ids only: the keys stay in the host. */
  const [keyIds, setKeyIds] = useState<string[]>([]);
  /** The last check of a server: which one, its address and model name as
   *  they were when it was checked (an edit makes the answer stale), and what
   *  it found, which is null while the check is still running. */
  const [check, setCheck] = useState<{ id: string; of: string; result: ServerCheck | null } | null>(null);
  const checkSeq = useRef(0);
  const [advanced, setAdvanced] = useState(false);
  /** Downloads the person stopped themselves, by id. */
  const cancelled = useRef(new Set<string>());

  const eng =models?.find((m) => m.id === ENGINE_ID);
  const engineReady = !!eng?.installed;
  const locals = (models ?? []).filter((m) => m.id !== ENGINE_ID);

  const shown = picked ?? inUse;
  // The tab follows the model being looked at until somebody presses the other
  // one: opening the page on the half that does not hold your model would make
  // the list look like nothing is selected.
  const where: Where = tab ?? (isLocalModel(shown) ? 'local' : 'cloud');

  /** What a model kept here is good for, in the window's language. The host
   *  only knows the English line, and it stays the fallback for a model this
   *  catalogue has no sentence for. */
  const noteFor = (m: LocalModelInfo) => {
    const key = `models.note.${m.id}`;
    const said = t(lang, key);
    return said === key ? m.note : said;
  };

  const pick = (value: string) => {
    setKeyDraft('');
    setShowKey(false);
    setEditKey(false);
    setAddressDraft(null);
    setNameDraft(null);
    onPick(value);
  };

  /** Fetch what a model kept here is missing: the engine first when a Whisper
   *  model has none (8 MB, a few seconds), then the model. One button, because
   *  "install the engine" was a step nobody knew they had to take. */
  const fetchLocal = useCallback(async (m: LocalModelInfo) => {
    // A download somebody cancelled comes back as a failure too. It is not
    // one, and a red toast for pressing Cancel would be the window arguing.
    const failed = (id: string, r: { ok: boolean; error?: string } | undefined) => {
      if (r?.ok) return false;
      if (!cancelled.current.delete(id)) flash('err', r?.error || t(lang, 'models.failed.download'));
      return true;
    };
    try {
      if (m.engine !== 'sherpa' && !engineReady && !eng?.state) {
        if (failed(ENGINE_ID, await window.spaleVoice.modelDownload(ENGINE_ID))) return;
      }
      if (!m.installed) failed(m.id, await window.spaleVoice.modelDownload(m.id));
    } catch { flash('err', t(lang, 'models.failed.download')); }
  }, [engineReady, eng?.state, flash, lang]);

  const cancel = (id: string) => {
    cancelled.current.add(id);
    window.spaleVoice.modelCancel(id);
  };

  const removeLocal = useCallback(async (m: LocalModelInfo) => {
    try {
      const r = await window.spaleVoice.modelDelete(m.id);
      if (!r?.ok && r?.error) flash('err', r.error);
    } catch { flash('err', t(lang, 'models.failed.delete')); }
  }, [flash, lang]);

  const saveKey = useCallback(async (vendor: 'openai' | 'elevenlabs') => {
    const k = keyDraft.trim();
    if (!k) return;
    try {
      if (vendor === 'elevenlabs') await window.spaleVoice.setElevenKey(k);
      else await window.spaleVoice.setKey(k);
      setKeyDraft('');
      setEditKey(false);
      await refreshConfig();
      flash('ok', t(lang, vendor === 'elevenlabs' ? 'settings.toast.saved.eleven' : 'settings.toast.saved.key'));
    } catch { flash('err', t(lang, 'settings.toast.failed.key')); }
  }, [keyDraft, refreshConfig, flash, lang]);

  const removeKey = useCallback(async (vendor: 'openai' | 'elevenlabs') => {
    try {
      if (vendor === 'elevenlabs') await window.spaleVoice.clearElevenKey();
      else await window.spaleVoice.clearKey();
      setEditKey(false);
      await refreshConfig();
      flash('ok', t(lang, vendor === 'elevenlabs' ? 'settings.toast.cleared.eleven' : 'settings.toast.removed.key'));
    } catch { flash('err', t(lang, 'settings.toast.failed.clear')); }
  }, [refreshConfig, flash, lang]);

  // The server's three fields are saved together: an address without the model
  // name it goes with would send the next sentence asking for the wrong thing.
  //
  // Several can be saved, each under a name. The one in use is also copied to
  // serverUrl / serverModel, which is what the transcription client reads.
  const activeId = servers.some((x) => x.id === serverId) ? serverId : '';
  const targetId = editing ?? (activeId || 'new');
  const target = servers.find((x) => x.id === targetId) ?? null;
  const isNew = !target;
  const savedUrl = target?.url ?? (servers.length ? '' : serverUrl);
  const savedModel = target?.model ?? (servers.length ? '' : serverModel);
  const savedLabel = target?.name ?? '';
  const address = addressDraft ?? savedUrl;
  const serverName = nameDraft ?? savedModel;
  const label = labelDraft ?? savedLabel;
  const targetHasKey = !!target && keyIds.includes(target.id);
  // Compared as typed, not as the address it would become: something that is
  // no address at all still has to reach Save, which is what says so.
  const serverDirty = isNew
    ? !!address.trim()
    : address.trim() !== savedUrl || serverBase(address) !== savedUrl
      || serverName.trim() !== savedModel || label.trim() !== savedLabel || !!keyDraft.trim();

  const serverIdsKey = servers.map((x) => x.id).join(',');
  const loadKeyIds = useCallback(async () => {
    try { setKeyIds(await window.spaleVoice.serverKeyIds(serverIdsKey ? serverIdsKey.split(',') : [])); }
    catch { /* an old host */ }
  }, [serverIdsKey]);
  useEffect(() => { void loadKeyIds(); }, [loadKeyIds, cfg?.hasServerKey]);

  // A server answers whatever model name it is sent, and some answer a name
  // they do not know with another model, so dictation working proves only that
  // something answered. The check asks the server which model it was. It runs
  // when asked, and by itself when a server is saved or put in use, which is
  // when a misspelt name or a missing model would otherwise go unnoticed.
  const activeEntry = servers.find((x) => x.id === activeId);
  const reloadSrvModels = useRef<() => Promise<void>>(async () => {});
  const activeOf = activeEntry ? `${activeEntry.url}|${activeEntry.model}` : `${serverUrl}|${serverModel}`;
  const runCheck = useCallback(async (id: string, of: string) => {
    const n = ++checkSeq.current;
    setCheck({ id, of, result: null });
    let result: ServerCheck;
    try { result = await window.spaleVoice.checkServer(id); }
    catch { result = { verdict: 'failed', asked: '', ms: 0, error: t(lang, 'models.server.check.broken') }; }
    // A check started later owns the line; this one's answer is about a
    // server that is no longer the question.
    if (n === checkSeq.current) setCheck({ id, of, result });
    // What the server answered with may be a model it has just gained or lost.
    void reloadSrvModels.current();
  }, [lang]);

  // What the server in use lists, so its model is chosen from a list rather
  // than typed: a server that keeps none (most only answer transcriptions)
  // leaves the typed name as the only way.
  //
  // The list is the server's, so it is read again while it is on screen: a
  // model taken off the server leaves the list, and a new one joins it,
  // without reopening Settings. Read when the window comes forward, every
  // SRV_MODELS_EVERY while it is visible, and after each Check. A read that
  // fails keeps the list already shown: one missed answer is not the server
  // taking its models away.
  const [srvModels, setSrvModels] = useState<{ key: string; models: ServerModel[] | null } | null>(null);
  const srvModelsKey = activeEntry ? `${activeEntry.id}|${activeEntry.url}` : '';
  const loadSrvModels = useCallback(async () => {
    if (!srvModelsKey) return;
    let models: ServerModel[] | null = null;
    let failed = false;
    try { models = (await window.spaleVoice.serverModels(srvModelsKey.split('|')[0]))?.models ?? null; }
    catch { failed = true; }
    setSrvModels((prev) => {
      const same = prev?.key === srvModelsKey;
      if ((failed || models === null) && same && prev!.models) return prev;
      if (same && JSON.stringify(prev!.models) === JSON.stringify(models)) return prev;
      return { key: srvModelsKey, models };
    });
  }, [srvModelsKey]);
  useEffect(() => {
    if (!srvModelsKey) return;
    void loadSrvModels();
    const visible = () => document.visibilityState === 'visible';
    const again = () => { if (visible()) void loadSrvModels(); };
    const timer = window.setInterval(again, SRV_MODELS_EVERY);
    window.addEventListener('focus', again);
    document.addEventListener('visibilitychange', again);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener('focus', again);
      document.removeEventListener('visibilitychange', again);
    };
  }, [srvModelsKey, loadSrvModels]);
  const listed = srvModels?.key === srvModelsKey ? srvModels.models : null;
  reloadSrvModels.current = loadSrvModels;

  const resetServerDrafts = () => {
    setAddressDraft(null);
    setNameDraft(null);
    setLabelDraft(null);
    setKeyDraft('');
    setShowKey(false);
  };

  const saveServer = useCallback(async () => {
    const base = serverBase(address);
    // Something was typed and there is no address in it, or a new server with
    // no address at all: neither is a server.
    if (!base) { flash('err', t(lang, 'models.server.bad')); return; }
    const id = target?.id ?? newServerId();
    const entry: SavedServer = { id, name: label.trim(), url: base, model: serverName.trim() };
    const list = target ? servers.map((x) => (x.id === id ? entry : x)) : [...servers, entry];
    // A new server is added to be used; an edit to the one in use changes
    // what is in use; an edit to another one changes only the list.
    const makeActive = !target || id === activeId || !activeId;
    try {
      const ok = await onServer(makeActive
        ? { servers: list, serverId: id, serverUrl: base, serverModel: entry.model }
        : { servers: list });
      if (!ok) return;
      if (makeActive && id !== activeId) await window.spaleVoice.switchServerKey(activeId || serverId, id);
      const k = keyDraft.trim();
      if (k) await window.spaleVoice.setServerKey(k, id);
      resetServerDrafts();
      setEditing(null);
      await refreshConfig();
      await loadKeyIds();
      flash('ok', t(lang, 'settings.toast.saved.server'));
      if (makeActive) void runCheck(id, `${base}|${entry.model}`);
    } catch { flash('err', t(lang, 'settings.toast.failed.save')); }
  }, [address, serverName, label, keyDraft, target, servers, activeId, serverId, onServer, refreshConfig, loadKeyIds, flash, lang, runCheck]);

  const useServer = useCallback(async (x: SavedServer) => {
    try {
      if (!(await onServer({ serverId: x.id, serverUrl: x.url, serverModel: x.model }))) return;
      await window.spaleVoice.switchServerKey(activeId, x.id);
      resetServerDrafts();
      setEditing(null);
      await refreshConfig();
      flash('ok', t(lang, 'settings.toast.server.using', { name: serverLabel(x) }));
      void runCheck(x.id, `${x.url}|${x.model}`);
    } catch { flash('err', t(lang, 'settings.toast.failed.save')); }
  }, [activeId, onServer, refreshConfig, flash, lang, runCheck]);

  /** The server in use is asked for another of its models from the next
   *  sentence on, and asked once which model that really is. */
  const chooseServerModel = useCallback(async (x: SavedServer, model: string, shownAs: string) => {
    const list = servers.map((y) => (y.id === x.id ? { ...y, model } : y));
    try {
      if (!(await onServer({ servers: list, serverId: x.id, serverUrl: x.url, serverModel: model }))) return;
      await refreshConfig();
      flash('ok', t(lang, 'settings.toast.server.model', { name: serverLabel(x), model: shownAs }));
      void runCheck(x.id, `${x.url}|${model}`);
      void loadSrvModels();
    } catch { flash('err', t(lang, 'settings.toast.failed.save')); }
  }, [servers, onServer, refreshConfig, flash, lang, runCheck, loadSrvModels]);

  const forgetServer = useCallback(async (x: SavedServer) => {
    const list = servers.filter((y) => y.id !== x.id);
    try {
      if (x.id === activeId) {
        // The one in use goes: the next saved one takes its place, or none.
        const next = list[0];
        if (!(await onServer({ servers: list, serverId: next?.id ?? '', serverUrl: next?.url ?? '', serverModel: next?.model ?? '' }))) return;
        await window.spaleVoice.switchServerKey('', next?.id ?? '');
      } else if (!(await onServer({ servers: list }))) return;
      await window.spaleVoice.forgetServerKey(x.id);
      resetServerDrafts();
      setEditing(null);
      await refreshConfig();
      flash('ok', t(lang, 'settings.toast.server.removed', { name: serverLabel(x) }));
    } catch { flash('err', t(lang, 'settings.toast.failed.save')); }
  }, [servers, activeId, onServer, refreshConfig, flash, lang]);

  const removeServerKey = useCallback(async () => {
    try {
      await window.spaleVoice.clearServerKey(target?.id ?? '');
      setKeyDraft('');
      await refreshConfig();
      await loadKeyIds();
      flash('ok', t(lang, 'settings.toast.removed.key'));
    } catch { flash('err', t(lang, 'settings.toast.failed.clear')); }
  }, [target, refreshConfig, loadKeyIds, flash, lang]);

  // ── One row ──
  // The whole line is the control: a radio that says which model you asked
  // for. What it still needs is written at its right-hand end, so the list
  // answers "key or download?" before anything is clicked.
  const row = (o: {
    value: string; name: string; note: React.ReactNode; meta: string;
    state: React.ReactNode; stateKind?: 'ok' | 'fault';
    disabled?: boolean; trailing?: React.ReactNode; panel: React.ReactNode;
    recommended: boolean;
  }) => {
    const isPicked = shown === o.value;
    return (
      <div key={o.value} className={`sv-mp-row${isPicked ? ' picked' : ''}`}>
        <div className="sv-mp-line">
          <button
            type="button"
            role="radio"
            aria-checked={isPicked}
            className="sv-mp-pick"
            disabled={o.disabled}
            onClick={() => pick(o.value)}
          >
            <span className="sv-mp-dot" aria-hidden="true" />
            <span className="sv-mp-text">
              <span className="sv-mp-name">
                {o.name}
                {o.recommended && <span className="sv-mp-tag">{t(lang, 'models.recommended')}</span>}
              </span>
              <span className="sv-mp-note">{o.note}</span>
            </span>
            <span className="sv-mp-side">
              <span className="sv-mp-meta">{o.meta}</span>
              {o.state && <span className={`sv-mp-state${o.stateKind ? ` ${o.stateKind}` : ''}`}>{o.state}</span>}
            </span>
          </button>
          {o.trailing}
        </div>
        {isPicked && o.panel}
      </div>
    );
  };

  /** The two numbered steps under a model that cannot run yet. Numbered
   *  because they are a sequence: the second happens by itself once the first
   *  is done. */
  const steps = (first: { title: string; note: string; action?: React.ReactNode; below?: React.ReactNode }, afterNote: string) => (
    <ol className="sv-mp-panel sv-mp-steps">
      <li className="sv-mp-step now">
        <span className="sv-mp-num">1</span>
        <div className="sv-mp-step-body">
          <div className="sv-mp-step-head">
            <div className="sv-mp-step-text">
              <div className="sv-mp-step-title">{first.title}</div>
              <div className="sv-mp-step-note">{first.note}</div>
            </div>
            {first.action}
          </div>
          {first.below}
        </div>
      </li>
      <li className="sv-mp-step">
        <span className="sv-mp-num">2</span>
        <div className="sv-mp-step-body">
          <div className="sv-mp-step-title">{t(lang, 'models.step.ready')}</div>
          <div className="sv-mp-step-note">{afterNote}</div>
        </div>
      </li>
    </ol>
  );

  const bar = (percent: number) => (
    <div className="sv-mp-bar" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
      <i style={{ width: `${Math.max(2, Math.min(100, percent))}%` }} />
    </div>
  );

  // ── A model kept on this computer ──
  const localRow = (m: LocalModelInfo) => {
    const value = `local-${m.id}`;
    const using = inUse === value;
    const ready = localReady(m, engineReady);
    const needsEngine = m.engine !== 'sherpa' && !engineReady;
    const blocked = m.installed ? null
      : !m.enoughRam ? t(lang, 'settings.local.needram', { need: m.minRamGb, have: sys?.totalRamGb ?? '?' })
      : !m.enoughDisk ? t(lang, 'settings.local.needdisk') : null;
    // While the engine is arriving for this model, its progress is the model's.
    const busy = m.state ?? (shown === value && needsEngine ? eng?.state ?? null : null);

    const state = busy
      ? (busy.unpacking ? t(lang, 'settings.local.unpacking') : `${busy.percent}%`)
      : using && ready ? <><Check size={12} /> {t(lang, 'models.state.inuse')}</>
      : ready ? t(lang, 'models.state.downloaded')
      : blocked ? null
      : t(lang, 'models.state.needs.download');

    let panel: React.ReactNode;
    if (ready) {
      panel = (
        <div className="sv-mp-panel sv-mp-done">
          <Check size={14} className="sv-mp-ok" />
          <span className="sv-mp-done-text">{t(lang, 'models.ready.local')}</span>
          {m.state && (
            <button className="sv-btn danger" onClick={() => cancel(m.id)}>
              {t(lang, 'settings.local.updating', { percent: m.state.percent })}
            </button>
          )}
        </div>
      );
    } else {
      const title = !m.installed
        ? t(lang, m.damaged ? 'models.step.repair' : 'models.step.download', { size: fmtSize(m.bytes) })
        : t(lang, 'models.step.engine');
      const action = busy?.unpacking
        ? <button className="sv-btn" disabled>{t(lang, 'settings.local.unpacking')}</button>
        : busy
          ? (
            <button className="sv-btn danger" onClick={() => cancel(m.state ? m.id : ENGINE_ID)}>
              {t(lang, 'settings.local.cancel', { percent: busy.percent })}
            </button>
          )
          : (
            <button className="sv-btn solid" disabled={!!blocked} onClick={() => void fetchLocal(m)}>
              {m.damaged ? <RotateCcw size={12} /> : <Download size={12} />}
              {t(lang, m.damaged ? 'settings.local.repair' : 'settings.local.download')}
            </button>
          );
      panel = steps(
        { title, note: blocked ?? t(lang, 'models.step.download.note'), action, below: busy && !busy.unpacking ? bar(busy.percent) : undefined },
        t(lang, 'models.step.ready.note.download'),
      );
    }

    return row({
      value,
      name: m.name,
      note: m.foreignPath ? t(lang, 'settings.local.already', { path: m.foreignPath }) : (blocked ?? noteFor(m)),
      meta: `${fmtSize(m.bytes)} · ${langsLabel(lang, value)}`,
      state,
      stateKind: using && ready ? 'ok' : using && !busy ? 'fault' : undefined,
      // Too big for this machine and not here: there is nothing to set up.
      disabled: !!blocked && !using,
      // A copy we found rather than fetched is not ours to remove, and the one
      // in use is not removed from under the next sentence.
      trailing: m.installed && !m.foreignPath && !using && !m.state ? (
        <button
          type="button"
          className="sv-mp-trash"
          title={t(lang, 'models.delete', { model: m.name })}
          aria-label={t(lang, 'models.delete', { model: m.name })}
          onClick={() => void removeLocal(m)}
        >
          <Trash2 size={14} />
        </button>
      ) : undefined,
      panel,
      recommended: recommendedFor(dictationLang, 'local', locals) === value,
    });
  };

  // ── A cloud model ──
  const cloudRow = (c: { value: string; label: string }) => {
    const vendor = providerFor(c.value) === 'elevenlabs' ? 'elevenlabs' : 'openai';
    const has = vendor === 'elevenlabs' ? !!cfg?.hasElevenKey : !!cfg?.hasKey;
    const using = inUse === c.value;
    // What the provider last said about the key — only ever about the model in
    // use, because that is the only one a request has gone out for.
    const status = using && cfg?.model === c.value ? (cfg.apiStatus ?? 'unknown') : 'unknown';
    const fault = has && !['unknown', 'working', 'key_valid'].includes(status);

    const keyField = (
      <div className="sv-keyrow sv-mp-key">
        <div className="sv-keyinput">
          <input
            type={showKey ? 'text' : 'password'}
            className="sv-input sv-input-mono"
            placeholder={t(lang, vendor === 'elevenlabs' ? 'models.key.placeholder.eleven' : 'models.key.placeholder.openai')}
            aria-label={t(lang, vendor === 'elevenlabs' ? 'models.step.key.eleven' : 'models.step.key.openai')}
            value={keyDraft}
            onChange={(e) => setKeyDraft(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Enter') void saveKey(vendor); }}
          />
          <button className="sv-eye" type="button" onClick={() => setShowKey((v) => !v)} aria-label={t(lang, showKey ? 'settings.key.hide' : 'settings.key.show')}>
            {showKey ? <EyeOff size={13} /> : <Eye size={13} />}
          </button>
        </div>
        <button className="sv-btn solid" onClick={() => void saveKey(vendor)} disabled={!keyDraft.trim()}>{t(lang, 'action.save')}</button>
      </div>
    );

    const panel = !has
      ? steps(
        {
          title: t(lang, vendor === 'elevenlabs' ? 'models.step.key.eleven' : 'models.step.key.openai'),
          note: t(lang, vendor === 'elevenlabs' ? 'models.step.key.eleven.note' : 'models.step.key.openai.note'),
          below: keyField,
        },
        t(lang, 'models.step.ready.note.key'),
      )
      : (
        <div className="sv-mp-panel">
          <div className={`sv-mp-done${fault ? ' fault' : ''}`}>
            {fault ? <AlertTriangle size={14} /> : <Check size={14} className="sv-mp-ok" />}
            <span className="sv-mp-done-text">
              {fault ? `${t(lang, `settings.api.${status}`)}.` : t(lang, 'models.ready.cloud', { status: t(lang, `settings.api.${status}`) })}
            </span>
            <button className="sv-btn" onClick={() => { setEditKey((v) => !v); setKeyDraft(''); }}>{t(lang, 'models.key.change')}</button>
            <button className="sv-btn danger" onClick={() => void removeKey(vendor)}>{t(lang, 'models.key.remove')}</button>
          </div>
          {(editKey || fault) && keyField}
        </div>
      );

    return row({
      value: c.value,
      name: c.label,
      note: t(lang, `settings.model.hint.${c.value}`),
      meta: `${vendor === 'elevenlabs' ? 'ElevenLabs' : 'OpenAI'} · ${langsLabel(lang, c.value)}`,
      state: using && has && !fault ? <><Check size={12} /> {t(lang, 'models.state.inuse')}</>
        : fault ? t(lang, 'settings.api.chip')
        : has ? t(lang, 'models.state.key')
        : t(lang, 'models.state.needs.key'),
      stateKind: using && has && !fault ? 'ok' : using ? 'fault' : undefined,
      panel,
      recommended: recommendedFor(dictationLang, 'cloud', locals) === c.value,
    });
  };

  // ── Your own server ──
  // One row, last in the cloud list. It is not a model but a place: what it
  // needs is an address, and the name of the model there and a key are asked
  // for in the same panel because they belong to that address.
  const serverRow = () => {
    const has = !!cfg?.hasServer;
    const using = inUse === SERVER_MODEL;
    const activeServer = servers.find((x) => x.id === activeId);
    const status = using && cfg?.model === SERVER_MODEL ? (cfg.apiStatus ?? 'unknown') : 'unknown';
    const fault = has && !['unknown', 'working', 'key_valid'].includes(status);
    const said = t(lang, apiStatusKey(SERVER_MODEL, status));
    const onEnter = (e: React.KeyboardEvent) => { if (e.key === 'Enter' && serverDirty) void saveServer(); };

    const saved = servers.length > 0 && (
      <div className="sv-mp-srvlist" role="list">
        {servers.map((x) => {
          const on = x.id === activeId;
          const name = serverLabel(x);
          return (
            <div key={x.id} role="listitem" className={`sv-mp-srv${on ? ' on' : ''}${x.id === targetId ? ' sel' : ''}`}>
              <button
                type="button"
                className="sv-mp-srv-main"
                onClick={() => { if (!on) void useServer(x); }}
                aria-pressed={on}
                aria-label={t(lang, 'models.server.use', { name })}
              >
                <span className={`sv-mp-srv-dot${on ? ' on' : ''}`} aria-hidden="true" />
                <span className="sv-mp-srv-text">
                  <span className="sv-mp-srv-name">{name}</span>
                  <span className="sv-mp-srv-addr">{x.url} · {x.model || SERVER_DEFAULT_MODEL}</span>
                </span>
              </button>
              <button
                type="button"
                className="sv-icon-btn"
                onClick={() => { resetServerDrafts(); setEditing(editing === x.id ? null : x.id); }}
                title={t(lang, 'models.server.edit', { name })}
                aria-label={t(lang, 'models.server.edit', { name })}
              ><Pencil size={13} /></button>
              <button
                type="button"
                className="sv-icon-btn danger"
                onClick={() => void forgetServer(x)}
                title={t(lang, 'models.server.forget', { name })}
                aria-label={t(lang, 'models.server.forget', { name })}
              ><Trash2 size={13} /></button>
            </div>
          );
        })}
      </div>
    );

    const fields = (
      <div className="sv-mp-server">
        {servers.length > 0 && (
          <div className="sv-mp-srv-head">
            {isNew ? t(lang, 'models.server.new') : t(lang, 'models.server.editing', { name: serverLabel(target!) })}
          </div>
        )}
        <div className="sv-mp-fields">
          <label className="sv-mp-field-label" htmlFor="sv-server-label">{t(lang, 'models.server.label')}</label>
          <input
            id="sv-server-label"
            type="text"
            className="sv-input"
            placeholder={t(lang, 'models.server.label.placeholder')}
            spellCheck={false}
            autoComplete="off"
            value={label}
            onChange={(e) => setLabelDraft(e.target.value)}
            onKeyDown={onEnter}
          />
          <label className="sv-mp-field-label" htmlFor="sv-server-address">{t(lang, 'models.server.address')}</label>
          <input
            id="sv-server-address"
            type="text"
            className="sv-input sv-input-mono"
            placeholder="http://192.168.1.20:8000/v1"
            spellCheck={false}
            autoComplete="off"
            value={address}
            onChange={(e) => setAddressDraft(e.target.value)}
            onKeyDown={onEnter}
          />
          <label className="sv-mp-field-label" htmlFor="sv-server-model">{t(lang, 'models.server.model')}</label>
          <input
            id="sv-server-model"
            type="text"
            className="sv-input sv-input-mono"
            placeholder={SERVER_DEFAULT_MODEL}
            spellCheck={false}
            autoComplete="off"
            list={targetId === activeId && listed?.length ? 'sv-server-models' : undefined}
            value={serverName}
            onChange={(e) => setNameDraft(e.target.value)}
            onKeyDown={onEnter}
          />
          {targetId === activeId && !!listed?.length && (
            <datalist id="sv-server-models">
              {listed.map((m) => <option key={m.id} value={m.id}>{m.label}</option>)}
            </datalist>
          )}
          <label className="sv-mp-field-label" htmlFor="sv-server-key">{t(lang, 'models.server.key')}</label>
          <div className="sv-keyinput">
            <input
              id="sv-server-key"
              type={showKey ? 'text' : 'password'}
              className="sv-input sv-input-mono"
              placeholder={t(lang, targetHasKey ? 'models.state.key' : 'models.server.key.optional')}
              autoComplete="off"
              value={keyDraft}
              onChange={(e) => setKeyDraft(e.target.value)}
              onKeyDown={onEnter}
            />
            <button className="sv-eye" type="button" onClick={() => setShowKey((v) => !v)} aria-label={t(lang, showKey ? 'settings.key.hide' : 'settings.key.show')}>
              {showKey ? <EyeOff size={13} /> : <Eye size={13} />}
            </button>
          </div>
        </div>
        <div className="sv-btnrow">
          <button className="sv-btn solid" onClick={() => void saveServer()} disabled={!serverDirty}>{t(lang, 'action.save')}</button>
          {targetHasKey && (
            <button className="sv-btn danger" onClick={() => void removeServerKey()}>{t(lang, 'models.key.remove')}</button>
          )}
          {servers.length > 0 && editing !== null && (
            <button className="sv-btn" onClick={() => { resetServerDrafts(); setEditing(null); }}>{t(lang, 'action.cancel')}</button>
          )}
        </div>
      </div>
    );

    // The check's line belongs to the server in use as it is now: a check of
    // another server, or of this one before its model name was changed, says
    // nothing about what the next sentence goes to.
    const checking = !!check && check.id === activeId && check.of === activeOf;
    const found = checking ? check!.result : null;
    const checkBusy = checking && !found;
    const checkGood = found?.verdict === 'match' || found?.verdict === 'listed';
    const checkWarn = !!found && !checkGood && found.verdict !== 'silent';
    const checkLine = (r: ServerCheck) => {
      const secs = (r.ms / 1000).toLocaleString(lang === 'sr' ? 'sr-Latn' : lang, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
      const asked = r.asked || SERVER_DEFAULT_MODEL;
      const more = (r.listed?.length ?? 0) > 6 ? ', …' : '';
      switch (r.verdict) {
        case 'match': return t(lang, 'models.server.check.match', { model: r.answered ?? asked, secs });
        case 'other': return t(lang, 'models.server.check.other', { asked, answered: r.answered ?? '?' });
        case 'listed': return t(lang, 'models.server.check.listed', { model: asked, secs });
        case 'unlisted': return t(lang, 'models.server.check.unlisted', { model: asked, secs, list: (r.listed ?? []).slice(0, 6).join(', ') + more });
        case 'silent': return t(lang, 'models.server.check.silent', { model: asked, secs });
        default: return r.error || t(lang, 'models.server.check.broken');
      }
    };
    const checkRow = checking && (
      <div className={`sv-mp-done sv-mp-check${checkWarn ? ' fault' : ''}`} role="status" aria-live="polite">
        {checkBusy ? <span className="sv-proc" aria-hidden="true" />
          : checkWarn ? <AlertTriangle size={14} />
          : <Check size={14} className={checkGood ? 'sv-mp-ok' : undefined} />}
        <span className="sv-mp-done-text">
          {found ? checkLine(found) : t(lang, 'models.server.checking', { name: activeServer ? serverLabel(activeServer) : serverLabel({ name: '', url: serverUrl }) })}
        </span>
      </div>
    );
    // The models the server in use lists, as the same ruled list the servers
    // are in. "default" is the server's own switch, shown with what it is
    // set to now when the server says.
    const current = activeServer?.model || SERVER_DEFAULT_MODEL;
    const serversDefault = listed?.find((m) => m.default);
    // The model in use is not among the server's any more (taken off it, or
    // never there): it stays in the list, chosen and marked, so the person
    // sees why the answers come from another model and picks one that is.
    const gone = !!listed?.length && !listed.some((m) => modelKey(m.id) === modelKey(current));
    const modelList = activeServer && listed && listed.length > 0 && editing === null && (
      <div className="sv-mp-srvmodels">
        <div className="sv-mp-srv-head">{t(lang, 'models.server.models', { name: serverLabel(activeServer) })}</div>
        <div className="sv-mp-srvlist" role="radiogroup" aria-label={t(lang, 'models.server.models', { name: serverLabel(activeServer) })}>
          {gone && activeServer.model && (
            <div className="sv-mp-srv on gone">
              <div className="sv-mp-srv-main" role="radio" aria-checked="true" aria-disabled="true">
                <AlertTriangle size={14} className="sv-mp-srv-warn" aria-hidden="true" />
                <span className="sv-mp-srv-text">
                  <span className="sv-mp-srv-name">{activeServer.model}</span>
                  <span className="sv-mp-srv-addr">{t(lang, 'models.server.models.gone', { name: serverLabel(activeServer) })}</span>
                </span>
              </div>
            </div>
          )}
          {listed.map((m) => {
            const on = modelKey(m.id) === modelKey(current);
            const choice = modelKey(m.id) === 'default';
            const name = choice ? t(lang, 'models.server.models.choice') : (m.label || m.id);
            const addr = choice && serversDefault
              ? t(lang, 'models.server.models.now', { model: serversDefault.label || serversDefault.id })
              : m.id;
            return (
              <div key={m.id} className={`sv-mp-srv${on ? ' on' : ''}`}>
                <button
                  type="button"
                  role="radio"
                  aria-checked={on}
                  className="sv-mp-srv-main"
                  onClick={() => { if (!on) void chooseServerModel(activeServer, m.id, name); }}
                >
                  <span className={`sv-mp-srv-dot${on ? ' on' : ''}`} aria-hidden="true" />
                  <span className="sv-mp-srv-text">
                    <span className="sv-mp-srv-name">{name}</span>
                    <span className="sv-mp-srv-addr">{addr}</span>
                  </span>
                </button>
              </div>
            );
          })}
        </div>
      </div>
    );

    const checkButton = (
      <button className="sv-btn" onClick={() => void runCheck(activeId, activeOf)} disabled={checkBusy}>
        <Activity size={13} /> {t(lang, 'models.server.check')}
      </button>
    );

    const panel = !has
      ? steps(
        { title: t(lang, 'models.server.step'), note: t(lang, 'models.server.step.note'), below: fields },
        t(lang, 'models.step.ready.note.server'),
      )
      : (
        <div className="sv-mp-panel">
          <div className={`sv-mp-done${fault ? ' fault' : ''}`}>
            {fault ? <AlertTriangle size={14} /> : <Check size={14} className="sv-mp-ok" />}
            <span className="sv-mp-done-text">
              {fault ? `${said}.` : t(lang, 'models.ready.cloud', { status: said })}
            </span>
          </div>
          {checkRow}
          {saved}
          {modelList}
          {/* The fields open only for the pencil or for a new server. */}
          {servers.length > 0 && editing === null ? (
            <div className="sv-btnrow sv-mp-srv-add">
              <button className="sv-btn" onClick={() => { resetServerDrafts(); setEditing('new'); }}><Plus size={13} /> {t(lang, 'models.server.add')}</button>
              {checkButton}
            </div>
          ) : fields}
        </div>
      );

    return row({
      value: SERVER_MODEL,
      name: activeServer ? `${t(lang, 'models.server.name')} · ${serverLabel(activeServer)}` : t(lang, 'models.server.name'),
      note: t(lang, 'models.server.note'),
      meta: `${t(lang, 'models.server.meta')} · ${langsLabel(lang, SERVER_MODEL, activeServer?.model ?? serverModel)}`,
      state: using && has && !fault ? <><Check size={12} /> {t(lang, 'models.state.inuse')}</>
        : fault ? t(lang, 'settings.api.chip')
        : has ? t(lang, 'models.state.address')
        : t(lang, 'models.state.needs.address'),
      stateKind: using && has && !fault ? 'ok' : using ? 'fault' : undefined,
      panel,
      recommended: false,
    });
  };

  // ── Find ──
  // A query shows both halves and narrows them to the models it names. When it
  // names none (it matched the group itself — "model", "api key"), everything
  // stays, because hiding every row under a heading that matched is the search
  // not working.
  const hit = (...parts: string[]) => {
    const hay = parts.join(' ').toLowerCase();
    return q.split(/\s+/).every((w) => hay.includes(w));
  };
  const localHits = q ? locals.filter((m) => hit(m.name, noteFor(m), m.id, 'local')) : locals;
  const cloudHits = q ? CLOUD_MODELS.filter((c) => hit(c.label, c.value, t(lang, `settings.model.hint.${c.value}`), 'cloud')) : CLOUD_MODELS;
  const serverHit = !q || hit(t(lang, 'models.server.name'), t(lang, 'models.server.meta'), t(lang, 'models.server.note'), SERVER_MODEL, 'cloud server self-hosted');
  const noneNamed = !!q && localHits.length === 0 && cloudHits.length === 0 && !serverHit;
  const showLocal = q ? (noneNamed || localHits.length > 0) : where === 'local';
  const showCloud = q ? (noneNamed || cloudHits.length > 0 || serverHit) : where === 'cloud';
  const localList = noneNamed ? locals : localHits;
  const cloudList = noneNamed ? CLOUD_MODELS : cloudHits;

  return (
    <div className="sv-mp">
      {!q && (
        <div className="sv-mp-top">
          <Segmented<Where>
            value={where}
            options={[
              { value: 'local', label: t(lang, 'models.tab.local') },
              { value: 'cloud', label: t(lang, 'models.tab.cloud') },
            ]}
            onChange={setTab}
          />
          <p className="sv-mp-lede">{t(lang, where === 'local' ? 'models.tab.local.desc' : 'models.tab.cloud.desc')}</p>
        </div>
      )}

      {showLocal && (
        <>
          {q && <h3 className="sv-mp-group">{t(lang, 'models.tab.local')}</h3>}
          {models === null
            ? <p className="sv-mp-lede">{t(lang, 'settings.local.reading')}</p>
            : <div className="sv-mp-list" role="radiogroup" aria-label={t(lang, 'models.tab.local')}>{localList.map(localRow)}</div>}
        </>
      )}

      {showCloud && (
        <>
          {q && <h3 className="sv-mp-group">{t(lang, 'models.tab.cloud')}</h3>}
          <div className="sv-mp-list" role="radiogroup" aria-label={t(lang, 'models.tab.cloud')}>
            {cloudList.map(cloudRow)}
            {(noneNamed || serverHit) && serverRow()}
          </div>
        </>
      )}

      {/* Everything that is true about models kept here and that almost nobody
          needs: the engine on its own, the search of the whole computer, the
          folder. It was the top half of the old page. */}
      {showLocal && models !== null && (
        <Disclosure title={t(lang, 'models.advanced')} open={advanced || !!q} onToggle={() => setAdvanced((v) => !v)}>
          <Row
            label={t(lang, 'settings.local.engine.label')}
            desc={eng?.foreignPath
              ? t(lang, 'settings.local.already', { path: eng.foreignPath })
              : t(lang, eng?.installed ? 'settings.local.engine.installed' : 'settings.local.engine.missing')}
            keywords="engine whisper.cpp masina mašina 引擎"
          >
            {eng?.state ? (
              <button className="sv-btn danger" onClick={() => cancel(ENGINE_ID)}>
                {t(lang, eng.updating ? 'settings.local.updating' : 'settings.local.cancel', { percent: eng.state.percent })}
              </button>
            ) : eng?.foreignPath ? (
              <span className="sv-mp-state"><Check size={12} /> {t(lang, 'settings.local.found')}</span>
            ) : eng?.installed ? (
              <button
                className="sv-btn danger"
                // Removing it from under a Whisper model in use would leave the
                // next sentence with nothing to run on.
                disabled={isLocalModel(inUse) && locals.some((m) => `local-${m.id}` === inUse && m.engine !== 'sherpa')}
                onClick={() => void window.spaleVoice.modelDelete(ENGINE_ID)}
              >
                <Trash2 size={12} /> {t(lang, 'settings.local.remove')}
              </button>
            ) : (
              <button className="sv-btn" onClick={() => void window.spaleVoice.modelDownload(ENGINE_ID)}>
                <Download size={12} /> {t(lang, 'settings.local.install')}
              </button>
            )}
          </Row>

          <Row
            label={t(lang, 'settings.local.scan.label')}
            desc={!scan || (!scan.running && !scan.at)
              ? t(lang, 'settings.local.scan.never')
              : scan.running
                ? t(lang, 'settings.local.scan.running', { n: scan.folders.toLocaleString() })
                : [
                    t(lang, scan.partial ? 'settings.local.scan.last.partial' : 'settings.local.scan.last', {
                      time: new Date(scan.at ?? 0).toLocaleString(),
                      n: scan.folders.toLocaleString(),
                    }),
                    scan.engine ? t(lang, 'settings.local.scan.found.engine') : '',
                    scan.models > 0 ? t(lang, 'settings.local.scan.found.models', { n: scan.models }) : '',
                    !scan.engine && scan.models === 0 ? t(lang, 'settings.local.scan.nothing') : '',
                    scan.others.length ? t(lang, 'settings.local.scan.others', { list: scan.others.join(', ') }) : '',
                  ].filter(Boolean).join(' ')}
            keywords="scan search disk drive whole computer skeniraj pretraži ceo računar 扫描 磁盘 搜索"
          >
            <button className="sv-btn" disabled={!!scan?.running} onClick={onScan}>
              <Search size={12} /> {t(lang, scan?.running ? 'settings.local.scan.busy' : scan?.at ? 'settings.local.scan.again' : 'settings.local.scan.button')}
            </button>
          </Row>

          <p className="sv-foothint">
            <HardDrive size={11} /> {t(lang, 'settings.local.dir.before')}{' '}
            <code>{sys?.modelsDir ?? t(lang, 'settings.local.dir.unknown')}</code>.
          </p>
          {sys && (
            <p className="sv-foothint">
              <Cpu size={11} />
              {t(lang, sys.freeDiskGb !== undefined ? 'settings.local.machine.disk' : 'settings.local.machine', {
                cores: sys.cpuCores, ram: sys.totalRamGb, free: sys.freeDiskGb ?? 0,
              })}
            </p>
          )}
        </Disclosure>
      )}
    </div>
  );
};
