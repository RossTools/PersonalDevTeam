import { Button, RelativeTime, StatusDot } from '@ui';
import type { SaveState } from './useNoteDraft';

/**
 * A draft's save state beside its editor (a note's, a todo's): Saving…, Not saved with Retry, or Saved. With `savedAt`
 * it says when ("Saved · edited 5m ago"), and nothing while it is null (a note not saved yet). Only the words are a
 * live region (Saving…, Saved, Not saved): the dot repeats them, the ticking time and Retry sit outside it, so a
 * screen reader hears each change once.
 */
export function DraftSaveStatus({ state, savedAt, onRetry }: { state: SaveState; savedAt?: number | null; onRetry: () => void }) {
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
      {error && <Button variant="ghost" size="sm" onClick={onRetry}>Retry</Button>}
    </span>
  );
}
