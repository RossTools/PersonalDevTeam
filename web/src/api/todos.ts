import { enc, queryString, request } from './core';
import type { NewTodo } from './gen/NewTodo';
import type { Todo } from './gen/Todo';
import type { TodoPatch } from './gen/TodoPatch';
import type { TodosDelete } from './gen/TodosDelete';

/** The most `POST /api/todos/delete` takes at once (the server's `DELETE_MAX`). */
export const TODOS_DELETE_MAX = 1000;

/** The user's todo list. */
export const todosApi = {
  /** The user's todo list (PDT-125): open ones in their order, then done ones (latest first). */
  todos: {
    /** With `recentDone`, every open todo and only the `recentDone` latest done. */
    list: (q: { project?: string; done?: boolean; recentDone?: number } = {}) => request<Todo[]>(`/api/todos${queryString(q)}`),
    create: (t: NewTodo) => request<Todo>('/api/todos', { method: 'POST', body: JSON.stringify(t) }),
    patch: (id: string, p: TodoPatch) => request<Todo>(`/api/todos/${enc(id)}`, { method: 'PATCH', body: JSON.stringify(p) }),
    /** `series` (a repeating todo): `only` skips to the next one, `series` stops it repeating. */
    remove: (id: string, series?: 'only' | 'series') => request<void>(`/api/todos/${enc(id)}${queryString({ series })}`, { method: 'DELETE' }),
    /**
     * Deletes these (Clear completed), `TODOS_DELETE_MAX` at a time, each batch all or none; ones already gone are
     * skipped.
     */
    removeMany: async (ids: string[]) => {
      for (let i = 0; i < ids.length; i += TODOS_DELETE_MAX) {
        const batch = ids.slice(i, i + TODOS_DELETE_MAX);
        await request<void>('/api/todos/delete', { method: 'POST', body: JSON.stringify({ ids: batch } satisfies TodosDelete) });
      }
    },
  },
};
