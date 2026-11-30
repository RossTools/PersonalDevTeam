import { Button, RelativeTime, StatusDot } from '@ui';
import type { SaveState } from './useNoteDraft';

/**
 * A draft's save state beside its editor (a note's, a todo's): Saving…, Not saved with Retry, or Saved. With `savedAt`
 * it says when ("Saved · edited 5m ago"), and nothing while it is null (a note not saved yet).
 */
export function DraftSaveStatus({ state, savedAt, onRetry }: { state: SaveState; savedAt?: number | null; onRetry: () => void }) {
  return (
    <span role="status" className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
      {state === 'error' ? (
        <>
          <StatusDot status="failed" label="Not saved" />
          <span className="text-destructive">Not saved</span>
          <Button variant="ghost" size="sm" onClick={onRetry}>Retry</Button>
        </>
      ) : state === 'saving' || state === 'pending' ? (
        <>
          <StatusDot status="waiting" label="Saving" />
          Saving…
        </>
      ) : savedAt === undefined ? (
        'Saved'
      ) : savedAt !== null ? (
        <>
          <StatusDot status="running" label="Saved" />
          <span>Saved · edited <RelativeTime time={savedAt} /></span>
        </>
      ) : null}
    </span>
  );
}
