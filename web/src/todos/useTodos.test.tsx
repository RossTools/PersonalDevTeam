import { act, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import type { Todo } from '../api/gen/Todo';
import { renderWithQuery, stubApi } from '../test-utils';
import { todoKeys } from './queries';
import { useTodoActions, useTodos } from './useTodos';

afterEach(() => vi.unstubAllGlobals());

const todo = (more: Partial<Todo> = {}): Todo => ({
  id: 'a', title: 'Todo a', position: 1, done: false, projectId: null, ticketId: null, createdAt: 1, updatedAt: 1,
  doneAt: null, projectKey: null, ticketKey: null, ticketTitle: null, body: '', dueOn: null, dueTime: null, recurrence: null, ...more,
});

function List({ onActions }: { onActions: (a: ReturnType<typeof useTodoActions>) => void }) {
  const todos = useTodos().data;
  onActions(useTodoActions());
  return <p>{todos ? todos.map((t) => `${t.title}:${t.done ? 'done' : 'open'}`).join(',') : 'loading'}</p>;
}

it('a poll already on its way when a todo is ticked does not untick it', async () => {
  let gets = 0;
  let answerPoll: (list: Todo[]) => void = () => {};
  let answerPatch: (t: Todo) => void = () => {};
  stubApi({
    // The first read answers at once; the poll after it waits for the test, with the list from before the tick.
    'GET /api/todos': () => (gets++ === 0 ? [todo()] : new Promise((r) => { answerPoll = r; })),
    'PATCH /api/todos/a': () => new Promise((r) => { answerPatch = r; }),
  });
  let actions!: ReturnType<typeof useTodoActions>;
  const { qc } = renderWithQuery(<List onActions={(a) => { actions = a; }} />);
  await screen.findByText('Todo a:open');

  void qc.refetchQueries({ queryKey: todoKeys.all });
  await waitFor(() => expect(gets).toBe(2));
  await act(async () => { void actions.patch('a', { done: true }); });
  await screen.findByText('Todo a:done');
  // The cancelled poll's old list never lands.
  await act(async () => { answerPoll([todo()]); });
  await waitFor(() => expect(qc.isFetching()).toBe(0));
  expect(screen.getByText('Todo a:done')).toBeInTheDocument();
  await act(async () => { answerPatch(todo({ done: true, doneAt: 2 })); });
  expect(screen.getByText('Todo a:done')).toBeInTheDocument();
});
