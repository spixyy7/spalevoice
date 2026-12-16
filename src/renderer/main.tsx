import React from 'react';
import { createRoot } from 'react-dom/client';
import { BubbleApp } from './bubble/BubbleApp';
import { EngineApp } from './engine/EngineApp';
import { SettingsApp } from './settings/SettingsApp';
import { PopupApp } from './popup/PopupApp';
import { AgentApp } from './agent/AgentApp';
import { SplashApp } from './splash/SplashApp';
import { OnboardingApp } from './onboarding/OnboardingApp';
import './styles/global.css';

type Role = 'engine' | 'bubble' | 'settings' | 'popup' | 'agent' | 'splash' | 'onboarding';
const role: Role = (window.spaleVoice?.role?.() as Role) ?? 'engine';

// The bubble and splash windows are transparent — only their artwork shows.
if (role === 'bubble' || role === 'splash') {
  document.documentElement.style.background = 'transparent';
  document.body.style.background = 'transparent';
  document.body.style.overflow = 'hidden';
  document.body.style.margin = '0';
}

// Every role must be matched EXPLICITLY. The engine is the fallback because a
// bare URL means "engine", but a role that fell through to it by accident would
// mount a second microphone recorder on top of the real one — so an unknown
// role renders nothing rather than guessing.
function appFor(r: Role): React.ReactElement | null {
  switch (r) {
    case 'bubble': return <BubbleApp />;
    case 'settings': return <SettingsApp />;
    case 'popup': return <PopupApp />;
    case 'agent': return <AgentApp />;
    case 'splash': return <SplashApp />;
    case 'onboarding': return <OnboardingApp />;
    case 'engine': return <EngineApp />;
    default: return null;
  }
}

const root = createRoot(document.getElementById('root')!);
root.render(<React.StrictMode>{appFor(role)}</React.StrictMode>);
