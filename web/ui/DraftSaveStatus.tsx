import { Button } from './Button';
import { StatusDot } from './StatusDot';
import { RelativeTime } from './Timeline';

/** Where a draft saved as it is typed stands. `saved`: the server has what is shown; `pending`: edited, saving soon; `saving`; `error`: the last save failed. */
export type DraftState = 'saved' | 'pending' | 'saving' | 'error';

/**
 * A draft's save state beside its editor (a note's, a todo's, a doc's): Saving…, Not saved with Retry, or Saved. With
 * `savedAt` it says when ("Saved · edited 5m ago"), and nothing while it is null (a note not saved yet). Retry shows
 * only with `onRetry`. Only the words are a live region (Saving…, Saved, Not saved): the dot repeats them, the ticking
 * time and Retry sit outside it, so a screen reader hears each change once.
 */
export function DraftSaveStatus({ state, savedAt, onRetry }: { state: DraftState; savedAt?: number | null; onRetry?: () => void }) {
  const error = state === 'error';
  const saving = state === 'saving' || state === 'pending';
  const saved = !error && !saving && savedAt !== null;
  const dot = error ? 'failed' : saving ? 'waiting' : saved && savedAt !== undefined ? 'running' : null;
  return (
    <span className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
      {dot && <span aria-hidden className="inline-flex"><StatusDot status={dot} /></span>}
      <span role="status" className={error ? 'text-destructive' : undefined}>
        {error ? 'Not saved' : saving ? 'Saving…' : saved ? 'Saved' : null}
      </span>
      {saved && savedAt != null && <>{' '}<span>· edited <RelativeTime time={savedAt} /></span></>}
      {error && onRetry && <Button variant="ghost" size="sm" onClick={onRetry}>Retry</Button>}
    </span>
  );
}
