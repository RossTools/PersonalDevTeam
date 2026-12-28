import { describe, expect, it } from 'vitest';
import type { Session } from '../api/gen/Session';
import type { Ticket } from '../api/gen/Ticket';
import { tabTitle } from './tabTitle';
import type { ItemInfo } from './useWorkspaces';

const session = (title: string, ticket: { id: string; key: string } | null): ItemInfo => ({
  item: { kind: 'session', id: 's' }, title, status: 'idle', activity: null, unseen: false, projectId: 'p', worktreeId: null,
  session: { id: 's', title, ticket } as Session,
});
const ticket: ItemInfo = {
  item: { kind: 'ticket', id: 't1' }, title: 'SHOP-23 · Guest checkout', status: 'idle', activity: null, unseen: false,
  projectId: 'p', worktreeId: null, ticket: { id: 't1', key: 'SHOP-23', title: 'Guest checkout' } as Ticket,
};

describe('tabTitle', () => {
  it("shows a ticket workspace's own tabs without the key", () => {
    expect(tabTitle(ticket, 't1')).toEqual({ title: 'Guest checkout', full: 'SHOP-23 · Guest checkout', chip: false });
    expect(tabTitle(session('Coder · SHOP-23', { id: 't1', key: 'SHOP-23' }), 't1'))
      .toEqual({ title: 'Coder', full: 'Coder · SHOP-23', chip: false });
    expect(tabTitle(session('SHOP-23 · fix tests', { id: 't1', key: 'SHOP-23' }), 't1')).toMatchObject({ title: 'fix tests' });
    expect(tabTitle(session('Renamed', { id: 't1', key: 'SHOP-23' }), 't1')).toEqual({ title: 'Renamed', full: undefined, chip: false });
  });

  it("keeps the key and chip for other tickets' tabs and in other workspaces", () => {
    const other = session('Coder · SHOP-25', { id: 't2', key: 'SHOP-25' });
    expect(tabTitle(other, 't1')).toEqual({ title: 'Coder · SHOP-25', chip: true });
    expect(tabTitle(session('Coder · SHOP-23', { id: 't1', key: 'SHOP-23' }), undefined)).toEqual({ title: 'Coder · SHOP-23', chip: true });
    expect(tabTitle(ticket, undefined)).toEqual({ title: 'SHOP-23 · Guest checkout', chip: true });
  });
});
