import React, { useEffect, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import type { UiLang, UpdateCheck } from '@shared/types';
import { t } from '@shared/i18n';
import { Row } from './controls';

/** Which version this is, and the way to the next one: one press asks GitHub,
 *  a second one downloads and installs. Nothing is asked without the press. */
export const VersionRow: React.FC<{
  version: string;
  lang: UiLang;
  label: string;
  /** Read by the search too, off this element, as it is off a Row. */
  keywords: string;
}> = ({ version, lang, label, keywords }) => {
  const [found, setFound] = useState<UpdateCheck | null>(null);
  const [step, setStep] = useState<'' | 'checking' | 'fetching' | 'starting'>('');
  const [percent, setPercent] = useState(0);

  useEffect(() => window.spaleVoice.onUpdateProgress((p) => setPercent(p.percent)), []);

  const check = async () => {
    setStep('checking');
    try { setFound(await window.spaleVoice.updateCheck()); }
    catch (e) { setFound({ version, error: String(e) }); }
    setStep('');
  };
  const install = async () => {
    setPercent(0);
    setStep('fetching');
    let error: string | undefined;
    try {
      const r = await window.spaleVoice.updateInstall();
      if (r.ok) { setStep('starting'); return; }
      error = r.error;
    } catch (e) { error = String(e); }
    if (error) setFound({ version, error }); else await check();
    setStep('');
  };

  const newest = found?.newest ?? '';
  const size = `${Math.max(1, Math.round((found?.bytes ?? 0) / 1e6))} MB`;
  const desc = step === 'starting' ? t(lang, 'settings.version.starting', { newest })
    : step === 'fetching' ? t(lang, 'settings.version.fetching', { newest })
    : found?.error ? t(lang, 'settings.version.failed', { error: found.error })
    : found?.newer ? t(lang, 'settings.version.newer', { newest, version, size })
    : found ? t(lang, 'settings.version.newest', { version })
    : version ? t(lang, 'settings.version.on', { version })
    : t(lang, 'settings.version.desc');
  const ready = !step && !!found?.newer;
  const action = step === 'checking' ? t(lang, 'settings.version.checking')
    : step ? `${percent}%`
    : ready ? t(lang, 'settings.version.install')
    : found?.error ? t(lang, 'settings.version.again')
    : t(lang, 'settings.version.check');

  return (
    <Row
      label={label}
      desc={desc}
      keywords={keywords}
    >
      <button
        className={`sv-btn${ready ? ' solid' : ''}`}
        disabled={!!step}
        onClick={() => void (ready ? install() : check())}
      >
        {!ready && step !== 'fetching' && step !== 'starting' && <RefreshCw size={12} />} {action}
      </button>
    </Row>
  );
};
