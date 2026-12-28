import type { ItemInfo } from './useWorkspaces';

/**
 * What a tab shows in a workspace whose ticket is `ticketId` (a ticket's Start workspace), where the ticket's key is
 * the workspace's name already: the ticket's own tab by its title, and its sessions without the key (`Coder ·
 * PDT-42` reads `Coder`) and without the key chip. Elsewhere, or for another ticket's tab, the full title and the
 * chip. `full` is the tab's tooltip when the title is shortened.
 */
export function tabTitle(info: ItemInfo, workspaceTicketId: string | undefined): { title: string; full?: string; chip: boolean } {
  const ours = !!workspaceTicketId && (info.ticket?.id ?? info.session?.ticket?.id) === workspaceTicketId;
  if (!ours) return { title: info.title, chip: true };
  if (info.ticket) return { title: info.ticket.title, full: info.title, chip: false };
  const key = info.session?.ticket?.key ?? '';
  const short = withoutKey(info.title, key);
  return { title: short, full: short === info.title ? undefined : info.title, chip: false };
}

function withoutKey(title: string, key: string): string {
  if (!key) return title;
  const short = title.endsWith(` · ${key}`) ? title.slice(0, -` · ${key}`.length)
    : title.startsWith(`${key} · `) ? title.slice(`${key} · `.length)
    : title;
  return short.trim() || title;
}
