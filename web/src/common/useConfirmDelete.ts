import { useMutation, useQueryClient, type QueryKey } from '@tanstack/react-query';
import { useConfirm, type ConfirmOptions } from '@ui';
import { itemInPlaceOf, useKeepFocus } from '@ui/lib/focusLost';

/**
 * Removing an item from a settings list (a secret, a server, a connection): `remove.ask(item, row)` confirms with
 * `confirm(item)` (a danger action), then deletes it and invalidates `invalidate`. Once `row` (its `SectionItem`) has
 * gone, focus goes on to the next item's first button, or what `fallback` finds (the list's Add button) when it was
 * the last. `remove.error` is the last failure, for an Alert under the list.
 */
export function useConfirmDelete<T>({ remove, confirm: options, invalidate, fallback }: {
  remove: (item: T) => Promise<unknown>;
  confirm: (item: T) => Omit<ConfirmOptions, 'danger'>;
  invalidate: QueryKey[];
  fallback?: () => HTMLElement | null | undefined;
}) {
  const qc = useQueryClient();
  const confirm = useConfirm();
  const keep = useKeepFocus();
  const m = useMutation({
    meta: { errorShown: true },
    mutationFn: remove,
    onSuccess: () => {
      for (const queryKey of invalidate) void qc.invalidateQueries({ queryKey });
    },
  });
  const ask = async (item: T, row?: Element | null) => {
    const { ok } = await confirm({ ...options(item), danger: true });
    if (!ok) return;
    if (row) keep(row, itemInPlaceOf(row, fallback));
    m.mutate(item);
  };
  return { ask, error: m.error, pending: m.isPending };
}
