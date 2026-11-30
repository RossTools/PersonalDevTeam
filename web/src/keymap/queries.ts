// The user's keyboard shortcuts, as saved on the host: the query Settings and the shell share, and its save.
import { useEffect } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import type { KeymapOverrides } from '../api/gen/KeymapOverrides';
import { POLL } from '../common/poll';
import { setOverrides, useKeymap, type Keymap } from './keymap';

export const keymapKeys = {
  overrides: ['keymap'] as const,
};

/** What the user changed (another browser's changes arrive with the poll). */
export const useKeymapOverrides = () => useQuery({ queryKey: keymapKeys.overrides, queryFn: api.keymap, refetchInterval: POLL.idle });

/** Keeps the keymap in force (keymap.ts) to the saved changes, and gives it (re-rendering when it changes). The shell mounts it once. */
export function useKeymapSync(): Keymap {
  const { data } = useKeymapOverrides();
  useEffect(() => {
    if (data) setOverrides(data);
  }, [data]);
  return useKeymap();
}

/** Saves the changes; the keymap in force takes them at once, and goes back if the save fails. */
export function useSaveKeymap() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (o: KeymapOverrides) => api.saveKeymap(o),
    onMutate: async (o) => {
      // A poll already on its way would land after this and put the old keys back until the save returns.
      await qc.cancelQueries({ queryKey: keymapKeys.overrides });
      const before = qc.getQueryData<KeymapOverrides>(keymapKeys.overrides);
      qc.setQueryData(keymapKeys.overrides, o);
      setOverrides(o);
      return { before };
    },
    onError: (_e, _o, ctx) => {
      if (ctx?.before) {
        qc.setQueryData(keymapKeys.overrides, ctx.before);
        setOverrides(ctx.before);
      }
    },
    onSuccess: (o) => { qc.setQueryData(keymapKeys.overrides, o); },
  });
}
