import { useState, type ReactNode } from 'react';
import { FileText, FolderGit2, GitBranch, Inbox, Tag } from 'lucide-react';
import { Button } from '@ui/Button';
import { StatusDot, type Status } from '@ui/StatusDot';
import { UnseenDot } from '@ui/UnseenDot';
import { Badge } from '@ui/Badge';
import { IconTile } from '@ui/IconTile';
import { Chip } from '@ui/Chip';
import { MenuButton } from '@ui/Menu';
import { Meter, ProgressBar } from '@ui/ProgressBar';
import { OverlapBadge } from '@ui/OverlapBadge';
import { WatchMark } from '@ui/WatchMark';
import { Alert } from '@ui/Alert';
import { LoadError } from '@ui/LoadError';
import { SaveStatus } from '@ui/SaveStatus';
import { DraftSaveStatus } from '@ui/DraftSaveStatus';
import { Banner } from '@ui/Banner';
import { EmptyState } from '@ui/EmptyState';
import { Toaster, toast } from '@ui/Toaster';
import { Dialog, DialogActions } from '@ui/Dialog';
import { ConfirmProvider, useConfirm } from '@ui/Confirm';
import { SectionLabel } from '@ui/SectionLabel';

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex flex-col gap-1.5">
      <SectionLabel as="div">{label}</SectionLabel>
      <div className="flex flex-wrap items-center gap-3">{children}</div>
    </div>
  );
}

const statuses: Status[] = ['running', 'waiting', 'failed', 'idle', 'ended'];

function DialogDemo() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button onClick={() => setOpen(true)}>Open dialog</Button>
      <Dialog
        open={open}
        onOpenChange={setOpen}
        title="Add project"
        description="A git repository on this machine, or a URL to clone."
        footer={<DialogActions onCancel={() => setOpen(false)} action="Add project" onAction={() => setOpen(false)} />}
      >
        <p className="text-sm text-muted-foreground">The body: a form, a list, anything. Escape, the backdrop or × closes it.</p>
      </Dialog>
      <Dialog trigger={<Button variant="ghost">Dialog with trigger</Button>} title="Keyboard shortcuts" size="sm">
        <p className="text-sm">Press Ctrl+] then one key, or Ctrl+Shift+P for the palette.</p>
      </Dialog>
    </>
  );
}

function ConfirmDemo() {
  const confirm = useConfirm();
  const [last, setLast] = useState('');
  return (
    <>
      <Button
        variant="danger"
        onClick={async () => {
          const r = await confirm({
            title: 'Remove worktree feature-x?',
            body: 'It has uncommitted changes; they will be lost.',
            action: 'Remove worktree',
            danger: true,
            checkbox: { label: 'Also delete the branch' },
          });
          setLast(JSON.stringify(r));
        }}
      >
        Remove worktree…
      </Button>
      <Button
        onClick={async () => setLast(JSON.stringify(await confirm({ title: 'Restart the agent?', body: 'It resumes its conversation.', action: 'Restart' })))}
      >
        Restart…
      </Button>
      {last && <code className="font-mono text-meta text-muted-foreground">{last}</code>}
    </>
  );
}

