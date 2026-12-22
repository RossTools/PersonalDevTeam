import { Check } from 'lucide-react';

/** Where a control's save is: nothing to show, saving, just saved, or failed. */
export type SaveState = { kind: 'idle' } | { kind: 'saving' } | { kind: 'saved' } | { kind: 'error'; message: string };

/** "Saved ✓" for a moment after a save, or the error, beside the control. */
export function SaveStatus({ state }: { state: SaveState }) {
  if (state.kind === 'error') return <span role="alert" className="text-xs text-destructive">{state.message}</span>;
  if (state.kind === 'saved') {
    return (
      <span role="status" className="flex items-center gap-1 text-xs text-muted-foreground">
        <Check aria-hidden className="size-3" />Saved
      </span>
    );
  }
  return null;
}
