import { cn } from '@ui/lib/utils';

/**
 * The accent dot for something new: an unseen agent, an unread reply, a view with updates. `label` names it ("New
 * reply"; "unseen" by default); `decorative` hides it where its control already says so ("Inbox (new)").
 */
export function UnseenDot({ label = 'unseen', decorative = false, className }: {
  label?: string;
  decorative?: boolean;
  className?: string;
}) {
  return (
    <span
      role={decorative ? undefined : 'img'}
      aria-label={decorative ? undefined : label}
      aria-hidden={decorative || undefined}
      className={cn('inline-block size-2 shrink-0 rounded-full bg-primary', className)}
    />
  );
}
