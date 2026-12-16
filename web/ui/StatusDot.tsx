import { cn } from '@ui/lib/utils';

/**
 * running = working (green), waiting = needs you (amber), failed (red), idle (grey), ended = hollow grey ring,
 * background = a hollow green ring (waiting on background work; pulses slowly).
 */
export type Status = 'running' | 'waiting' | 'failed' | 'idle' | 'ended' | 'background';

const color: Record<Status, string> = {
  running: 'bg-running',
  waiting: 'bg-waiting',
  failed: 'bg-failed',
  idle: 'bg-idle',
  ended: 'border border-idle bg-transparent',
  background: 'border-2 border-running bg-transparent',
};

/**
 * The state dot. `pulse` applies to `running` only (an agent working); `background` always pulses, slowly.
 * Neither pulses under reduced motion. `label` overrides the accessible name (defaults to the status); `decorative`
 * hides it where text beside it already says the state ("Host connected").
 */
export function StatusDot({
  status,
  pulse = false,
  label,
  decorative = false,
  title,
  className,
}: {
  status: Status;
  pulse?: boolean;
  label?: string;
  decorative?: boolean;
  /** Hover text (the label is the accessible name). */
  title?: string;
  className?: string;
}) {
  return (
    <span
      role={decorative ? undefined : 'img'}
      aria-label={decorative ? undefined : label ?? status}
      aria-hidden={decorative || undefined}
      title={title}
      data-status={status}
      data-pulse={pulse && status === 'running' ? '' : undefined}
      className={cn(
        'inline-block size-2 shrink-0 rounded-full',
        color[status],
        pulse && status === 'running' && 'animate-pulse motion-reduce:animate-none',
        status === 'background' && 'animate-pulse-slow motion-reduce:animate-none',
        className,
      )}
    />
  );
}
