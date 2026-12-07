import type { Ref } from 'react';
import { Plus } from 'lucide-react';
import { cn } from '@ui/lib/utils';
import { IconButton } from '@ui';

/**
 * A phone list's New as a floating ＋ above the bottom right corner (Tickets, Notes, Documents), named for what it makes
 * ("New note"). Absolutely placed: the screen keeps it in a positioned box that doesn't scroll with the list.
 */
export function NewFab({ label, onClick, disabled, ref }: { label: string; onClick: () => void; disabled?: boolean; ref?: Ref<HTMLButtonElement> }) {
  return (
    <IconButton
      ref={ref}
      label={label}
      variant="primary"
      noTooltip
      disabled={disabled}
      onClick={onClick}
      className={cn(
        'absolute right-4 bottom-[calc(1rem+env(safe-area-inset-bottom))] size-14 rounded-full shadow-popover',
        'pointer-coarse:size-14 [&_svg]:size-6',
      )}
    >
      <Plus aria-hidden />
    </IconButton>
  );
}
