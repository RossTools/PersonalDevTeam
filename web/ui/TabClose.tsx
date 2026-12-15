import { X } from 'lucide-react';
import { buttonVariants } from '@ui/primitives/button';
import { cn } from '@ui/lib/utils';

/**
 * The × on a closable tab in a hand-built tab strip: for the pointer only. It is no Tab stop and is hidden from
 * screen readers (a tab list holds only tabs), so give the tab `closeTabKeyDown` and `aria-keyshortcuts={CLOSE_TAB_KEYS}`:
 * Delete or Backspace on the focused tab is the keyboard's way to close it.
 */
export function TabClose({ onClose, title, className }: {
  onClose: () => void;
  /** The tab's title: the button's tooltip reads "Close <title>". */
  title: string;
  className?: string;
}) {
  return (
    <button
      type="button"
      tabIndex={-1}
      aria-hidden
      title={`Close ${title}`}
      onClick={onClose}
      className={cn(buttonVariants({ variant: 'ghost', size: 'icon-xs' }), 'shrink-0', className)}
    >
      <X aria-hidden />
    </button>
  );
}
