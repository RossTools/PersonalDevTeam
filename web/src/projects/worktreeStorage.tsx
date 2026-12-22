// What worktrees take on disk (PDT-324), shared by Settings › Storage and a project's Worktrees list: sizes as last
// measured, Clean build output, and Remove with a warning for work that only this checkout holds.
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Badge, Button, toast, useConfirm } from '@ui';
import { Eraser, Trash2 } from 'lucide-react';
import { api, ApiError } from '../api/client';
import type { DiskLevel } from '../api/gen/DiskLevel';
import type { StorageView } from '../api/gen/StorageView';
import type { WorktreeSize } from '../api/gen/WorktreeSize';
import { useAction } from '../common/useAction';
import { invalidateWorktrees } from '../common/worktrees';
import { formatBytes, plural } from '../common/text';
import { POLL } from '../common/poll';
import { invalidateStorage, projectKeys } from './queries';

/** "3.2 GB, 2.9 GB of it build output", or why there is no size yet. */
export function sizeText(size: WorktreeSize | null, missing = false): string {
  if (missing) return 'Folder missing';
  if (!size) return 'Not measured yet';
  return size.build > 0 ? `${formatBytes(size.total)}, ${formatBytes(size.build)} of it build output` : formatBytes(size.total);
}

/** What only this checkout holds, in a sentence, or null when nothing would be lost with it. */
export function atRisk(size: WorktreeSize | null): string | null {
  if (!size) return null;
  const parts = [
    size.uncommitted ? 'uncommitted changes' : null,
    size.unpushed > 0 ? `${plural(size.unpushed, 'commit')} its remote doesn't have` : null,
    size.neverPushed ? 'a branch that was never pushed' : null,
  ].filter(Boolean);
  return parts.length ? `It has ${parts.join(' and ')}.` : null;
}

export function DiskBadge({ level }: { level: DiskLevel }) {
  if (level === 'ok') return null;
  return <Badge tone={level === 'critical' ? 'failed' : 'waiting'}>{level === 'critical' ? 'Almost full' : 'Low'}</Badge>;
}

/** Every project's storage (or one project's), refreshed while it is on screen. */
export function useStorage(project?: string) {
  return useQuery({ queryKey: projectKeys.storage(project ?? null), queryFn: () => api.storage(project), refetchInterval: POLL.steady });
}

function useSettle() {
  const qc = useQueryClient();
  return () => {
    void invalidateStorage(qc);
    invalidateWorktrees(qc);
  };
}

/** Clean build output: removes what the project counts as build output, never tracked files or work. */
export function useCleanWorktree(id: string) {
  const settle = useSettle();
  return useAction(async () => {
    try {
      const r = await api.cleanWorktree(id);
      toast.success(r.removed.length ? `Freed ${formatBytes(r.freed)}` : 'No build output to remove');
    } finally {
      settle();
    }
  });
}

/** `name`: the accessible name, when a row of them needs its branch in it (`Clean <branch>`). */
export function CleanButton({ id, label = 'Clean build output', name }: { id: string; label?: string; name?: string }) {
  const [clean, cleaning] = useCleanWorktree(id);
  return (
    <Button size="sm" aria-label={name} pending={cleaning} onClick={() => void clean()}>
      <Eraser aria-hidden /> {label}
    </Button>
  );
}

/** Remove worktree…: confirms, saying what would be lost, and asks again before discarding uncommitted changes or
 * deleting a branch whose commits nothing else has (the server checks both at the time, not the measured size). */
export function useRemoveWorktree(wt: { id: string; branch: string }, size: WorktreeSize | null) {
  const confirm = useConfirm();
  const settle = useSettle();
  return useAction(async () => {
    const risk = atRisk(size);
    const first = await confirm({
      title: `Remove worktree ${wt.branch}?`,
      body: `The worktree folder is deleted and its ended sessions are forgotten.${risk ? ` ${risk} Its commits stay on the branch unless you delete it too.` : ''}`,
      action: 'Remove worktree',
      danger: true,
      checkbox: { label: 'Also delete the branch' },
    });
    if (!first.ok) return;
    let opts = { force: false, deleteBranch: first.checked, forceBranch: false };
    for (;;) {
      try {
        await api.removeWorktree(wt.id, opts);
      } catch (e) {
        const code = e instanceof ApiError ? e.code : null;
        if (code === 'worktree_dirty' && !opts.force) {
          // Uncommitted changes: ask again, saying what is lost.
          const again = await confirm({
            title: `${wt.branch} has uncommitted changes`,
            body: 'This worktree has uncommitted changes. Removing it discards them.',
            action: 'Remove anyway',
            danger: true,
            checkbox: { label: 'Also delete the branch', defaultChecked: opts.deleteBranch },
          });
          if (!again.ok) return;
          opts = { ...opts, force: true, deleteBranch: again.checked };
          continue;
        }
        if (code === 'branch_unpushed' && opts.deleteBranch && !opts.forceBranch) {
          // The branch holds commits no other branch or remote has: deleting it loses them.
          const again = await confirm({
            title: `${wt.branch} has commits nowhere else`,
            body: 'The branch has commits that no other branch or remote has. Deleting it loses them; untick the box to keep the branch and remove only the worktree.',
            action: 'Remove worktree',
            danger: true,
            checkbox: { label: 'Also delete the branch', defaultChecked: true },
          });
          if (!again.ok) return;
          opts = { ...opts, deleteBranch: again.checked, forceBranch: again.checked };
          continue;
        }
        settle();
        throw e;
      }
      settle();
      return;
    }
  });
}

export function RemoveButton({ wt, size }: { wt: { id: string; branch: string }; size: WorktreeSize | null }) {
  const [remove, removing] = useRemoveWorktree(wt, size);
  return (
    <Button size="sm" aria-label={`Remove ${wt.branch}…`} pending={removing} onClick={() => void remove()}>
      <Trash2 aria-hidden /> Remove…
    </Button>
  );
}

/** The worktrees Clean all finished takes, and their build output as last measured. */
function finishedBuildOutput(s: StorageView): { count: number; bytes: number } {
  const finished = s.projects.flatMap((p) => p.worktrees).filter((w) => w.ticket?.finished && !w.missing && (w.size?.build ?? 1) > 0);
  return { count: finished.length, bytes: finished.reduce((n, w) => n + (w.size?.build ?? 0), 0) };
}

/** Clean all finished: confirms with how many worktrees and how much space, then cleans their build output now. */
export function useCleanFinished() {
  const confirm = useConfirm();
  const settle = useSettle();
  return useAction(async () => {
    const { count, bytes } = finishedBuildOutput(await api.storage());
    if (count === 0) {
      toast.info('No finished ticket’s worktree has build output');
      return;
    }
    const { ok } = await confirm({
      title: `Clean ${plural(count, 'finished worktree')}?`,
      body: `Removes ${bytes > 0 ? `about ${formatBytes(bytes)} of ` : ''}build output from the worktrees of Done and Won't do tickets. Their work and branches stay; the next build there starts from scratch.`,
      action: 'Clean all finished',
    });
    if (!ok) return;
    try {
      const r = await api.cleanFinished();
      toast.success(r.cleaned ? `Cleaned ${plural(r.cleaned, 'worktree')}, freed ${formatBytes(r.freed)}` : 'No finished ticket’s worktree had build output');
      if (r.skipped.length) toast.info(`Skipped: ${r.skipped.join('; ')}`);
    } finally {
      settle();
    }
  });
}

/** Settings › Storage. */
export const STORAGE_PATH = '/settings/host/storage';
