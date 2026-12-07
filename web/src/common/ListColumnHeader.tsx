import type { ReactNode, Ref } from 'react';
import { Plus } from 'lucide-react';
import { Button } from '@ui';
import { NewFab } from './NewFab';
import { PHONE_QUERY, useMediaQuery } from './useMediaQuery';

/**
 * The top of every view's list column, built one way (PDT-678, PDT-851): the title,
 * then any `extra` icon buttons, then `+ New` (named `newLabel` for screen readers). On a phone the top bar already
 * shows the title and New is the floating ＋ (PDT-771), so there is no row: `extra` belongs under the top bar's ⋯ there.
 */
export function ListColumnHeader({ title, newLabel, onNew, newDisabled, newRef, extra }: {
  title: string;
  /** What New makes, in full ("New note"); without `onNew` there is no New. */
  newLabel?: string;
  onNew?: () => void;
  newDisabled?: boolean;
  /** The New button (or the phone's ＋), for focus to return to. */
  newRef?: Ref<HTMLButtonElement>;
  /** Icon buttons or a `⋯` menu before New (not shown on a phone). */
  extra?: ReactNode;
}) {
  const phone = useMediaQuery(PHONE_QUERY);
  if (phone) return onNew ? <NewFab ref={newRef} label={newLabel ?? 'New'} onClick={onNew} disabled={newDisabled} /> : null;
  return (
    <div className="flex min-h-control-md items-center gap-1 pt-2.5 pr-1.5 pb-2 pl-3">
      <h2 className="flex-1 truncate text-sm font-semibold tracking-tight">{title}</h2>
      {extra}
      {onNew && (
        <Button ref={newRef} size="sm" aria-label={newLabel} disabled={newDisabled} onClick={onNew}>
          <Plus aria-hidden /> New
        </Button>
      )}
    </div>
  );
}
