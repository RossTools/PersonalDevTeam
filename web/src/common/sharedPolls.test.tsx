import { act } from '@testing-library/react';
import { useQuery } from '@tanstack/react-query';
import { useState, type ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useInbox } from '../inbox/useInbox';
import { usePm, usePmOpenConversations, usePmSummary } from '../pm/usePm';
import { sessionsQuery } from '../sessions/queries';
import { renderWithQuery, stubApi } from '../test-utils';
import { POLL } from './poll';

// The shell polls the sessions, the PM and the Inbox; views that mount later read its answers, so the requests every
// 2 s stay one per query however many views watch it, and whenever they mounted.

let showReaders: () => void = () => {};

function Later({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState(false);
  showReaders = () => setShown(true);
  return shown ? children : null;
}

function SessionsReader() {
  useQuery(sessionsQuery('p1'));
  return null;
}
function SessionsPoller() {
  useQuery(sessionsQuery('p1', { poll: true }));
  return null;
}
function InboxReader() {
  useInbox();
  return null;
}
function InboxPoller() {
  useInbox({ poll: true });
  return null;
}
function PmReaders() {
  usePm();
  usePmSummary();
  usePmOpenConversations();
  return null;
}
function PmPoller() {
  usePmSummary({ poll: true });
  return null;
}

describe('shared polls', () => {
  afterEach(() => vi.useRealTimers());

  it('only the shell polls; views that read the same query later send no requests of their own', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const calls = stubApi({
      'GET /api/projects/p1/sessions': [],
      'GET /api/inbox': { items: [], snoozed: [], total: 0 },
      'GET /api/pm': { current: null, sessions: [] },
    });
    const count = (path: string) => calls.filter((c) => c.path.split('?')[0] === path).length;
    const counts = () => [count('/api/projects/p1/sessions'), count('/api/inbox'), count('/api/pm')];
    renderWithQuery(
      <>
        <SessionsPoller />
        <InboxPoller />
        <PmPoller />
        <Later>
          <SessionsReader />
          <SessionsReader />
          <InboxReader />
          <InboxReader />
          <PmReaders />
        </Later>
      </>,
    );
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(counts()).toEqual([1, 1, 1]);
    // The readers mount out of step with the poll, while its last answer is still fresh.
    await act(() => vi.advanceTimersByTimeAsync(700));
    act(() => showReaders());
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(counts()).toEqual([1, 1, 1]);
    await act(() => vi.advanceTimersByTimeAsync(POLL.live * 3));
    expect(counts()).toEqual([4, 4, 4]);
  });
});
