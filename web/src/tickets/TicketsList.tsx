import { useRef, useState } from 'react';
import { useQueries } from '@tanstack/react-query';
import { Plus } from 'lucide-react';
import { Dialog, DialogActions, Field, IconButton, Input, List, ListHeading, ListRow, toast, useMenuAt } from '@ui';
import { rowInPlaceOf, useKeepFocus } from '@ui/lib/focusLost';
import { api } from '../api/client';
import type { Project } from '../api/gen/Project';
import { ProjectKey } from '../common/BranchChip';
import { ListColumnHeader } from '../common/ListColumnHeader';
import { OPEN_STAGES, type SavedFilter } from './model';
import { ticketKeys } from './queries';
import type { BacklogState } from './useBacklog';
import { POLL } from '../common/poll';

/** Open tickets per project: one `limit=1` list request each (the page's `total`), refreshed every 10 s. */
function useOpenCounts(projects: Project[]) {
  const qs = useQueries({
    queries: projects.map((p) => ({
      queryKey: ticketKeys.count(p.id),
      queryFn: () => api.listTickets({ project: p.id, stage: OPEN_STAGES.join(','), limit: 1 }).then((r) => r.total),
      refetchInterval: POLL.slow,
    })),
  });
  return new Map(projects.map((p, i) => [p.id, qs[i]?.data]));
}

export function SaveFilterDialog({ onSave, onClose }: { onSave: (name: string) => void; onClose: () => void }) {
  const [name, setName] = useState('');
  return (
    <Dialog
      onClose={onClose}
      title="Save filter"
      description="Saves the project and filters on screen, in this browser."
      size="sm"
      footer={<DialogActions onCancel={onClose} action="Save" form="save-filter" disabled={!name.trim()} />}
    >
      <form id="save-filter" onSubmit={(e) => { e.preventDefault(); if (name.trim()) { onSave(name.trim()); onClose(); } }}>
        <Field label="Name">
          <Input autoFocus value={name} maxLength={60} onChange={(e) => setName(e.target.value)} placeholder="Ready, high priority" />
        </Field>
      </form>
    </Dialog>
  );
}

/** The Tickets view's list column: All projects, each project with its key and open-ticket count, saved filters. */
export function TicketsList({ backlog, projects, onChoose }: { backlog: BacklogState; projects: Project[]; onChoose?: () => void }) {
  const counts = useOpenCounts(projects);
  const [saving, setSaving] = useState(false);
  const { openMenu, menu } = useMenuAt();
  // A saved filter goes at once, with Undo on its toast (the built-in one, first in `saved`, can't be deleted). Its
  // menu gives focus back to its row, which went: focus goes to the next filter, else the one before.
  const keep = useKeepFocus();
  const nav = useRef<HTMLElement>(null);
  const saveButton = useRef<HTMLButtonElement>(null);
  const deleteFilter = (f: SavedFilter) => {
    const row = nav.current?.querySelector(`[aria-label="Saved filters"] [role="row"][data-key="${CSS.escape(f.id)}"]`);
    if (row) keep(row, rowInPlaceOf(row, () => saveButton.current));
    const at = backlog.saved.indexOf(f) - 1;
    backlog.deleteFilter(f.id);
    toast.success(`Deleted filter ${f.name}`, { action: { label: 'Undo', onClick: () => backlog.restoreFilter(f, at) } });
  };
  return (
    <nav ref={nav} aria-label="Ticket lists" className="flex flex-col gap-0.5 pb-1">
      <ListColumnHeader title="Tickets" />
      <List aria-label="Projects" onAction={(id) => { backlog.setProjectId(id === 'all' ? null : id); onChoose?.(); }}>
        <ListRow id="all" title="All projects" current={backlog.projectId === null} />
        {projects.map((p) => {
          const n = counts.get(p.id);
          return (
            <ListRow
              key={p.id}
              id={p.id}
              title={p.name}
              textValue={p.name}
              current={backlog.projectId === p.id}
              leading={<ProjectKey projectKey={p.key} />}
              trailing={n !== undefined && <span className="text-meta text-muted-foreground tabular-nums">{n}<span className="sr-only"> open</span></span>}
            />
          );
        })}
      </List>
      <ListHeading
        as="h3"
        className="px-2"
        trailing={
          <IconButton ref={saveButton} label="Save the current filters" size="xs" onClick={() => setSaving(true)}>
            <Plus aria-hidden />
          </IconButton>
        }
      >
        Saved filters
      </ListHeading>
      {/* Never empty: the built-in "Ready to start" is always first. */}
      <List
        aria-label="Saved filters"
        items={backlog.saved}
        onAction={(id) => {
          const f = backlog.saved.find((x) => x.id === id);
          if (f) { backlog.applyFilter(f); onChoose?.(); }
        }}
      >
        {(f) => (
          <ListRow
            id={f.id}
            title={f.name}
            secondary={
              f.builtin
                ? 'Ready, unblocked, no overlap'
                : f.projectId ? projects.find((p) => p.id === f.projectId)?.name ?? 'Removed project' : 'All projects'
            }
            onMenu={(at) => openMenu(at, `Saved filter ${f.name}`, [
              { label: 'Apply', onSelect: () => backlog.applyFilter(f) },
              ...(f.builtin ? [] : [{ label: 'Delete', danger: true, onSelect: () => deleteFilter(f) }]),
            ])}
          />
        )}
      </List>
      {menu}
      {saving && <SaveFilterDialog onSave={backlog.saveFilter} onClose={() => setSaving(false)} />}
    </nav>
  );
}
