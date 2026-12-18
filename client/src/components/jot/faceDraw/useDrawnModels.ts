// The organisation's drawn models as this browser last read them (d62, ADR-0101). One shared copy per
// organisation, so the face editor, the update banner and every box read the same list; saving or
// signing reads it again. With no organisation (no server to ask) the list is empty and saving is
// refused in words.

import { useCallback, useEffect, useSyncExternalStore } from 'react';

import { ApiRefusal } from '../../../api/errors';
import { byModel, fetchModels, saveModel, signModel, type ModelList, type ModelVersion } from '../../../api/drawnModels';
import type { Drawing } from '../../../document/faceMarks';

interface Entry {
  list: ModelList;
  error: string | null;
  loaded: boolean;
}

const EMPTY: Entry = { list: { steward: false, versions: [] }, error: null, loaded: false };
const entries = new Map<string, Entry>();
const listeners = new Set<() => void>();

function set(org: string, e: Entry): void {
  entries.set(org, e);
  listeners.forEach((l) => l());
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

function words(e: unknown): string {
  if (e instanceof ApiRefusal) return e.message;
  return e instanceof Error ? e.message : 'The organisation’s catalogue could not be reached.';
}

export async function loadModels(org: string): Promise<void> {
  try {
    set(org, { list: await fetchModels(org), error: null, loaded: true });
  } catch (e) {
    set(org, { ...(entries.get(org) ?? EMPTY), error: words(e), loaded: true });
  }
}

export interface DrawnModels {
  loaded: boolean;
  error: string | null;
  steward: boolean;
  /** Every version of every model, by model id, oldest first. */
  models: Map<string, ModelVersion[]>;
  /** Saves a drawing as a new model, or as the next version of `next.model`. */
  save: (drawing: Drawing, next?: { model: string; base: number }) => Promise<ModelVersion>;
  sign: (model: string, version: number) => Promise<void>;
}

export function useDrawnModels(organisationId: string | null): DrawnModels {
  const entry = useSyncExternalStore(subscribe, () => (organisationId ? (entries.get(organisationId) ?? EMPTY) : EMPTY));
  useEffect(() => {
    if (organisationId && !entries.get(organisationId)?.loaded) void loadModels(organisationId);
  }, [organisationId]);
  const save = useCallback(
    async (drawing: Drawing, next?: { model: string; base: number }) => {
      if (!organisationId) throw new Error('Models are kept in an organisation’s catalogue; this design is in none.');
      const saved = await saveModel(organisationId, drawing, next);
      await loadModels(organisationId);
      return saved;
    },
    [organisationId],
  );
  const sign = useCallback(
    async (model: string, version: number) => {
      if (!organisationId) return;
      await signModel(organisationId, model, version);
      await loadModels(organisationId);
    },
    [organisationId],
  );
  return { loaded: entry.loaded, error: entry.error, steward: entry.list.steward, models: byModel(entry.list.versions), save, sign };
}

export function resetDrawnModelsForTests(): void {
  entries.clear();
}
