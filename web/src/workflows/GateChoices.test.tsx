// The run page's gate answer (PDT-962, PDT-1004): a snoozed gate is answered once, the hint is announced, and focus
// stays in the Callout once the choices go.
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterAll, afterEach, beforeEach, describe, expect, it } from 'vitest';
import { toast } from '@ui';
import type { InboxItem } from '../api/gen/InboxItem';
import { holdTiming } from '../inbox/held';
import { renderWithQuery, stubApi } from '../test-utils';
import { GateChoices } from './GateChoices';

const gate = (over: Partial<InboxItem> = {}): InboxItem => ({
  id: 'g', kind: 'gate', group: 'gate', status: 'open', projectId: 'p', ticketId: 't', ticketKey: 'PDT-7', ticketTitle: 'Pipeline',
  attemptId: null, sessionId: null, runId: 'r', stepId: 's', personaId: null, personaName: null, changeRequest: null, title: 'Ship it?',
  body: {}, choices: [{ id: 'ship', title: 'Ship', primary: true }, { id: 'hold', title: 'Hold', primary: false }],
  resolution: null, createdAt: 1, resolvedAt: null, ...over,
});

const callout = () => screen.getByRole('region', { name: 'Waiting for an answer' });

describe('GateChoices', () => {
  // The answer waits out its Undo window for the whole test: the stub would list the gate again once it went out.
  beforeEach(() => {
    holdTiming.undoMs = 60_000;
  });
  afterEach(() => {
    act(() => { toast.dismiss(); });
  });
  // Sonner removes a dismissed toast 200 ms later: let it, while the page is still here.
  afterAll(() => new Promise((r) => setTimeout(r, 300)));

  it('says a snoozed gate is answered after a press, rather than offering it again', async () => {
    const away = gate({ snooze: { itemId: 'g', until: null, ticketId: 't9', ticketKey: 'PDT-639', createdAt: 1 } });
    stubApi({ 'GET /api/inbox': { items: [], snoozed: [away], total: 0 } });
    renderWithQuery(<GateChoices stepId="s" question="Ship it?" />);
    await userEvent.click(await within(callout()).findByRole('button', { name: /Ship/ }));
    expect(await within(callout()).findByText(/Answered: it goes out/)).toBeInTheDocument();
    expect(within(callout()).queryByRole('group', { name: 'Your choice' })).toBeNull();
  });

  it('has the hint’s live region before the first press, so the hint is announced', async () => {
    stubApi({ 'GET /api/inbox': { items: [gate()], snoozed: [], total: 1 } });
    renderWithQuery(<GateChoices stepId="s" question="Ship it?" />);
    const choices = await within(callout()).findByRole('group', { name: 'Your choice' });
    const live = choices.parentElement!.querySelector('[aria-live=polite]');
    expect(live).toBeInTheDocument();
    expect(live).toBeEmptyDOMElement();
  });

  it('keeps focus in the Callout once the pressed choice goes', async () => {
    stubApi({ 'GET /api/inbox': { items: [gate()], snoozed: [], total: 1 } });
    renderWithQuery(<GateChoices stepId="s" question="Ship it?" />);
    const ship = await within(callout()).findByRole('button', { name: /Ship/ });
    act(() => ship.focus());
    await userEvent.keyboard('{Enter}');
    const done = await within(callout()).findByText(/Answered: it goes out/);
    await waitFor(() => expect(done).toHaveFocus());
  });
});
