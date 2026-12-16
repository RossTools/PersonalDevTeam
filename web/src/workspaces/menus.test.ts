import { describe, expect, it, vi } from 'vitest';
import { agentMenu, ticketOf } from './menus';
import type { ItemInfo } from './useWorkspaces';

describe('agentMenu', () => {
  it('offers Open and Rename, and nothing that moves tabs', () => {
    const open = vi.fn();
    const rename = vi.fn();
    const entries = agentMenu(open, rename);
    expect(entries.map((e) => ('label' in e ? e.label : null))).toEqual(['Open', 'Rename']);
    (entries[0] as { onSelect: () => void }).onSelect();
    expect(open).toHaveBeenCalled();
  });

  it('leaves out Rename for an agent without a tab', () => {
    expect(agentMenu(() => {}).map((e) => ('label' in e ? e.label : null))).toEqual(['Open']);
  });
});

describe('ticketOf', () => {
  it('gives a session tab\'s ticket for its menu, and nothing without one', () => {
    const open = vi.fn();
    const info = (ticket: { id: string; key: string } | null) => ({ session: { projectId: 'p1', ticket } }) as unknown as ItemInfo;
    const t = ticketOf(info({ id: 't1', key: 'ALP-1' }), open);
    expect(t?.key).toBe('ALP-1');
    t!.open();
    expect(open).toHaveBeenCalledWith({ id: 't1', projectId: 'p1' });
    expect(ticketOf(info(null), open)).toBeUndefined();
    expect(ticketOf(null, open)).toBeUndefined();
  });
});
