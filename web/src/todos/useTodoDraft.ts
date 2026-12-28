import { useRef } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import type { Todo } from '../api/gen/Todo';
import { useDraftAutosave, type DraftText } from '../common/useDraftAutosave';
import { todoKeys } from './queries';

/**
 * An open todo's title and body as edited here (PDT-227), saved as typed the way notes are (useDraftAutosave). An
 * empty title isn't saved (a todo needs one): the last one stays until a title is typed.
 */
export function useTodoDraft(todo: Todo | undefined) {
  const qc = useQueryClient();
  const idRef = useRef<string | null>(todo?.id ?? null);
  idRef.current = todo?.id ?? null;

  return useDraftAutosave({
    load: todo ? { title: todo.title, body: todo.body } : undefined,
    save: async (_text, patch) => {
      const saved = await api.todos.patch(idRef.current!, patch);
      // A poll already on its way has the copy from before the save: it would land after this and put that text back.
      await qc.cancelQueries({ queryKey: todoKeys.all });
      qc.setQueriesData<Todo[]>({ queryKey: todoKeys.all }, (old) => old?.map((t) => (t.id === saved.id ? saved : t)));
      return { title: saved.title, body: saved.body };
    },
    // A todo gone from the list has nothing to save to.
    isEmpty: () => idRef.current === null,
    changes: (t: DraftText, saved: DraftText) => ({
      ...(t.title.trim() && t.title !== saved.title ? { title: t.title } : {}),
      ...(t.body !== saved.body ? { body: t.body } : {}),
    }),
    what: 'todo',
  });
}
