import { useLayoutEffect, useRef, useState } from 'react';
import { Chip } from '@ui/Chip';
import { cn } from '@ui/lib/utils';

/**
 * A ticket's labels as chips, for headers, rows and cards. `fit` (a one-line header) shows as many whole chips as fit
 * and then `+N`, naming the rest on hover, instead of letting a chip shrink to a letter.
 */
export function LabelChips({ labels, className, fit = false }: { labels: string[]; className?: string; fit?: boolean }) {
  if (labels.length === 0) return null;
  if (fit) return <FittedLabelChips labels={labels} className={className} />;
  return (
    <span className={cn('flex min-w-0 items-center gap-1', className)}>
      {labels.map((l) => <Chip key={l}>{l}</Chip>)}
    </span>
  );
}

function FittedLabelChips({ labels, className }: { labels: string[]; className?: string }) {
  const row = useRef<HTMLSpanElement>(null);
  const [shown, setShown] = useState(labels.length);
  const key = labels.join('\n');
  useLayoutEffect(() => {
    const el = row.current;
    if (!el) return;
    // The chips wrap inside a one-chip-high box, so one that doesn't fit drops out of sight whole; the ones still on
    // the first line and inside the box count as shown.
    const measure = () => {
      const chips = Array.from(el.children) as HTMLElement[];
      const top = chips[0]?.offsetTop ?? 0;
      const fits = chips.findIndex((c) => c.offsetTop !== top || c.offsetLeft + c.offsetWidth > el.clientWidth + 0.5);
      setShown(fits === -1 ? chips.length : fits);
    };
    measure();
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    ro?.observe(el);
    return () => ro?.disconnect();
  }, [key]);
  const rest = labels.slice(shown);
  return (
    <span className={cn('flex min-w-0 items-center gap-1', className)}>
      <span ref={row} className="relative flex h-5 min-w-0 flex-wrap items-center gap-x-1 overflow-hidden">
        {labels.map((l, i) => <Chip key={l} className={cn('max-w-none', i >= shown && 'invisible')}>{l}</Chip>)}
      </span>
      {rest.length > 0 && <Chip title={rest.join(', ')} aria-label={`${rest.length} more labels: ${rest.join(', ')}`}>+{rest.length}</Chip>}
    </span>
  );
}
