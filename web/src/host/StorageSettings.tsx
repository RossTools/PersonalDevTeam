// Settings › Storage (PDT-324): free disk space, what each project's worktrees take (build output apart), Clean and
// Remove, Clean all finished, and Cleanup: the built-in Clean up storage's inputs (PDT-370), its thresholds and what
// happens when a disk is almost full.
import { useRef } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { Eraser, RefreshCw, Trash2 } from 'lucide-react';
import { Alert, Banner, Button, EmptyState, Meter, Popover, Section, SectionItem, SectionList, SettingsRow, Skeleton, Switch, LoadError } from '@ui';
import { api } from '../api/client';
import type { BuiltinSettingsView } from '../api/gen/BuiltinSettingsView';
import type { DiskView } from '../api/gen/DiskView';
import type { ProjectStorage } from '../api/gen/ProjectStorage';
import type { WorktreeStorage } from '../api/gen/WorktreeStorage';
import { AutoSaveRow, AutoSaveText } from '../common/AutoSave';
import { BuiltinSettingsSection, type PutInputs } from '../common/BuiltinSettings';
import { BranchChip } from '../common/BranchChip';
import { useAction } from '../common/useAction';
import { StageBadge } from '../common/StageBadge';
import { TicketKey } from '../common/TicketKey';
import { BusyText, DiskBadge, sizeText, useWorktreeActions, useCleanFinished, useStorage } from '../projects/worktreeStorage';
import { formatBytes, plural } from '../common/text';
import { invalidateStorage } from '../projects/queries';
import { ticketKeys } from '../tickets/queries';
import { hostKeys } from './queries';

function gb(text: string): number {
  if (!/^\d+$/.test(text)) throw new Error('a whole number of GB (0 turns it off)');
  return Number(text);
}

/** Settings › Storage › Cleanup: the built-in Clean up storage's inputs. */
function Cleanup() {
  return (
    <BuiltinSettingsSection
      calls={api.storageCleanup}
      queryKey={hostKeys.storageCleanup}
      label="Cleanup"
      description="Every hour, finished tickets' worktrees are cleaned as each project's Worktrees settings say. When a disk with PDT's data or a project is almost full, PDT does what is set here."
      follows="Cleanup follows"
      off="finished tickets' worktrees are not cleaned on their own, and nothing pauses when a disk is almost full."
    >
      {(v, put) => <CleanupInputs v={v} put={put} />}
    </BuiltinSettingsSection>
  );
}

function CleanupInputs({ v, put }: { v: BuiltinSettingsView; put: PutInputs }) {
  const qc = useQueryClient();
  // The thresholds also set the disks' levels on this page.
  const save = async (values: Record<string, unknown>) => {
    await put(values);
    void invalidateStorage(qc);
  };
  const num = (id: string) => String(typeof v.values[id] === 'number' ? v.values[id] : '');
  return (
    <>
      <SettingsRow label="Low-disk warning" description="The Inbox warns when a disk with PDT's data or a project has less free than this (GB; 0: never).">
        <AutoSaveText aria-label="Low-disk warning (GB)" inputMode="numeric" className="w-20" value={num('lowGb')}
          onSave={async (t) => save({ lowGb: gb(t) })} />
      </SettingsRow>
      <SettingsRow label="Almost full below" description="Below this (GB; 0: never) a disk is almost full, and PDT does what is set below.">
        <AutoSaveText aria-label="Almost full below (GB)" inputMode="numeric" className="w-20" value={num('criticalGb')}
          onSave={async (t) => save({ criticalGb: gb(t) })} />
      </SettingsRow>
      <AutoSaveRow label="Pause pickup" description="While a disk is almost full, auto-start starts no new tickets, and the Board says why. Running agents carry on.">
        {(track) => <Switch aria-label="Pause pickup" checked={v.values.pausePickup === true} onChange={(on) => void track(save({ pausePickup: on }))} />}
      </AutoSaveRow>
      <AutoSaveRow label="Clean finished worktrees now" description="When a disk is almost full, remove the build output of every Done or Won't do ticket's worktree at once.">
        {(track) => <Switch aria-label="Clean finished worktrees now" checked={v.values.cleanNow === true} onChange={(on) => void track(save({ cleanNow: on }))} />}
      </AutoSaveRow>
    </>
  );
}

/** Pickup is paused (a disk almost full, or a workflow of yours): why, and Resume. */
function PausedBanner({ reason }: { reason: string }) {
  const qc = useQueryClient();
  const [resume, resuming] = useAction(async () => {
    await api.resumePickup();
    void invalidateStorage(qc);
    void qc.invalidateQueries({ queryKey: ticketKeys.lists });
  });
  return (
    <Banner tone="failed" actions={<Button size="sm" variant="secondary" pending={resuming} onClick={() => void resume()}>Resume pickup</Button>}>
      Pickup is paused: {reason}. Auto-start starts no new tickets until it resumes. Running agents carry on.
    </Banner>
  );
}

