import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { Todo } from '../api/gen/Todo';
import { TodoRow } from './TodoRow';

const todo: Todo = {
  id: 'a', title: 'Renew the passport', position: 0, done: false, projectId: null, ticketId: null, createdAt: 1, updatedAt: 1, doneAt: null,
  projectKey: null, ticketKey: null, ticketTitle: null, body: '', dueOn: null, dueTime: null, recurrence: null,
};

describe('TodoRow', () => {
  it('renames in place and gives focus back to the title', async () => {
    const onPatch = vi.fn();
    render(
      <ul>
        <TodoRow todo={todo} now={new Date(2026, 10, 30)} group="none" showProject={false} projects={[]}
          onPatch={onPatch} onDelete={() => {}} onLink={() => {}} onRepeat={() => {}} onOpenTicket={() => {}} />
      </ul>,
    );
    await userEvent.click(screen.getByRole('button', { name: 'Renew the passport' }));
    await userEvent.keyboard('Pay the rent{Enter}');
    expect(onPatch).toHaveBeenCalledWith({ title: 'Pay the rent' });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Renew the passport' })).toHaveFocus());
  });
});
