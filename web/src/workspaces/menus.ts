import type { MenuEntry } from '@ui';
import { api } from '../api/client';
import type { Tab } from '../api/gen/Tab';
import type { Workspace } from '../api/gen/Workspace';
import { runAction } from '../common/useAction';
import { positionInAll, sameGroup } from './model';
import type { ItemInfo, WorkspacesApi } from './useWorkspaces';

/**
 * The right-click menu of a tab (also used for an agent row that has a tab). Failures toast. `ticket` is the ticket a
 * session tab's agent works on: "Open <key>" is the keyboard's way to the chip beside the tab's title.
 */
export function tabMenu(ws: WorkspacesApi, tab: Tab, onRename: () => void, ticket?: { key: string; open: () => void }): MenuEntry[] {
  const w = ws.workspaces.find((x) => x.id === tab.workspaceId);
  const others = ws.workspaces.filter((x) => x.id !== tab.workspaceId);
  return [
    ...(ticket ? [{ label: `Open ${ticket.key}`, onSelect: ticket.open }] : []),
    ...(tab.sessionId ? [{ label: 'Rename', onSelect: onRename }] : []),
    { label: 'Move left', disabled: tab.position === 0, onSelect: () => void runAction(() => ws.moveTab(tab, tab.workspaceId, tab.position - 1)) },
    { label: 'Move right', disabled: !w || tab.position >= w.tabs.length - 1, onSelect: () => void runAction(() => ws.moveTab(tab, tab.workspaceId, tab.position + 1)) },
    { heading: 'Move to workspace' },
    ...others.map((o) => ({ label: o.name, onSelect: () => void runAction(() => ws.moveTab(tab, o.id)) })),
    {
      input: 'New workspace…',
      onSubmit: (name: string) => void runAction(async () => {
        const created = await api.createWorkspace({ name });
        await ws.moveTab(tab, created.id);
        ws.selectWorkspace(created.id);
      }),
    },
    { separator: true },
    { label: 'Close tab', onSelect: () => void runAction(() => ws.closeTab(tab)) },
  ];
}

/** The ticket a tab's session works on, for `tabMenu`'s "Open <key>". */
export function ticketOf(info: ItemInfo | null, open: (t: { id: string; projectId: string }) => void): { key: string; open: () => void } | undefined {
  const s = info?.session;
  const t = s?.ticket;
  return s && t ? { key: t.key, open: () => open({ id: t.id, projectId: s.projectId }) } : undefined;
}

/**
 * The right-click menu of an agent in the sidebar. The agents list is only a way to see and reach agents, so it has no
 * tab movement (that lives on the tab itself).
 */
export function agentMenu(onOpen: () => void, onRename?: () => void): MenuEntry[] {
  return [{ label: 'Open', onSelect: onOpen }, ...(onRename ? [{ label: 'Rename', onSelect: onRename }] : [])];
}

/** The right-click menu of a workspace in the sidebar. Failures toast. */
export function workspaceMenu(ws: WorkspacesApi, w: Workspace, onRename: () => void, onProjectSettings?: (projectId: string) => void): MenuEntry[] {
  // Up and down within its sidebar section (ticket workspaces or the others).
  const group = sameGroup(ws.workspaces, w);
  const i = group.findIndex((x) => x.id === w.id);
  const move = (to: number) => () => void runAction(() => ws.moveWorkspace(w.id, positionInAll(ws.workspaces, group, w.id, to)));
  const free = w.projectId === null;
  return [
    ...(w.projectId && onProjectSettings ? [{ label: 'Project settings…', onSelect: () => onProjectSettings(w.projectId!) }] : []),
    ...(free ? [{ label: 'Rename', onSelect: onRename }] : []),
    { label: 'Move up', disabled: i <= 0, onSelect: move(i - 1) },
    { label: 'Move down', disabled: i >= group.length - 1, onSelect: move(i + 1) },
    ...(free ? [{ label: 'Delete (tabs go back to their projects)', danger: true, onSelect: () => void runAction(() => ws.deleteWorkspace(w.id)) }] : []),
  ];
}
