// Documents (PDT-314): their queries, polled with the rest of the UI, and what invalidates them.
import { keepPreviousData, useQuery, type QueryClient } from '@tanstack/react-query';
import { api, ApiError } from '../api/client';
import type { DocumentFilter } from '../api/gen/DocumentFilter';
import type { DocumentKind } from '../api/gen/DocumentKind';
import type { FoundFiles } from '../api/gen/FoundFiles';
import type { ProviderInfo } from '../api/gen/ProviderInfo';
import { routePath } from '../shell/route';
import { navigate } from '../shell/router';
import { POLL } from '../common/poll';

export const documentKeys = {
  all: ['documents'] as const,
  /** Every list of documents (the Documents view, a ticket's or project's). */
  lists: ['documents', 'list'] as const,
  list: (f: DocumentFilter) => ['documents', 'list', f] as const,
  one: (id: string) => ['documents', 'one', id] as const,
  content: (id: string) => ['documents', 'content', id] as const,
  comments: (id: string) => ['documents', 'comments', id] as const,
  changes: (id: string) => ['documents', 'changes', id] as const,
  charts: (id: string) => ['documents', 'charts', id] as const,
  version: (id: string) => ['documents', 'version', id] as const,
  providers: (project: string | null) => ['documents', 'providers', project] as const,
  /** Every provider's searches, and one provider's. */
  providerSearches: (provider?: string) => ['documents', 'provider-files', ...(provider === undefined ? [] : [provider])] as const,
  /** A provider's files a search finds (read from the provider). */
  providerFiles: (provider: string | null, q: string) => ['documents', 'provider-files', provider, q] as const,
  /** Every session's documents beside it. */
  besides: ['documents', 'beside'] as const,
  /** The documents open beside a session. */
  beside: (sessionId: string) => ['documents', 'beside', sessionId] as const,
  /** A project's provider and documents folder. */
  projectSettings: (projectId: string) => ['documents', 'project-settings', projectId] as const,
};

export const KIND_LABEL: Record<DocumentKind, string> = { doc: 'Doc', sheet: 'Sheet' };

/**
 * The documents a filter lets through, the most recently changed first (the last answer shows while the next loads).
 * Polled with the rest of the UI unless `poll` is false (a picker, which shows what was there when it opened).
 */
export function useDocuments(f: DocumentFilter, { enabled = true, poll = true }: { enabled?: boolean; poll?: boolean } = {}) {
  return useQuery({
    queryKey: documentKeys.list(f),
    queryFn: () => api.documents(f),
    refetchInterval: poll ? POLL.live : false,
    enabled,
    placeholderData: keepPreviousData,
  });
}

/** One document (null once it is gone). */
export function useDocument(id: string | null) {
  return useQuery({
    queryKey: documentKeys.one(id ?? ''),
    queryFn: () => api.document(id!).catch((e: unknown) => {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }),
    enabled: id !== null,
    refetchInterval: POLL.live,
  });
}

/** A document's content, read from its provider (not polled: providers may be slow or rate-limited). */
export function useDocumentContent(id: string) {
  return useQuery({ queryKey: documentKeys.content(id), queryFn: () => api.documentContent(id), retry: false });
}

/** A document's version now, every 15 s while `enabled` (cheaper than its content: an open page reads that again when
 * this changes). */
export function useDocumentVersion(id: string, enabled: boolean) {
  return useQuery({ queryKey: documentKeys.version(id), queryFn: () => api.documentVersion(id), refetchInterval: POLL.paged, retry: false, enabled });
}

/** The providers this host has, and where new documents (in `project`) go. They change only with plugins. */
export function useDocumentProviders(project: string | null = null) {
  return useQuery({ queryKey: documentKeys.providers(project), queryFn: () => api.documentProviders(project), staleTime: 30_000 });
}

export const providerLabel = (providers: ProviderInfo[] | undefined, id: string) =>
  providers?.find((p) => p.id === id)?.label ?? id;

/**
 * After a write to documents (made, imported, renamed, deleted, linked or unlinked): the lists, the panels beside
 * sessions and the documents it touched. Never their content or versions: those read the provider, and none of these
 * writes changes what a document says. A provider's searches are only marked stale (their "In PDT" and "On this ticket"
 * may have changed, PDT-949): the Import dialog searches again when it next opens, not now.
 */
export function invalidateDocuments(qc: QueryClient, ids: string[] = []) {
  void qc.invalidateQueries({ queryKey: documentKeys.lists });
  void qc.invalidateQueries({ queryKey: documentKeys.besides });
  void qc.invalidateQueries({ queryKey: documentKeys.providerSearches(), refetchType: 'none' });
  for (const id of ids) void qc.invalidateQueries({ queryKey: documentKeys.one(id) });
}

/**
 * After importing a provider's file (`reference`) as `documentId`, onto `ticketId` when there is one: every search of
 * that provider that found it shows it in PDT, and on the ticket, at once (PDT-949).
 */
export function markImported(qc: QueryClient, provider: string, reference: string, documentId: string, ticketId: string | null) {
  qc.setQueriesData<FoundFiles>({ queryKey: documentKeys.providerSearches(provider) }, (found) => found && {
    ...found,
    files: found.files.map((f) => f.reference !== reference ? f : {
      ...f,
      documentId,
      ticketIds: ticketId && !f.ticketIds.includes(ticketId) ? [...f.ticketIds, ticketId] : f.ticketIds,
    }),
  });
}

/** Shows a document in the Documents view. */
export function openDocument(id: string) {
  navigate(routePath({ view: 'documents', doc: id }));
}

/**
 * A document's comments (refetched when its event stream says they changed). A `live` provider's (PDT's own) poll with
 * the rest of the UI; another's are read from the provider each time (Google Drive), so they poll as slowly as its
 * version does (PDT-665).
 */
export function useDocumentComments(id: string, enabled: boolean, live: boolean) {
  return useQuery({
    queryKey: documentKeys.comments(id),
    queryFn: () => api.documentComments(id),
    enabled,
    refetchInterval: live ? POLL.live : POLL.paged,
    retry: false,
  });
}

/** A local sheet's charts with their numbers (refetched after every change). */
export function useDocumentCharts(id: string, enabled: boolean) {
  return useQuery({ queryKey: documentKeys.charts(id), queryFn: () => api.documentCharts(id), enabled, retry: false });
}