function render() {
  return (
    <ConfirmProvider>
      <Toaster />
      <div className="flex flex-col gap-5">
        <Row label="StatusDot">
          {statuses.map((s) => (
            <span key={s} className="flex items-center gap-1.5 text-xs">
              <StatusDot status={s} /> {s}
            </span>
          ))}
          <span className="flex items-center gap-1.5 text-xs">
            <StatusDot status="running" pulse label="Working" /> running + pulse
          </span>
        </Row>

        <Row label="UnseenDot">
          <span className="flex items-center gap-1.5 text-xs">
            <UnseenDot /> unseen
          </span>
          <span className="flex items-center gap-1.5 text-xs">
            <UnseenDot label="New reply" /> New reply
          </span>
        </Row>

        <Row label="Badge">
          <Badge>neutral</Badge>
          <Badge tone="running">Working</Badge>
          <Badge tone="waiting">Needs you</Badge>
          <Badge tone="failed">Failed</Badge>
          <Badge tone="accent">New</Badge>
          <Badge count={3} aria-label="3 unread" />
          <Badge tone="waiting" count={12} aria-label="12 waiting" />
          <Badge tone="solid" count={4} aria-label="4 need you" />
          <Badge tone="solid" size="sm" count={120} aria-label="120 need you" />
          <Badge size="sm" count={7} aria-label="7 in the column" />
          <Badge tone="accent" count={250} aria-label="250 new" />
          <Badge tone="accent" pill><Inbox aria-hidden /> Question</Badge>
        </Row>

        <Row label="IconTile">
          <IconTile aria-hidden size="sm" tone="accent"><Inbox /></IconTile>
          <IconTile aria-hidden size="sm" tone="waiting"><Tag /></IconTile>
          <IconTile aria-hidden size="sm" tone="failed"><GitBranch /></IconTile>
          <IconTile aria-hidden size="sm" tone="running"><FolderGit2 /></IconTile>
          <IconTile><FolderGit2 aria-label="Folder" /></IconTile>
          <IconTile tone="accent"><Inbox aria-label="Inbox" /></IconTile>
        </Row>

        <Row label="OverlapBadge">
          <OverlapBadge level="overlap" keys={['PDT-51']} />
          <OverlapBadge level="overlap" keys={['PDT-51', 'PDT-52']} />
          <OverlapBadge level="conflict" keys={['PDT-51']} />
          <OverlapBadge level="conflict" keys={['PDT-51', 'PDT-52', 'PDT-60']} />
          <span className="text-meta text-muted-foreground">(none renders nothing)</span>
        </Row>

        <Row label="WatchMark">
          <WatchMark title="Watched by you" />
          <WatchMark title="Watched by you and PM “Docs and website”" />
          <WatchMark title="Watching 3" count={3} />
        </Row>

        <Row label="Chip">
          <Chip>PDT</Chip>
          <Chip icon={<GitBranch aria-hidden />}>feature/long-branch-name</Chip>
          <Chip icon={<GitBranch aria-hidden />} href="https://github.com/">main</Chip>
          <Chip icon={<Tag aria-hidden />}>bug</Chip>
          <Chip href="#PDT-42">PDT-42</Chip>
        </Row>

        <Row label="Chip onClick / pressable (a MenuButton's trigger)">
          <Chip onClick={() => {}} title="Fix the login redirect">PDT-42</Chip>
          <Chip icon={<FileText aria-hidden />} onClick={() => {}}>build.log</Chip>
          <MenuButton label="Branch feature/login" placement="bottom start" entries={() => [{ label: 'Copy branch name', onSelect: () => {} }]}>
            <Chip pressable icon={<GitBranch aria-hidden />} aria-label="Branch feature/login">feature/login</Chip>
          </MenuButton>
        </Row>

        <Row label="ProgressBar / Meter">
          <div className="flex w-full max-w-xs flex-col gap-2">
            <ProgressBar label="Setup progress" value={3} max={5} tone="running" className="w-full" />
            <ProgressBar label="Uploading build.log" value={0.4} className="w-24" />
            <Meter label="Disk used" value={62} max={100} tone="neutral" className="w-24" />
            <Meter label="Disk used (low)" value={91} max={100} tone="waiting" className="w-24" />
            <Meter label="Disk used (critical)" value={98} max={100} tone="failed" className="w-24" />
          </div>
        </Row>

        <Row label="Chip onRemove">
          <Chip onRemove={() => {}} removeLabel="Clear the filter Stage: Review">Stage: Review</Chip>
          <Chip onRemove={() => {}} removeLabel="Unlink Personal Dev Team">Personal Dev Team</Chip>
        </Row>

        <Row label="Alert">
          <div className="flex w-full max-w-lg flex-col gap-2">
            <Alert tone="error" title="Could not add the project" action={<Button size="sm" variant="secondary">Retry</Button>}>
              Not a git repository: /Users/me/code/thing
            </Alert>
            <Alert tone="warning">The worktree has uncommitted changes.</Alert>
            <Alert tone="info" title="Remote access is off">Turn it on in Host settings to reach PDT from your phone.</Alert>
          </div>
        </Row>

        <Row label="LoadError (a query that failed; Retry with onRetry)">
          <div className="flex w-full max-w-lg flex-col gap-2">
            <LoadError what="Secrets" error={new Error('connection refused')} onRetry={() => {}} />
            <LoadError what="The run" error={new Error('not found')} />
          </div>
        </Row>

        <Row label="SaveStatus (beside a control that saves as it changes)">
          <SaveStatus state={{ kind: 'saved' }} />
          <SaveStatus state={{ kind: 'error', message: 'Not a valid branch name' }} />
        </Row>

        <Row label="DraftSaveStatus (beside an editor that saves as you type: a note, a todo, a doc)">
          <DraftSaveStatus state="saving" />
          <DraftSaveStatus state="saved" savedAt={Date.now() - 5 * 60_000} />
          <DraftSaveStatus state="saved" />
          <DraftSaveStatus state="error" onRetry={() => {}} />
        </Row>

        <Row label="Banner (fixed h-8, never wraps)">
          <div className="flex w-full flex-col overflow-hidden rounded-md border border-border">
            <Banner tone="accent" actions={<><Button size="sm" variant="ghost">Release notes</Button><Button size="sm" variant="primary">Update</Button></>}>
              Update to v0.1.99 available
            </Banner>
            <Banner tone="running" actions={<Button size="sm" variant="ghost">Dismiss</Button>}>Updated to v0.1.99.</Banner>
            <Banner tone="waiting">Installing the update; this page reconnects when the host is back.</Banner>
            <Banner tone="failed" title="Update failed: health check timed out after 30 s and the previous version was restored" actions={<Button size="sm" variant="ghost">Dismiss</Button>}>
              Update failed: health check timed out after 30 s and the previous version was restored
            </Banner>
            <Banner>A neutral notice.</Banner>
          </div>
        </Row>

        <Row label="EmptyState">
          <div className="grid w-full gap-3 sm:grid-cols-2">
            <EmptyState icon={<Inbox />} action={<Button variant="primary">Start an agent</Button>} className="border border-border">
              No agents in this workspace.
            </EmptyState>
            <EmptyState icon={<FolderGit2 />} className="border border-border">No projects yet.</EmptyState>
          </div>
        </Row>

        <Row label="EmptyState inline (a section's or card's empty list)">
          <div className="flex w-full flex-col gap-2 rounded-lg border border-border p-3">
            <EmptyState size="inline">None yet.</EmptyState>
            <EmptyState size="inline" action={<Button size="sm" variant="secondary">Add secret</Button>}>No secrets yet.</EmptyState>
            <EmptyState size="inline" tone="error">Can't load the inbox.</EmptyState>
          </div>
        </Row>

        <Row label="Toast">
          <Button onClick={() => toast.success('Saved')}>Success</Button>
          <Button onClick={() => toast.error('Could not stop the run: process not found', { action: { label: 'Retry', onClick: () => toast.info('Retrying…') } })}>
            Error with action
          </Button>
          <Button onClick={() => toast.info('Branch pushed to origin')}>Info</Button>
        </Row>

        <Row label="Dialog">
          <DialogDemo />
        </Row>

        <Row label="useConfirm">
          <ConfirmDemo />
        </Row>
      </div>
    </ConfirmProvider>
  );
}

export const section = { title: 'Status and feedback', order: 20, render };
