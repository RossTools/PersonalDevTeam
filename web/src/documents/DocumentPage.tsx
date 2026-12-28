import { useCallback, useRef, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { ExternalLink, Plus } from 'lucide-react';
import { Button, Chip, Dialog, download, Link, MenuButton, RelativeTime, Skeleton, toast, useConfirm, type MenuEntry, LoadError } from '@ui';
import { api, ApiError } from '../api/client';
import type { Document } from '../api/gen/Document';
import type { DocumentLinkInput } from '../api/gen/DocumentLinkInput';
import { ProjectKey } from '../common/BranchChip';
import { TicketKey } from '../common/TicketKey';
import { useRememberedScroll } from '../common/viewState';
import { WatchButton, Watchers, useWatches, watchEntry } from '../common/Watch';
import { InlineRename } from '../common/InlineRename';
import { cn } from '@ui/lib/utils';
import { runAction } from '../common/useAction';
import { useOpenTicket } from '../common/open';
import { useTopBarActions } from '../shell/PhoneTopBar';
import { TicketPicker } from '../tickets/TicketPicker';
import { KindIcon } from './KindIcon';
import { openBesideEntry, useBesideTargets } from './BesidePanel';
import { AgentChanges } from './AgentChanges';
import { DocumentBody, type SheetHandle } from './DocumentBody';
import { DocumentComments, headingsOf } from './DocumentComments';
import { KIND_LABEL, documentKeys, invalidateDocuments, providerLabel, useDocument, useDocumentContent, useDocumentProviders } from './queries';
import { useProjects } from '../projects/queries';
import { EmptyPane } from '../common/EmptyPane';

/** The ids of the tickets a document is linked to (their conversations are where it can open beside). */
const linkedTickets = (d: Document | null | undefined) => d?.tickets.map((t) => t.id) ?? [];

/** Who added it, for people. */
function addedBy(d: Document): string {
  if (d.actor === 'user') return 'you';
  return d.agent?.persona ?? 'an agent';
}

/**
 * One document (PDT-314): its title (click it to rename in place), kind, provider and who added it; where it opens;
 * its links to projects and tickets as chips on the same line (add and remove, PDT-681); and its content as the
 * provider reads it. Removing it from PDT keeps the
 * file; Delete removes the file too, where the provider can.
 */
export function DocumentPage({ id, phone, onGone }: { id: string; phone: boolean; onGone: () => void }) {
  const qc = useQueryClient();
  const confirm = useConfirm();
  const openTicket = useOpenTicket();
  const doc = useDocument(id);
  const providers = useDocumentProviders();
  const projects = useProjects();
  const [renaming, setRenaming] = useState(false);
  const titleButton = useRef<HTMLButtonElement>(null);
  const [linkingTicket, setLinkingTicket] = useState(false);
  const besideTargets = useBesideTargets(linkedTickets(doc.data));
  const [sheetHandle, setSheetHandle] = useState<SheetHandle | null>(null);
  const onSheet = useCallback((h: SheetHandle | null) => setSheetHandle(h), []);
  const content = useDocumentContent(id);
  const watches = useWatches({ document: id }).data;
  // Where it was scrolled comes back when it is left and opened again (PDT-379).
  const scroll = useRememberedScroll(`document:${id}`);
  const d = doc.data;
  const provider = d ? providers.data?.providers.find((p) => p.id === d.provider) : undefined;
  const settle = () => invalidateDocuments(qc, [id]);
  const rename = (title: string) => void runAction(async () => {
    await api.renameDocument(id, title);
    settle();
  });
  const remove = (file: boolean) => void runAction(async () => {
    if (!d) return;
    const { ok } = await confirm(file ? {
      title: `Delete “${d.title}”?`,
      // A local file goes to the OS trash; what PDT keeps of it (links, comments, changes to restore) can't come back.
      // It promises no way back: the Recycle Bin deletes a network drive's files for good (PDT-1025).
      body: d.provider === 'local'
        ? 'Its file (and its pictures) moves to the trash; on a network drive it may be deleted for good. Its links, comments and the changes you could restore go for good.'
        : `It is deleted from ${provider?.label ?? d.provider} too. Its links, comments and the changes you could restore go for good.`,
      action: 'Delete document',
      danger: true,
    } : {
      title: `Remove “${d.title}” from PDT?`,
      body: `PDT forgets it and its links. The file stays in ${provider?.label ?? d.provider}.`,
      action: 'Remove from PDT',
      danger: true,
    });
    if (!ok) return;
    try {
      await api.deleteDocument(id, file);
    } catch (e) {
      // No trash here (a Linux machine without one, a network share): it can only go for good, if the user says so.
      if (!(e instanceof ApiError && e.code === 'trash_unavailable')) throw e;
      const again = await confirm({
        title: `Delete “${d.title}” permanently?`,
        body: 'Its file can’t go to the trash here, so it would be deleted permanently, with its pictures. This can’t be undone.',
        action: 'Delete permanently',
        danger: true,
      });
      if (!again.ok) return;
      await api.deleteDocument(id, file, true);
    }
    settle();
    onGone();
  });
  const local = d?.provider === 'local';
  const exports = (): MenuEntry[] => !d ? [] : d.kind === 'doc'
    ? [{ label: 'Export as Markdown (.md)', onSelect: () => download(api.documentExportUrl(id, 'md')) }]
    : [
        ...(local ? [{ label: 'Export as Excel (.xlsx)', onSelect: () => download(api.documentExportUrl(id, 'xlsx')) }] : []),
        { label: sheetHandle ? `Export “${sheetHandle.sheet()}” as CSV (.csv)` : 'Export as CSV (.csv)', onSelect: () => download(api.documentExportUrl(id, 'csv', sheetHandle?.sheet())) },
      ];
  const entries = (): MenuEntry[] => [
    { label: 'Rename', onSelect: () => setRenaming(true) },
    { label: 'Read again', onSelect: () => void qc.invalidateQueries({ queryKey: documentKeys.content(id) }) },
    ...(phone ? [watchEntry(qc, { document: id }, watches)] : []),
    ...(d ? [openBesideEntry(besideTargets, d.id)] : []),
    ...exports(),
    { separator: true },
    { label: 'Remove from PDT…', onSelect: () => remove(false), danger: true },
    ...(provider?.capabilities.delete ? [{ label: 'Delete document…', onSelect: () => remove(true), danger: true }] : []),
  ];
  useTopBarActions(phone && d ? entries : null);

  if (doc.isPending) return <Skeleton lines={8} className="p-4" />;
  if (doc.error) return <LoadError what="The document" error={doc.error} className="m-4" />;
  if (!d) return <EmptyPane>This document is gone.</EmptyPane>;

  // Unlinked at once, with Undo on its toast: it links the same project or ticket again.
  const unlink = (to: DocumentLinkInput, name: string) => void runAction(async () => {
    await api.unlinkDocument(id, to);
    settle();
    const undo = () => void runAction(async () => {
      await api.linkDocument(id, to);
      settle();
    });
    toast.success(`Unlinked ${name}`, { action: { label: 'Undo', onClick: undo } });
  });
  const unlinked = (projects.data ?? []).filter((p) => !d.projects.some((l) => l.id === p.id));
  return (
    <div ref={scroll.ref} onScroll={scroll.onScroll} className="min-h-0 flex-1 overflow-auto">
      <article aria-label={d.title} className={cn('mx-auto flex flex-col gap-4 p-4', d.kind === 'sheet' && provider?.capabilities.live ? 'max-w-none' : 'max-w-4xl')}>
        <header className="flex flex-col gap-1">
          <div className="flex min-w-0 items-center gap-2">
            <KindIcon kind={d.kind} />
            {renaming ? (
              <InlineRename label="Document title" initial={d.title} maxLength={200} size="md" className="flex-1"
                onCommit={(t) => { setRenaming(false); rename(t); }} onCancel={() => setRenaming(false)}
                returnFocus={() => titleButton.current} />
            ) : (
              <h1 className="min-w-0 flex-1 truncate text-heading font-semibold tracking-tight">
                <button ref={titleButton} type="button" title={`${d.title} (click to rename)`} className="max-w-full truncate rounded-sm text-left outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring" onClick={() => setRenaming(true)}>{d.title}</button>
              </h1>
            )}
            {!phone && !renaming && (
              <>
                <WatchButton of={{ document: id }} />
                <MenuButton label="Document actions" entries={entries} placement="bottom end" />
              </>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5 text-meta text-muted-foreground">
            <span>{KIND_LABEL[d.kind]}</span>
            <span aria-hidden>·</span>
            <span>{providerLabel(providers.data?.providers, d.provider)}</span>
            <span aria-hidden>·</span>
            <span>Added by {addedBy(d)} <RelativeTime time={d.createdAt} /></span>
            {d.url && (
              <>
                <span aria-hidden>·</span>
                <Link external href={d.url} className="inline-flex items-center gap-1">Open in {provider?.label ?? d.provider} <ExternalLink aria-hidden className="size-3" /></Link>
              </>
            )}
            <Watchers inline of={{ document: id }} />
            <span aria-hidden>·</span>
            <span role="group" aria-label="Links" className="contents">
              {d.projects.map((p) => (
                <Chip key={p.id} onRemove={() => unlink({ projectId: p.id }, p.name)} removeLabel={`Unlink ${p.name}`}>
                  <ProjectKey projectKey={p.key} /> {p.name}
                </Chip>
              ))}
              {d.tickets.map((t) => (
                <Chip key={t.id} onRemove={() => unlink({ ticketId: t.id }, t.key)} removeLabel={`Unlink ${t.key}`}>
                  <Link tone="quiet" className="min-w-0 gap-1" onClick={() => openTicket({ id: t.id, projectId: t.projectId })} title={t.title}>
                    <TicketKey ticketKey={t.key} /> <span className="truncate">{t.title}</span>
                  </Link>
                </Chip>
              ))}
              {unlinked.length > 0 && (
                <MenuButton label="Link a project" entries={() => unlinked.map((p) => ({
                  label: p.name,
                  onSelect: () => void runAction(async () => {
                    await api.linkDocument(id, { projectId: p.id });
                    settle();
                  }),
                }))}>
                  <Button variant="ghost" size="sm" aria-label="Link a project"><Plus aria-hidden /> Project</Button>
                </MenuButton>
              )}
              <Button variant="ghost" size="sm" aria-label="Link a ticket" onClick={() => setLinkingTicket(true)}><Plus aria-hidden /> Ticket</Button>
            </span>
          </div>
        </header>

        <section aria-label="Content" className="flex flex-col gap-2">
          <DocumentBody id={id} providerLabel={provider?.label ?? d.provider} onSheet={onSheet} />
        </section>

        {provider?.capabilities.comments && content.data && (
          <DocumentComments
            id={id}
            live={provider.capabilities.live}
            headings={content.data.content.kind === 'doc' ? headingsOf(content.data.content.markdown) : undefined}
            selection={content.data.content.kind === 'sheet' && sheetHandle ? sheetHandle.selection : undefined}
            onShow={sheetHandle ? sheetHandle.show : undefined}
          />
        )}

        <AgentChanges id={id} />
      </article>
      {linkingTicket && (
        <Dialog onClose={() => setLinkingTicket(false)} title={`Link “${d.title}” to a ticket`} size="md">
          <TicketPicker
            projectId={d.projects.length === 1 ? d.projects[0]!.id : null}
            exclude={d.tickets.map((t) => t.id)}
            label="Ticket to link"
            onPick={(t) => void runAction(async () => {
              await api.linkDocument(id, { ticketId: t.id });
              settle();
              setLinkingTicket(false);
            })}
            className="max-h-[50dvh]"
          />
        </Dialog>
      )}
    </div>
  );
}