function WorktreeLine({ wt }: { wt: WorktreeStorage }) {
  const row = useRef<HTMLLIElement>(null);
  const { clean, remove, busy } = useWorktreeActions(wt, wt.size, row);
  return (
    <SectionItem
      ref={row}
      title={<BranchChip branch={wt.branch} forge={null} />}
      badges={wt.ticket && <><TicketKey ticketKey={wt.ticket.key} /><StageBadge stage={wt.ticket.stage} /></>}
      actions={<>
        <BusyText busy={busy} />
        <span className="text-xs text-muted-foreground">{sizeText(wt.size, wt.missing)}</span>
        {/* While one runs, neither can be started again (PDT-1031). */}
        {!wt.missing && (
          <Button size="sm" aria-label={`Clean ${wt.branch}`} pending={busy === 'cleaning'} disabled={busy !== null} onClick={() => void clean()}>
            <Eraser aria-hidden /> Clean
          </Button>
        )}
        {!wt.missing && (!wt.ticket || wt.ticket.finished) && (
          <Button size="sm" aria-label={`Remove ${wt.branch}…`} pending={busy === 'removing'} disabled={busy !== null} onClick={() => void remove()}>
            <Trash2 aria-hidden /> Remove…
          </Button>
        )}
      </>}
      meta={wt.ticket && <span className="min-w-0 truncate" title={wt.ticket.title}>{wt.ticket.title}</span>}
    />
  );
}

function ProjectWorktrees({ p }: { p: ProjectStorage }) {
  const out = p.buildOutput;
  const measured = p.worktrees.filter((w) => w.size).length;
  const description = p.worktrees.length === 0
    ? 'No worktrees.'
    : `${plural(p.worktrees.length, 'worktree')}: ${formatBytes(p.total)}${p.build ? `, ${formatBytes(p.build)} of it build output` : ''}${measured < p.worktrees.length ? ' (still measuring some)' : ''}.`;
  return (
    <Section label={p.name} description={description}>
      <SettingsRow
        label="Build output"
        description={out.detected
          ? 'Detected from the project’s files. Declare your own as [storage] build_output in .pdt/project.toml.'
          : 'From [storage] build_output in .pdt/project.toml. Only what git ignores is removed.'}
      >
        <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{out.paths.length ? out.paths.join(', ') : 'none'}</span>
      </SettingsRow>
      {out.error && <Alert tone="error">{out.error}</Alert>}
      {p.worktrees.length > 0 && (
        <SectionList>
          {p.worktrees.map((w) => <WorktreeLine key={w.id} wt={w} />)}
        </SectionList>
      )}
    </Section>
  );
}

const tone = { ok: 'neutral', low: 'waiting', critical: 'failed' } as const;

/**
 * One disk (PDT-693): how full it is as a bar and in words, and what of PDT's is on it by name ("PDT data", the
 * projects); the full paths open from the names.
 */
function DiskRow({ d }: { d: DiskView }) {
  const used = d.space.total ? Math.min(1, Math.max(0, (d.space.total - d.space.free) / d.space.total)) : 0;
  const paths = d.folders.map((f, i) => ({ path: f, label: d.labels[i] ?? f }));
  return (
    <SettingsRow
      label={<span className="flex items-center gap-2">Disk <DiskBadge level={d.level} /></span>}
      description={
        <Popover
          label="Folders on this disk"
          placement="bottom start"
          className="w-96"
          trigger={
            <button type="button" title={d.folders.join('\n')}
              className="cursor-pointer rounded-sm text-left underline-offset-2 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring">
              {paths.map((p) => p.label).join(' · ')}
            </button>
          }
        >
          <dl className="flex flex-col gap-2 text-xs">
            {paths.map((p) => (
              <div key={p.path} className="flex flex-col gap-0.5">
                <dt className="font-medium">{p.label}</dt>
                <dd className="font-mono break-all text-muted-foreground">{p.path}</dd>
              </div>
            ))}
          </dl>
        </Popover>
      }
    >
      <span className="flex items-center gap-3">
        <Meter label="Disk used" value={Math.round(used * 100)} max={100} tone={tone[d.level]} className="w-24 max-sm:hidden" />
        <span className="text-sm whitespace-nowrap">{formatBytes(d.space.free)} free of {formatBytes(d.space.total)}</span>
      </span>
    </SettingsRow>
  );
}

export function Storage() {
  const qc = useQueryClient();
  const storage = useStorage();
  const settle = () => void invalidateStorage(qc);
  const [cleanAll, cleaning] = useCleanFinished();
  const [refresh, refreshing] = useAction(async () => {
    await api.refreshStorage();
    settle();
  });
  const s = storage.data;
  return (
    <>
      <Section
        label="Storage"
        description="Free disk space, and what each worktree takes. Finished tickets' build output is cleaned on its own (each project's Worktrees settings say when)."
        actions={<Button size="sm" variant="ghost" pending={refreshing || !!s?.measuring} onClick={() => void refresh()}><RefreshCw aria-hidden /> Measure again</Button>}
        notice={s?.pickupPause ? <PausedBanner reason={s.pickupPause.reason} /> : undefined}
      >
        {storage.isPending && <Skeleton lines={2} label="Loading storage" />}
        <LoadError what="Storage" error={storage.error} />
        {s?.disks.map((d) => <DiskRow key={d.folders.join('\n')} d={d} />)}
        <SettingsRow label="Clean all finished" description="Removes the build output of every Done or Won't do ticket's worktree now.">
          <Button size="sm" pending={cleaning} onClick={() => void cleanAll()}>Clean all finished</Button>
        </SettingsRow>
      </Section>
      <Cleanup />
      {s && s.projects.length === 0 && <EmptyState size="inline">No projects with worktrees.</EmptyState>}
      {s?.projects.map((p) => <ProjectWorktrees key={p.projectId} p={p} />)}
    </>
  );
}
