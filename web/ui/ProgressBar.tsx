import { cn } from '@ui/lib/utils';

export type BarTone = 'accent' | 'neutral' | 'running' | 'waiting' | 'failed';

const fill: Record<BarTone, string> = {
  accent: 'bg-primary',
  neutral: 'bg-muted-foreground',
  running: 'bg-running',
  waiting: 'bg-waiting',
  failed: 'bg-failed',
};

interface BarProps {
  /** How far along, from 0 to `max`. */
  value: number;
  /** 1 by default (`value` a fraction); the number of steps for a count. */
  max?: number;
  /** Its accessible name ("Setup progress", "Disk used"). */
  label: string;
  /** The fill: `accent` by default; a status tone only when it shows state (a disk running low). */
  tone?: BarTone;
  /** Its width (`w-24`, `flex-1`); it is 6px high. */
  className?: string;
}

function Bar({ role, value, max = 1, label, tone = 'accent', className }: BarProps & { role: 'progressbar' | 'meter' }) {
  const share = max > 0 ? Math.min(Math.max(value / max, 0), 1) : 0;
  return (
    <span
      role={role}
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={max}
      aria-valuenow={value}
      className={cn('block h-1.5 overflow-hidden rounded-full bg-muted', className)}
    >
      <span
        className={cn('block h-full transition-[width] motion-reduce:transition-none', fill[tone])}
        style={{ width: `${share * 100}%` }}
      />
    </span>
  );
}

/** How far a task has got (setup's steps, an upload): a thin bar on the muted track. */
export function ProgressBar(props: BarProps) {
  return <Bar role="progressbar" {...props} />;
}

/** How full something is (a disk): the same bar as `ProgressBar`, for a level rather than progress. */
export function Meter(props: BarProps) {
  return <Bar role="meter" {...props} />;
}
