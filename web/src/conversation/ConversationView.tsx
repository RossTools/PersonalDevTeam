import { useCallback, useMemo, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { MessagesSquare } from 'lucide-react';
import { Button, EmptyState, Skeleton, type ApprovalAnswer } from '@ui';
import { cn } from '@ui/lib/utils';
import { api, type SessionPatch } from '../api/client';
import { answerRequest } from '../common/answerRequest';
import { guardedAnswer } from '../common/answerGuard';
import { answerSource } from '../common/answerSource';
import type { Delivery } from '../api/gen/Delivery';
import type { Session } from '../api/gen/Session';
import type { MarkdownRefs } from '../common/markdownRefs';
import { runAction } from '../common/useAction';
import { latestUsage } from './blocks';
import { limitWarning } from './completion';
import { ConversationComposer } from './ConversationComposer';
import type { EventsSocketLike } from './eventsSocket';
import { useAgents } from '../common/agents';
import { MessageList } from './MessageList';
import { PinnedApprovalBar } from './PinnedApprovalBar';
import { TurnAnnouncer } from './TurnAnnouncer';
import { useConversation, type ConversationData } from './useConversation';
import { useProjects } from '../projects/queries';
import { worktreesQuery } from '../common/worktrees';
import { PathText } from '../common/PathText';
import { invalidateSessions, sessionKeys } from '../sessions/queries';
import { useHostSettings, useAgentCapabilities } from '../host/queries';

/** What Continue sends after an interrupted turn. */
const CONTINUE_PROMPT = 'Continue where you left off.';

const thousands = (n: number) => (n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));

/** "Context 45% · 90k / 200k" from the latest usage report. */
function contextReadout(usage: ReturnType<typeof latestUsage>): string | null {
  if (!usage?.contextUsed || !usage.contextWindow) return null;
  const pct = Math.round((usage.contextUsed / usage.contextWindow) * 100);
  return `Context ${pct}% · ${thousands(usage.contextUsed)} / ${thousands(usage.contextWindow)}`;
}

/** "Running in the background: Wait for CI": what the agent left running, which reports back in a turn of its own. */
function backgroundLine(tasks: { description: string }[]): string | null {
  if (tasks.length === 0) return null;
  const names = tasks.map((t) => t.description || 'a task').join(', ');
  return tasks.length === 1 ? `Running in the background: ${names}` : `${tasks.length} running in the background: ${names}`;
}

/** Background tasks a restart of PDT stopped: the agent hears of them with the next message (PDT-311). */
function stoppedLine(tasks: { description: string }[]): string | null {
  if (tasks.length === 0) return null;
  const names = tasks.map((t) => t.description || 'a task').join(', ');
  return `Background tasks stopped by the restart: ${names}. The agent is told with your next message.`;
}

/**
 * An agent session shown as a conversation: the message list over the composer. Sending also reopens a
 * parked, stopped or ended conversation, so there is no separate restart flow.
 */
export function ConversationView({ session, socketFactory, className, banner, readOnly, empty, placeholder }: {
  session: Session;
  /** Tests: a fake WebSocket. */
  socketFactory?: (url: string) => EventsSocketLike;
  className?: string;
  /** A quiet line over the composer. */
  banner?: ReactNode;
  /** Shown instead of the composer: the conversation is only to read (an ended PM session). */
  readOnly?: ReactNode;
  /** Replaces "Ask <agent> something" while there are no messages (the PM's own). */
  empty?: ReactNode;
  /** The composer's placeholder while the agent is idle. */
  placeholder?: string;
}) {
  const conv = useConversation(session.id, socketFactory);
  return <ConversationPane session={session} conv={conv} className={className} banner={banner} readOnly={readOnly} empty={empty} placeholder={placeholder} />;
}

