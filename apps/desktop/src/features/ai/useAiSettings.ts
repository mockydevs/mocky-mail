import { useEffect, useState } from 'react';

import { useMailApi } from '../../api/MailApiContext';
import type { AiSettings, MailApi } from '../../api/types';

const known = new WeakMap<MailApi, AiSettings>();
const listeners = new Set<(api: MailApi, settings: AiSettings) => void>();

/** Tell every open view that the AI settings changed (after saving them). */
export function announceAiSettings(api: MailApi, settings: AiSettings): void {
  known.set(api, settings);
  for (const listener of listeners) listener(api, settings);
}

/**
 * In-app AI settings, kept current in every view (Settings saves them, the
 * reading pane and compose show their AI buttons only when AI is on); null
 * until known.
 */
export function useAiSettings(): AiSettings | null {
  const api = useMailApi();
  const [settings, setSettings] = useState<AiSettings | null>(() => known.get(api) ?? null);
  useEffect(() => {
    let live = true;
    const listener = (from: MailApi, next: AiSettings) => {
      if (from === api && live) setSettings(next);
    };
    listeners.add(listener);
    api.getAiSettings().then(
      (next) => {
        if (live) announceAiSettings(api, next);
      },
      () => {
        // AI stays hidden when its settings can't be read.
      },
    );
    return () => {
      live = false;
      listeners.delete(listener);
    };
  }, [api]);
  return settings;
}

/** A model's name ("Claude Opus 5.5") from its id. */
export function modelName(settings: AiSettings | null, id: string): string {
  return settings?.models.find((m) => m.id === id)?.name ?? id;
}
