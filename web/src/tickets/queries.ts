import { useEffect, useMemo, useRef } from 'react';
import { keepPreviousData, useInfiniteQuery, useQueries, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { api, ApiError } from '../api/client';
import { useSameList } from '../common/useSameList';
import type { Session } from '../api/gen/Session';
import type { Ticket } from '../api/gen/Ticket';
import type { TicketQuery } from '../api/gen/TicketQuery';
import { useProjects } from '../projects/queries';
import { sessionsQuery } from '../sessions/queries';
import { POLL, pagedPoll } from '../common/poll';
import { isTicketKey } from './model';
import { workspacesQuery } from '../workspaces/queries';
import { findTab } from '../workspaces/model';

export const ticketKeys = {
  /** Every list of tickets (backlog pages, counts, pickers). */
  lists: ['tickets'] as const,
  list: (q: TicketQuery) => ['tickets', 'list', q] as const,
  count: (projectId: string) => ['tickets', 'count', projectId] as const,
  search: (q: TicketQuery) => ['tickets', 'search', q] as const,
  /** A ticket's hover card, by key (under `lists`, so a write refreshes it). */
  card: (key: string) => ['tickets', 'card', key.toUpperCase()] as const,
  one: (id: string) => ['ticket', id] as const,
  /** The id of the ticket a key names (any case). */
  byKey: (key: string) => ['ticket-by-key', key.toUpperCase()] as const,
  /** A ticket's timeline: every page (`timeline`) and the peek's last few (`recentEvents`) under it. */
  events: (id: string) => ['ticketEvents', id] as const,
  timeline: (id: string) => ['ticketEvents', id, 'all'] as const,
  recentEvents: (id: string, n: number | undefined) => ['ticketEvents', id, 'recent', n] as const,
  attachments: (id: string) => ['ticketAttachments', id] as const,
  /** An attached text file's content, by its URL (it never changes: a new file is a new attachment). */
  attachmentText: (src: string) => ['attachmentText', src] as const,
  labels: (projectId: string) => ['labels', projectId] as const,
  areas: (projectId: string) => ['areas', projectId] as const,
  forge: (projectId: string) => ['forge', projectId] as const,
  /** A project's board settings (its Done window), or the board across all projects' (null). */
  boardSettings: (projectId: string | null) => ['board-settings', projectId] as const,
};

/** After a write: every list, and the tickets it touched (their view, timeline). Labels may have changed too. */
export function invalidateTickets(qc: QueryClient, ids: string[] = []) {
  void qc.invalidateQueries({ queryKey: ticketKeys.lists });
  void qc.invalidateQueries({ queryKey: ['labels'] });
  for (const id of ids) {
    void qc.invalidateQueries({ queryKey: ticketKeys.one(id) });
    void qc.invalidateQueries({ queryKey: ticketKeys.events(id) });
  }
}

/**
 * The backlog: pages over the cursor. Loaded pages refetch every 2 s (every 15 s once more than two are loaded), and the previous filter's rows stay on screen while a new filter loads.
 */
export function useTicketPages(q: TicketQuery, enabled = true) {
  return useInfiniteQuery({
    queryKey: ticketKeys.list(q),
    enabled,
    queryFn: ({ pageParam }) => api.listTickets({ ...q, ...(pageParam ? { cursor: pageParam } : {}) }),
    initialPageParam: '' as string,
    getNextPageParam: (last) => last.nextCursor ?? undefined,
    refetchInterval: pagedPoll,
    placeholderData: keepPreviousData,
  });
}

/** The ticket a key names (`PDT-12`, any case), or null when no ticket has it. */
export async function ticketByKey(key: string): Promise<Ticket | null> {
  try {
    return await api.getTicket(key);
  } catch (e) {
    if (e instanceof ApiError && e.status === 404) return null;
    throw e;
  }
}

/**
 * The id of the ticket a path names, by key or id (PDT-111). Null while a key is being looked up, or when no ticket has
 * it (`missing`).
 */
export function useTicketId(ref: string | null): { id: string | null; missing: boolean } {
  const byKey = !!ref && isTicketKey(ref);
  const qc = useQueryClient();
  const q = useQuery({
    queryKey: ticketKeys.byKey(ref ?? ''),
    // pdtd looks a key up itself (PDT-271): a search's first page can miss a key that other tickets mention.
    queryFn: async () => {
      const t = await ticketByKey(ref!);
      if (t) qc.setQueryData(ticketKeys.one(t.id), t);
      return t?.id ?? null;
    },
    enabled: byKey,
    // A key's ticket never changes, but a miss can (the ticket is made later, or the lookup ran before it synced).
    staleTime: (q) => (q.state.data ? Infinity : 0),
  });
  if (!ref) return { id: null, missing: false };
  if (!byKey) return { id: ref, missing: false };
  return { id: q.data ?? null, missing: (q.isSuccess && q.data === null) || q.isError };
}

/** The query for one ticket, polled (`useQueries` over several shares it with `useTicket`). */
export const ticketQuery = (id: string) => ({
  queryKey: ticketKeys.one(id),
  queryFn: () => api.getTicket(id),
  refetchInterval: POLL.live,
});

export function useTicket(id: string | null) {
  return useQuery({ ...ticketQuery(id ?? ''), enabled: !!id });
}

export function useLabels(projectId: string | null) {
  return useQuery({
    queryKey: ticketKeys.labels(projectId ?? ''),
    queryFn: () => api.projectLabels(projectId!),
    enabled: !!projectId,
    staleTime: 10_000,
  });
}

/**
 * Every label in a scope, sorted: one project's, or (null) every project's, from the same per-project queries. The
 * filters' Label options, which must not depend on which tickets happen to be loaded (the Board loads no backlog rows).
 */
export function useScopeLabels(projectId: string | null, projectIds: string[]): string[] {
  const ids = projectId ? [projectId] : projectIds;
  const results = useQueries({
    queries: ids.map((id) => ({ queryKey: ticketKeys.labels(id), queryFn: () => api.projectLabels(id), staleTime: 10_000 })),
  });
  const key = JSON.stringify(results.map((r) => r.data ?? []));
  return useMemo(() => [...new Set((JSON.parse(key) as string[][]).flat())].sort(), [key]);
}

/** The project's forge (null: none); it changes rarely (its origin or `.pdt/project.toml`). */
export function useProjectForge(projectId: string | null) {
  return useQuery({
    queryKey: ticketKeys.forge(projectId ?? ''),
    queryFn: () => api.projectForge(projectId!),
    enabled: !!projectId,
    staleTime: 60_000,
  });
}

/** The project's configured areas (they change rarely: refetched on focus and once a minute). */
export function useProjectAreas(projectId: string | null) {
  return useQuery({
    queryKey: ticketKeys.areas(projectId ?? ''),
    queryFn: () => api.getProjectAreas(projectId!),
    enabled: !!projectId,
    staleTime: 30_000,
    refetchInterval: POLL.idle,
  });
}

/** Tickets matching `q` (key, number or words), for pickers and the palette. */
export function useTicketSearch(q: TicketQuery, enabled = true) {
  return useQuery({
    queryKey: ticketKeys.search(q),
    queryFn: () => api.listTickets(q),
    enabled,
    placeholderData: keepPreviousData,
    staleTime: 2000,
  });
}

/** Every project's sessions (the same queries the workspaces poll; read, not polled again), for the attempt and board activity dots. */
export function useAllSessions(): Session[] {
  const projects = useProjects();
  const qs = useQueries({ queries: (projects.data ?? []).map((p) => sessionsQuery(p.id)) });
  // The result arrays are new on every render; their data keeps its identity until a poll brings something new.
  // (Reading `dataUpdatedAt` here would re-render every caller on every poll.)
  const data = useSameList(qs.map((q) => q.data));
  return useMemo(() => data.flatMap((d) => d ?? []), [data]);
}

/**
 * Asks pdtd to check now whether the ticket's active attempt is merged (once per ticket per mount: the 60 s loop does
 * the rest) and keeps the answer in the ticket's cache.
 */
export function useCheckMerge(t: Pick<Ticket, 'id' | 'attempt'> | undefined) {
  const qc = useQueryClient();
  const checked = useRef(new Set<string>());
  const id = t?.id;
  const active = t?.attempt?.state === 'active';
  useEffect(() => {
    if (!id || !active || checked.current.has(id)) return;
    checked.current.add(id);
    api.checkMerge(id).then(
      (fresh) => {
        qc.setQueryData(ticketKeys.one(id), fresh);
        if (fresh.attempt?.state !== 'active') invalidateTickets(qc, [id]);
      },
      () => { /* The 60 s loop checks again; nothing to tell the user. */ },
    );
  }, [id, active, qc]);
}

/** The name of the workspace Open in workspace shows the ticket in: the one with its tab, else its project's. */
export function useTicketWorkspaceName(t: { id: string; projectId: string } | undefined): string | null {
  const workspaces = useQuery(workspacesQuery).data ?? [];
  if (!t) return null;
  return (findTab(workspaces, { kind: 'ticket', id: t.id })?.workspace ?? workspaces.find((w) => w.projectId === t.projectId))?.name ?? null;
}