/** The conversation for events the caller follows (SessionView shares one socket between its header and this). */
export function ConversationPane({ session, conv, banner, readOnly, empty, placeholder, className }: {
  session: Session;
  conv: ConversationData;
  /** A quiet line over the composer (e.g. "Also open in the terminal"). */
  banner?: ReactNode;
  /** Shown instead of the composer. */
  readOnly?: ReactNode;
  /** Replaces "Ask <agent> something" while there are no messages. */
  empty?: ReactNode;
  /** The composer's placeholder while the agent is idle. */
  placeholder?: string;
  className?: string;
}) {
  const qc = useQueryClient();
  const state = conv.state;
  const turnRunning = state?.turnRunning ?? false;
  const agent = session.agent ?? 'claude';
  const agentName = useAgents().label(agent);
  const caps = useAgentCapabilities(agent);
  const hostSettings = useHostSettings();
  const projects = useProjects();
  const project = projects.data?.find((p) => p.id === session.projectId) ?? null;
  const worktrees = useQuery({ ...worktreesQuery(session.projectId), enabled: !!session.worktreeId });
  const branch = worktrees.data?.find((w) => w.id === session.worktreeId)?.branch ?? null;
  // Ticket keys, PRs, the checkout's file paths and SHAs show as pills and links (PDT-382).
  const refs = useMemo<MarkdownRefs>(() => ({
    sessionId: project ? session.id : null,
    projectKey: project?.key ?? null,
    worktreeId: session.worktreeId,
    forge: project?.forge ?? null,
  }), [project, session.id, session.worktreeId]);

  const refreshSessions = () => Promise.all([
    invalidateSessions(qc, session.projectId),
    qc.invalidateQueries({ queryKey: sessionKeys.one(session.id) }),
  ]);
  const patch = useMutation({
    mutationFn: (p: SessionPatch) => api.updateSession(session.id, p),
    onSuccess: () => void refreshSessions(),
  });
  const shownModel = patch.isPending && patch.variables.model !== undefined ? patch.variables.model : session.model;
  const shownMode =
    patch.isPending && patch.variables.permissionMode
      ? patch.variables.permissionMode
      : state?.permissionMode ?? session.permissionMode ?? 'ask';

  const send = async (text: string, delivery?: Delivery, images?: string[]) => {
    await api.sendMessage(session.id, { text, ...(delivery ? { delivery } : {}), ...(images?.length ? { images } : {}) });
    // A parked or ended session comes back to life; the list shows it sooner.
    if (session.status !== 'running') void refreshSessions();
  };
  // A double-click answers one card, and a click on the card that moved up after an answer does nothing (PDT-623).
  const answer = (requestId: string, a: ApprovalAnswer, rows?: number[]) =>
    guardedAnswer(() => answerRequest(session.id, requestId, a, rows, answerSource()));
  const interrupt = () => void runAction(() => api.interruptSession(session.id));
  const usage = latestUsage(conv.rows);
  const background = backgroundLine(state?.backgroundTasks ?? []);
  const stopped = stoppedLine(state?.stoppedBackground ?? []);
  const searchFiles = useCallback((q: string) => api.sessionFiles(session.id, q), [session.id]);
  const upload = useCallback((file: File) => api.uploadAttachment(session.id, file), [session.id]);
  const imageUrl = useCallback((id: string) => api.attachmentUrl(session.id, id), [session.id]);
  const fullOutput = useCallback(async (item: string) => {
    const [e] = await api.sessionEventOfItem(session.id, item);
    return e?.event.kind === 'tool_call' ? e.event.output ?? null : null;
  }, [session.id]);
  // Never automatic: a turn cut off by a restart or a crash waits for this click.
  const continueTurn = () => runAction(() => send(CONTINUE_PROMPT));

  return (
    <div className={cn('flex min-h-0 flex-1 flex-col', className)}>
      <MessageList
        rows={conv.rows}
        provisional={conv.provisional}
        streams={conv.streams}
        turnRunning={turnRunning}
        pending={state?.pending ?? []}
        onAnswer={answer}
        imageUrl={imageUrl}
        agent={agent}
        onContinue={continueTurn}
        refs={refs}
        remember={`conversation:${session.id}`}
        hasEarlier={conv.hasEarlier}
        onLoadEarlier={conv.loadEarlier}
        fullOutput={fullOutput}
        empty={
          // Never a blank pane while the stored messages come in (PDT-619).
          !conv.ready ? <Skeleton lines={6} label="Loading the conversation" /> : empty ?? (
            <EmptyState icon={<MessagesSquare />} className="mt-16 border-0">
              <span title={session.cwd}>
                {/* Where, in the words people know it by: the branch and project, not the folder's path (PDT-910). */}
                Ask {agentName} something. {project && (!session.worktreeId || branch) ? (
                  branch ? <>It works on <b className="font-mono break-all">{branch}</b> in {project.name}.</> : <>It works in {project.name}.</>
                ) : <>It works in <PathText path={session.cwd} className="inline-flex max-w-full align-bottom" />.</>}
              </span>
            </EmptyState>
          )
        }
      />
      {banner}
      {/* Mounted whether or not it has a line, so screen readers hear the lines that come into it (PDT-762). */}
      <div role="status">
        {background && (
          <p className="truncate px-4 pb-1 text-center text-meta text-muted-foreground" title={background}>
            {background}
          </p>
        )}
        {stopped && (
          <p className="truncate px-4 pb-1 text-center text-meta text-muted-foreground" title={stopped}>
            {stopped}
          </p>
        )}
        {conv.slow && !conv.ready ? (
          // Never only a skeleton for long: what came so far shows, and Retry makes a new connection (PDT-630).
          <p className="px-4 pb-1 text-center text-meta text-muted-foreground">
            Still loading…{' '}
            <Button variant="ghost" size="sm" compact onClick={conv.retry}>Retry</Button>
          </p>
        ) : conv.status === 'reconnecting' && (
          <p className="px-4 pb-1 text-center text-meta text-muted-foreground">Reconnecting…</p>
        )}
      </div>
      <TurnAnnouncer rows={conv.rows} turnRunning={turnRunning} stopped={!!state?.stopped} ready={conv.ready} agentName={agentName} />
      <PinnedApprovalBar rows={conv.rows} agentName={agentName} />
      {readOnly ?? <ConversationComposer
        key={session.id}
        draftKey={session.id}
        turnRunning={turnRunning}
        onSend={send}
        onInterrupt={interrupt}
        stopped={state?.stopped ?? null}
        agentName={agentName}
        placeholder={placeholder}
        models={caps.data?.models ?? []}
        model={shownModel ?? null}
        defaultModel={hostSettings.data?.settings.agentModels?.[agent] ?? null}
        onModel={(model) => patch.mutate({ model })}
        permissionModes={caps.data?.permissionModes ?? []}
        permissionMode={shownMode}
        onPermissionMode={(permissionMode) => patch.mutate({ permissionMode })}
        readout={[state?.billing, contextReadout(usage)].filter(Boolean).join(' · ') || null}
        limit={limitWarning(usage?.rateLimits ?? [], Date.now())}
        commands={caps.data?.commands ?? []}
        terminalCommands={caps.data?.terminalCommands ?? []}
        onSearchFiles={searchFiles}
        onUpload={upload}
      />}
    </div>
  );
}
