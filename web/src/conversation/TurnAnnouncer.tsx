import { useEffect, useRef, useState } from 'react';
import type { ConversationEvent } from '../api/gen/ConversationEvent';
import { openRequest } from './blocks';

/** Where the agent's turn is, as far as someone who can't see the working row needs to know. */
type TurnPhase = 'working' | 'waiting' | 'idle' | 'stopped';

function turnPhase(rows: ConversationEvent[], turnRunning: boolean, stopped: boolean): TurnPhase {
  if (openRequest(rows)) return 'waiting';
  if (turnRunning) return 'working';
  return stopped ? 'stopped' : 'idle';
}

/** What a change to `next` says; null says nothing (the conversation was already idle). */
function announcement(prev: TurnPhase, next: TurnPhase, agentName: string): string | null {
  if (prev === next) return null;
  switch (next) {
    case 'working': return `${agentName} is working`;
    case 'waiting': return `${agentName} is waiting for you`;
    case 'stopped': return `${agentName} stopped`;
    case 'idle': return prev === 'stopped' ? null : `${agentName} is done`;
  }
}

/**
 * The conversation's one screen-reader status (PDT-762): always mounted, so screen readers hear each change of
 * its text, and it changes only when the turn does (working, waiting for you, done, stopped), never with the clock.
 * Nothing is said for the state a conversation opens in, until `ready`.
 */
export function TurnAnnouncer({ rows, turnRunning, stopped, ready, agentName }: {
  rows: ConversationEvent[];
  turnRunning: boolean;
  stopped: boolean;
  /** The stored conversation and its state are in: before this, a phase is what it opened in, not a change. */
  ready: boolean;
  agentName: string;
}) {
  const phase = turnPhase(rows, turnRunning, stopped);
  const prev = useRef<TurnPhase | null>(null);
  const [text, setText] = useState('');
  useEffect(() => {
    if (!ready) return;
    const was = prev.current;
    prev.current = phase;
    if (was === null) return;
    const said = announcement(was, phase, agentName);
    if (said !== null) setText(said);
  }, [ready, phase, agentName]);
  return <p role="status" className="sr-only" data-testid="turn-status">{text}</p>;
}
