import { useMemo } from 'react';
import { keepPreviousData, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import type { NewTodo } from '../api/gen/NewTodo';
import type { Todo } from '../api/gen/Todo';
import type { TodoPatch } from '../api/gen/TodoPatch';
import { runAction } from '../common/useAction';
import { POLL } from '../common/poll';
import { holdAnswer, undoToast, useHeldTodoIds } from '../inbox/held';
import { todoKeys } from './queries';

/** How many done todos the list holds, the latest done (they pile up: a repeating todo adds one each time). */
const RECENT_DONE = 200;

/**
 * Every open todo and the `RECENT_DONE` latest done, of `projectId` when given (the server filters, so a quiet
 * project's finished todos aren't crowded out by the rest), polled like the rest of the UI (or at `poll`); those whose
 * delete is held for Undo are left out.
 */
export function useTodos(projectId: string | null = null, poll: number = POLL.live) {
  const held = useHeldTodoIds();
  const q = useQuery({
    queryKey: todoKeys.list(projectId),
    queryFn: () => api.todos.list({ recentDone: RECENT_DONE, ...(projectId ? { project: projectId } : {}) }),
    refetchInterval: poll,
    staleTime: POLL.live,
    // Switching scope shows the last list (the caller filters it) until the new one comes, not a skeleton.
    placeholderData: keepPreviousData,
  });
  const data = useMemo(() => (held.size && q.data ? q.data.filter((t) => !held.has(t.id)) : q.data), [q.data, held]);
  // Named fields, not `...q`: spreading reads them all, and each poll's `isFetching` would re-render every caller.
  // The last scope's list isn't this one's: not loaded yet.
  return { data, isSuccess: q.isSuccess && !q.isPlaceholderData, isPending: q.isPending, error: q.error };
}

/**
 * How many todos are still open (the collapsed panel's count): polled slowly, since it is only a count; the open list
 * polls the same query live.
 */
export function useOpenTodoCount(): number {
  return useTodos(null, POLL.slow).data?.filter((t) => !t.done).length ?? 0;
}

/** `id` in whichever scope's list has it. */
function findTodo(qc: QueryClient, id: string): Todo | undefined {
  for (const [, list] of qc.getQueriesData<Todo[]>({ queryKey: todoKeys.all })) {
    const t = list?.find((x) => x.id === id);
    if (t) return t;
  }
  return undefined;
}

function refresh(qc: QueryClient) {
  void qc.invalidateQueries({ queryKey: todoKeys.all });
}

/** The list's changes: each shows at once, then the server's answer replaces it (errors toast and refetch). */
export function useTodoActions() {
  const qc = useQueryClient();
  // A poll already on its way would land after the edit and put the old list back (a ticked todo unticks) until the
  // server answers: cancel it first. Every scope's list takes the edit.
  const edit = async (fn: (list: Todo[]) => Todo[]) => {
    await qc.cancelQueries({ queryKey: todoKeys.all });
    qc.setQueriesData<Todo[]>({ queryKey: todoKeys.all }, (old) => (old ? fn(old) : old));
  };
  return {
    add: (t: NewTodo) =>
      runAction(async () => {
        const made = await api.todos.create(t);
        await edit((list) => [made, ...list]);
        refresh(qc);
        return made;
      }),
    patch: async (id: string, p: TodoPatch) => {
      await edit((list) => list.map((t) => (t.id === id ? local(t, p) : t)));
      return runAction(async () => {
        try {
          const saved = await api.todos.patch(id, p);
          await edit((list) => list.map((t) => (t.id === id ? saved : t)));
        } finally {
          refresh(qc);
        }
      });
    },
    /**
     * Deletes `ids` after the Undo window (PDT-715): they leave the list at once, with a toast offering Undo, and go
     * out together (one todo alone takes `series`, for a repeating one: `only` makes the next one in its place,
     * `series` stops it repeating). `label` is the toast's ("Deleted", "Cleared completed").
     */
    remove: (ids: string[], label: string, series?: 'only' | 'series') => {
      if (ids.length === 0) return;
      const title = ids.length === 1 ? (findTodo(qc, ids[0]!)?.title ?? '') : `${ids.length} todos`;
      const key = `todos:${ids.join(',')}`;
      holdAnswer({
        itemId: key, title, label, scope: 'todos', hides: ids,
        send: () => runAction(async () => {
          try {
            await (ids.length === 1 ? api.todos.remove(ids[0]!, series) : api.todos.removeMany(ids));
            await edit((list) => list.filter((t) => !ids.includes(t.id)));
          } finally {
            refresh(qc);
          }
        }),
      });
      undoToast(key, title, label);
    },
  };
}

/** What a patch looks like before the server answers (links wait for it: their keys come from the server). */
function local(t: Todo, p: TodoPatch): Todo {
  return {
    ...t,
    ...(p.title !== undefined ? { title: p.title } : {}),
    ...(p.position !== undefined ? { position: p.position } : {}),
    ...(p.dueOn !== undefined ? { dueOn: p.dueOn || null, ...(p.dueOn ? {} : { dueTime: null, recurrence: null }) } : {}),
    ...(p.recurrence !== undefined ? { recurrence: p.recurrence } : {}),
    ...(p.dueTime !== undefined ? { dueTime: p.dueTime || null } : {}),
    ...(p.done !== undefined ? { done: p.done, doneAt: p.done ? (t.doneAt ?? Date.now()) : null } : {}),
  };
}
