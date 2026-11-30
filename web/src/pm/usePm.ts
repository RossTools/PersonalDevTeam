import { useCallback, useEffect, useRef, useSyncExternalStore } from 'react';
import { keepPreviousData, useQuery, useQueryClient } from '@tanstack/react-query';
import { useConfirm } from '@ui';
import { api } from '../api/client';
import type { PmSessionInfo } from '../api/gen/PmSessionInfo';
import type { PmState } from '../api/gen/PmState';
import type { RotateReason } from '../api/gen/RotateReason';
import { runAction } from '../common/useAction';
import { usePlugins } from '../plugins/queries';
import { POLL, READS_POLL } from '../common/poll';
import { pmKeys } from './queries';

/** How many ended conversations the PM's poll lists at first, and how many more each Show older adds (PDT-760). */
export const ENDED_PAGE = 50;
let endedShown = ENDED_PAGE;
const endedListeners = new Set<() => void>();
const subscribeEnded = (f: () => void) => {
  endedListeners.add(f);
  return () => { endedListeners.delete(f); };
};

/** Lists the next [ENDED_PAGE] older ended conversations, in every reader of the poll. */
export function showOlderEnded() {
  endedShown += ENDED_PAGE;
  endedListeners.forEach((f) => f());
}

/**
 * The PM's conversations (PDT-81): every open one and only the newest ended ones (ended ones pile up). One query for
 * every reader: Show older raises it for all of them. Only the shell polls (`poll`, [usePmSummary]); the others read
 * its answers.
 */
function usePmQuery(poll = false) {
  const ended = useSyncExternalStore(subscribeEnded, () => endedShown);
  return {
    queryKey: pmKeys.list(ended),
    queryFn: () => api.pm(ended),
    placeholderData: keepPreviousData,
    ...(poll ? { refetchInterval: POLL.live } : READS_POLL),
  };
}

/** The PM's conversations, read from the shell's poll. */
export function usePm() {
  return useQuery(usePmQuery());
}

/**
 * One conversation with its whole journal (the list has its first line), or one the list leaves out (an older ended
 * one). Null: none.
 */
export function usePmConversation(id: string | null | undefined) {
  return useQuery({ queryKey: pmKeys.one(id ?? null), queryFn: () => api.pmConversation(id!), enabled: !!id });
}

/** A PM conversation as the shell reads it (the rail's dot, the phone's title): nothing that changes while it works. */
export interface PmSummary {
  id: string;
  title: string;
  /** [isUnread], the conversation on screen aside. */
  unread: boolean;
}

export const pmSummary = (info: PmSessionInfo): PmSummary => ({ id: info.session.id, title: info.title, unread: isUnread(info, null) });

const selectSummary = (pm: PmState) => ({ current: pm.current?.id ?? null, conversations: pm.sessions.map(pmSummary) });

/**
 * The PM's conversations for the shell, from the same poll: kept the same object while their ids, titles and unread
 * marks are, so a turn running doesn't re-render the whole app (PDT-454). Only the shell polls (`poll`); the other
 * readers of the PM's state read its answers.
 */
export function usePmSummary({ poll = false } = {}) {
  return useQuery({ ...usePmQuery(poll), select: selectSummary });
}

/** A PM conversation that is open, as a picker lists it. */
interface PmOpenConversation {
  id: string;
  projectId: string;
  title: string;
}

const selectOpen = (pm: PmState): PmOpenConversation[] =>
  openConversations(pm.sessions).map((s) => ({ id: s.session.id, projectId: s.session.projectId, title: s.title }));

/** The PM's open conversations, from the same poll: the same array while their ids and titles are. */
export function usePmOpenConversations() {
  return useQuery({ ...usePmQuery(), select: selectOpen });
}

export function useRefreshPm() {
  const qc = useQueryClient();
  return () => Promise.all([qc.invalidateQueries({ queryKey: pmKeys.pm }), qc.invalidateQueries({ queryKey: pmKeys.notes })]);
}

/**
 * What the PM view shows (PDT-149): `current` (the newest open conversation on a desktop, the list of conversations on
 * a phone), `new` (the box whose first message starts a conversation), `earlier` (the ended ones) or a conversation by
 * id. The notes have a view of their own (PDT-143).
 */
export type PmSelection = 'current' | 'earlier' | 'new' | (string & {});

/**
 * Why a conversation ended, after "because". Only the user's Close and Reset end one now (PDT-167, PDT-308); the
 * others are older.
 */
