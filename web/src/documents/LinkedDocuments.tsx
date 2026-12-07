import { useState, type ReactNode } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { ChevronDown, FilePlus2, FileSpreadsheet, FileText, Link2, PanelRight, Unlink } from 'lucide-react';
import { Button, EmptyState, IconButton, Link, MenuButton, toast } from '@ui';
import { routePath } from '../shell/route';
import { api } from '../api/client';
import type { Document } from '../api/gen/Document';
import type { DocumentLinkInput } from '../api/gen/DocumentLinkInput';
import { runAction, useAction } from '../common/useAction';
import { LoadError } from '../common/QueryStatus';
import { besideEntries, useBesideTargets } from './BesidePanel';
import { ImportDocumentDialog, LinkDocumentDialog, NewDocumentDialog } from './LazyDocumentDialogs';
import { invalidateDocuments, openDocument, providerLabel, useDocumentProviders, useDocuments } from './queries';
import { useProjects } from '../projects/queries';

export function KindIcon({ kind }: { kind: Document['kind'] }) {
  return kind === 'sheet'
    ? <FileSpreadsheet aria-label="Sheet" className="size-3.5 shrink-0 text-muted-foreground" />
    : <FileText aria-label="Doc" className="size-3.5 shrink-0 text-muted-foreground" />;
}

/**
 * One linked document: its title opens it in the Documents view; Open beside opens it beside a conversation (the
 * ticket's, or the PM's); Unlink takes the link away (the document stays).
 */
function DocumentRow({ doc, provider, beside, onUnlink }: {
  doc: Document;
  provider: string;
  beside: ReturnType<typeof useBesideTargets>;
  onUnlink: () => void;
}) {
  return (
    <li className="flex min-w-0 items-center gap-2 text-xs">
      <KindIcon kind={doc.kind} />
      <Link href={routePath({ view: 'documents', doc: doc.id })} tone="quiet" title={doc.title} className="min-w-0 flex-1">
        <span className="truncate">{doc.title}</span>
      </Link>
      <span className="shrink-0 text-meta text-muted-foreground">{provider}</span>
      <MenuButton label={`Open ${doc.title} beside a conversation`} placement="bottom end" entries={() => besideEntries(beside, doc.id)}>
        <IconButton label={`Open ${doc.title} beside a conversation`} size="sm" variant="ghost"><PanelRight aria-hidden /></IconButton>
      </MenuButton>
      <IconButton label={`Unlink ${doc.title}`} size="sm" variant="ghost" onClick={onUnlink}>
        <Unlink aria-hidden />
      </IconButton>
    </li>
  );
}

type Dialogs = 'new' | 'import' | 'link' | null;

/**
 * The documents linked to a ticket or project, with Link (one PDT has), New and Import; a ticket also has Create design
 * doc, which makes one from the template in the project's default provider.
 */
function LinkedDocuments({ link, projectId, ticket, empty, wrap }: {
  link: DocumentLinkInput;
  projectId: string;
  ticket?: { id: string; key: string; projectId: string };
  empty: string;
  /** Lays out the heading with the actions. */
  wrap: (actions: ReactNode, body: ReactNode) => ReactNode;
}) {
  const qc = useQueryClient();
  const projects = useProjects().data ?? [];
  const filter = ticket ? { ticket: ticket.id } : { project: projectId };
  const docs = useDocuments(filter);
  const providers = useDocumentProviders(projectId);
  const [dialog, setDialog] = useState<Dialogs>(null);
  const list = docs.data ?? [];
  const [designDoc, making] = useAction(async () => {
    const d = await api.createDesignDoc(ticket!.id);
    invalidateDocuments(qc);
    openDocument(d.id);
  });
  // Unlinked at once, with Undo on its toast: it links the document again.
  const unlink = (d: Document) => void runAction(async () => {
    await api.unlinkDocument(d.id, link);
    invalidateDocuments(qc, [d.id]);
    const undo = () => void runAction(async () => {
      await api.linkDocument(d.id, link);
      invalidateDocuments(qc, [d.id]);
    });
    toast.success(`Unlinked ${d.title}`, { action: { label: 'Undo', onClick: undo } });
  });
  const done = () => setDialog(null);
  const beside = useBesideTargets(ticket ? [ticket.id] : []);
  const canMake = (providers.data?.providers ?? []).some((p) => p.capabilities.create);
  const canImport = (providers.data?.providers ?? []).some((p) => p.capabilities.search);
  const actions = (
    <>
      {ticket && canMake && (
        <Button variant="ghost" size="sm" compact pending={making} onClick={() => void designDoc()}>
          <FilePlus2 aria-hidden /> Create design doc
        </Button>
      )}
      <MenuButton
        label="Add a document"
        placement="bottom end"
        entries={() => [
          { label: 'Link a document…', onSelect: () => setDialog('link'), icon: <Link2 aria-hidden /> },
          { label: 'New document…', onSelect: () => setDialog('new'), disabled: !canMake },
          { label: 'Import…', onSelect: () => setDialog('import'), disabled: !canImport },
        ]}
      >
        <Button variant="ghost" size="sm" compact>Add <ChevronDown aria-hidden /></Button>
      </MenuButton>
    </>
  );
  const body = (
    <>
      {docs.isSuccess && list.length === 0 && <EmptyState size="inline">{empty}</EmptyState>}
      {list.length > 0 && (
        <ul aria-label="Linked documents" className="flex flex-col gap-1.5">
          {list.map((d) => <DocumentRow key={d.id} doc={d} provider={providerLabel(providers.data?.providers, d.provider)} beside={beside} onUnlink={() => unlink(d)} />)}
        </ul>
      )}
      <LoadError what="Documents" error={docs.error} onRetry={() => void docs.refetch()} />
      {dialog === 'new' && (
        <NewDocumentDialog projects={projects} projectId={projectId} ticket={ticket} onClose={done} onCreated={(d) => { done(); openDocument(d.id); }} />
      )}
      {dialog === 'import' && <ImportDocumentDialog projectId={projectId} ticket={ticket} onClose={done} onImported={done} />}
      {dialog === 'link' && (
        <LinkDocumentDialog
          title={ticket ? `Link a document to ${ticket.key}` : 'Link a document'}
          exclude={list.map((d) => d.id)}
          onClose={done}
          onPick={async (d) => {
            await api.linkDocument(d.id, link);
            invalidateDocuments(qc, [d.id]);
            done();
          }}
        />
      )}
    </>
  );
  return <>{wrap(actions, body)}</>;
}

export function TicketDocumentsBody({ ticket, wrap }: {
  ticket: { id: string; key: string; projectId: string };
  wrap: (actions: ReactNode, body: ReactNode) => ReactNode;
}) {
  return (
    <LinkedDocuments
      link={{ ticketId: ticket.id }}
      projectId={ticket.projectId}
      ticket={ticket}
      empty="None. Create a design doc, or link one."
      wrap={wrap}
    />
  );
}

export function ProjectDocumentsBody({ projectId, wrap }: {
  projectId: string;
  wrap: (actions: ReactNode, body: ReactNode) => ReactNode;
}) {
  return (
    <LinkedDocuments link={{ projectId }} projectId={projectId} empty="No documents are linked to this project." wrap={wrap} />
  );
}
