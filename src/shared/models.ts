// ─── Which vendor a model name means ─────────────────────────────────────────
// Shared, because three places have to agree and they cannot import each other:
// the transcription client (main) picks the endpoint and the key, the config
// layer (main) decides whether this copy is ready to record at all, and the
// settings window (renderer) decides which key box to warn about.
//
// It used to be spelled out separately in each — a `startsWith('local-')` here,
// an `elevenModelId()` there, a `/^scribe/i` regex in the UI. Three spellings of
// one rule is three chances for them to disagree, and they did: the engine
// demanded an OpenAI key before it would open the microphone, so a person who
// had selected Scribe and pasted an ElevenLabs key was told they had no key at
// all, and somebody running a model entirely on their own machine was asked to
// pay a vendor to do it.

/** Where the audio for this model goes.
 *    local      — never leaves the machine. No key, no request, no cost.
 *    elevenlabs — a separate vendor with a separate key, not reachable through
 *                 OpenRouter, selected by the MODEL rather than the base URL.
 *    openai     — OpenAI, or anything OpenAI-compatible at OPENAI_BASE_URL. */
export type ModelProvider = 'local' | 'elevenlabs' | 'openai';

/** Which key a copy is still missing before the selected model could run, or
 *  null when it is ready. */
export type MissingKey = 'openai' | 'elevenlabs' | null;

/** A model kept on this computer. The `local-` prefix is assigned by the models
 *  panel, never by a vendor. */
export function isLocalModel(model: string): boolean {
  return (model || '').startsWith('local-');
}

/** Model names that mean "send this to ElevenLabs". Written with either
 *  separator because their docs use `scribe_v2` and a settings list reads
 *  better as `scribe-v2`. Returns the id their API wants, or null. */
export function elevenModelId(model: string): string | null {
  const m = (model || '').trim().toLowerCase().replace(/-/g, '_');
  if (m === 'scribe_v2' || m === 'scribe_v1') return m;
  return null;
}

export function providerFor(model: string): ModelProvider {
  if (isLocalModel(model)) return 'local';
  if (elevenModelId(model)) return 'elevenlabs';
  return 'openai';
}

/** What this model still needs, given which keys are actually set. */
export function missingKeyFor(model: string, hasOpenAiKey: boolean, hasElevenKey: boolean): MissingKey {
  switch (providerFor(model)) {
    case 'local': return null;
    case 'elevenlabs': return hasElevenKey ? null : 'elevenlabs';
    default: return hasOpenAiKey ? null : 'openai';
  }
}