export const REASON_LABEL: Record<RotateReason, string> = {
  context: 'its context filled up',
  age: 'it was a day old',
  user: 'you closed it',
  reset: 'you reset it',
};

/** The conversations still open, the most recently active first (the API's order). */
export const openConversations = (sessions: PmSessionInfo[]) => sessions.filter((s) => s.open);

/**
 * The conversations that ended, newest first. A reset one is left out when a conversation carries on from it (PDT-308):
 * that one links to it. One whose reset never finished is listed like a closed one.
 */
export const earlier = (sessions: PmSessionInfo[]) => {
  const carriedOn = new Set(sessions.map((s) => s.resetFrom).filter(Boolean));
  return sessions.filter((s) => !s.open && !carriedOn.has(s.session.id));
};

/**
 * Whether a conversation's reset is under way (PDT-308): it is writing its journal, or has just ended and its fresh one
 * is starting (still open). An ended one that was reset is not.
 */
export const resetting = (info: PmSessionInfo) => info.open && info.rotation !== 'none' && info.reason === 'reset';

/** A journal's first line, for list rows. */
/** Where a conversation is held besides PDT, for its list row and header (PDT-304: a chat plugin's DMs): `via` is the
 * plugin's id, named as Settings → Plugins names it. */
export function useViaLabel() {
  const plugins = usePlugins();
  return (info: PmSessionInfo) => (info.via ? `via ${plugins.data?.find((p) => p.id === info.via)?.label ?? info.via}` : null);
}
export const firstLine = (text: string | null) => (text ?? '').split('\n').find((l) => l.trim())?.replace(/^#+\s*/, '') ?? '';

/**
 * Whether a PM conversation has a reply the user hasn't seen (PDT-145): its turn ended since they last looked, it
 * isn't running a turn now, and it isn't the one on screen (`shown`; opening it marks it seen). An ending or ended
 * conversation's last turn is its journal, not a reply.
 */
export const isUnread = ({ session: s, open, rotation }: PmSessionInfo, shown: string | null) =>
  open && rotation === 'none' && s.unseen && s.activity !== 'working' && s.id !== shown;

/** Whether any PM conversation is unread: the rail's dot. */
export const pmUnread = (conversations: PmSummary[] | undefined, shown: string | null) =>
  !!conversations?.some((c) => c.unread && c.id !== shown);

/** The conversation `selection` shows: `current` is the newest open one. */
export function shownConversation(sessions: PmSessionInfo[] | undefined, current: string | null | undefined, selection: PmSelection) {
  const id = selection === 'current' ? current : selection;
  return id ? sessions?.find((s) => s.session.id === id) : undefined;
}

/**
 * The conversation on show now (null once the view is gone), for an action that answers later: a reset that takes
 * minutes switches the screen to the fresh conversation only if the old one is still on show (PDT-308).
 */
export function useShownRef(shown: string | null) {
  const ref = useRef<string | null>(shown);
  useEffect(() => { ref.current = shown; }, [shown]);
  useEffect(() => () => { ref.current = null; }, []);
  return ref;
}

/**
 * Renaming, closing and resetting a PM conversation (closing and resetting ask first). `onClosed` runs once it is
 * closing, `onReset` with the fresh conversation once a reset is done (PDT-308).
 */
export function usePmActions(onClosed?: (id: string) => void, onReset?: (id: string, fresh: string) => void) {
  const refresh = useRefreshPm();
  const confirm = useConfirm();
  const rename = useCallback((id: string, title: string) => {
    void runAction(async () => {
      await api.renamePm(id, title);
      await refresh();
    });
  }, [refresh]);
  const close = useCallback((info: PmSessionInfo) => {
    void runAction(async () => {
      const { ok } = await confirm({
        title: `Close “${info.title}”?`,
        body: 'It writes its journal for later conversations, then ends and stays readable. The others stay open.',
        action: 'Close',
      });
      if (!ok) return;
      await api.closePm(info.session.id);
      await refresh();
      onClosed?.(info.session.id);
    });
  }, [confirm, refresh, onClosed]);
  const reset = useCallback((info: PmSessionInfo) => {
    void runAction(async () => {
      const { ok } = await confirm({
        title: `Reset “${info.title}”?`,
        body: 'Starts this conversation fresh. Its journal is kept and the new one starts from it.',
        action: 'Reset',
      });
      if (!ok) return;
      // It answers once the journal is written: the conversation shows it resetting meanwhile.
      const fresh = await api.resetPm(info.session.id);
      await refresh();
      onReset?.(info.session.id, fresh.id);
    });
  }, [confirm, refresh, onReset]);
  return { rename, close, reset };
}
