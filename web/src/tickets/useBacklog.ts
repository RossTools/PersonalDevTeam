import { useCallback, useMemo } from 'react';
import { useStoredState } from '@ui';
import {
  DEFAULT_FILTERS, normaliseFilters, parseSavedFilters, READY_TO_START, SAVED_KEY, serializeSavedFilters, type BacklogFilters, type SavedFilter,
} from './model';

export type TicketsMode = 'backlog' | 'board';

const VIEW_KEY = 'pdt.tickets.view';

interface Stored {
  projectId: string | null;
  mode: TicketsMode;
  filters: BacklogFilters;
}

const DEFAULT_STORED: Stored = { projectId: null, mode: 'backlog', filters: DEFAULT_FILTERS };

function parseStored(raw: string): Stored | undefined {
  const v = JSON.parse(raw);
  if (!v || typeof v !== 'object') return undefined;
  return {
    projectId: typeof v.projectId === 'string' ? v.projectId : null,
    mode: v.mode === 'board' ? 'board' : 'backlog',
    filters: { ...normaliseFilters(v.filters ?? {}), q: '' },
  };
}

// The search text is not remembered: it would hide tickets the next time the view opens.
const serializeStored = (s: Stored) => JSON.stringify({ ...s, filters: { ...s.filters, q: '' } });

/**
 * What the Tickets view shows, shared by its list column and work area and remembered per browser: the project (null:
 * all), Backlog or Board, the filters, and the saved filters.
 */
export function useBacklog() {
  const [state, update] = useStoredState(VIEW_KEY, parseStored, DEFAULT_STORED, serializeStored);
  const [saved, setSaved] = useStoredState<SavedFilter[]>(SAVED_KEY, parseSavedFilters, [], serializeSavedFilters);

  const setProjectId = useCallback((projectId: string | null) => update((s) => ({ ...s, projectId })), [update]);
  const setMode = useCallback((mode: TicketsMode) => update((s) => ({ ...s, mode })), [update]);
  const setFilters = useCallback(
    (f: Partial<BacklogFilters>) => update((s) => ({ ...s, filters: { ...s.filters, ...f } })),
    [update],
  );
  const resetFilters = useCallback(() => update((s) => ({ ...s, filters: DEFAULT_FILTERS })), [update]);

  const saveFilter = useCallback((name: string) => {
    setSaved((list) => [...list, { id: `f${Date.now().toString(36)}`, name, projectId: state.projectId, filters: state.filters }]);
  }, [setSaved, state.projectId, state.filters]);
  const deleteFilter = useCallback((id: string) => {
    if (id === READY_TO_START.id) return;
    setSaved((list) => list.filter((f) => f.id !== id));
  }, [setSaved]);
  /** Puts a deleted filter back where it was (its toast's Undo). */
  const restoreFilter = useCallback((f: SavedFilter, at: number) => {
    setSaved((list) => (list.some((x) => x.id === f.id) ? list : [...list.slice(0, at), f, ...list.slice(at)]));
  }, [setSaved]);
  const applyFilter = useCallback(
    (f: SavedFilter) =>
      update((s) => ({ ...s, projectId: f.builtin ? s.projectId : f.projectId, filters: normaliseFilters(f.filters) })),
    [update],
  );

  return useMemo(() => ({
    ...state,
    setProjectId, setMode, setFilters, resetFilters,
    // The built-in filter comes first; the browser's own follow.
    saved: [READY_TO_START, ...saved], saveFilter, deleteFilter, restoreFilter, applyFilter,
  }), [state, setProjectId, setMode, setFilters, resetFilters, saved, saveFilter, deleteFilter, restoreFilter, applyFilter]);
}

export type BacklogState = ReturnType<typeof useBacklog>;
