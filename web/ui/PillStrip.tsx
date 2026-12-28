import { useEffect, useRef, type ReactNode, type Ref } from 'react';
import type { Key } from 'react-aria-components';
import { cn } from '@ui/lib/utils';
import { ToggleGroup, ToggleGroupItem } from '@ui/primitives/toggle-group';
import { Badge } from './Badge';

export interface PillOption<V extends string = string> {
  value: V;
  label: ReactNode;
  /** A count after the label (a column's tickets); it joins the accessible name: "To do (2)". */
  count?: number;
  disabled?: boolean;
  /** Accessible name when `label` isn't text. */
  'aria-label'?: string;
}

export interface PillStripProps<V extends string = string> {
  options: PillOption<V>[];
  value: V;
  onChange: (value: V) => void;
  /** Names the group (e.g. "Board column"). */
  'aria-label': string;
  /** The scrolling strip (a swipe handler around it can tell its touches apart). */
  ref?: Ref<HTMLDivElement>;
  className?: string;
}

/**
 * A phone's pick-one row of pills (a board's columns, a gallery's categories), scrolling sideways when they don't fit.
 * Single selection with one Tab stop (arrow keys move between pills); the selected pill is kept in view. 24px, 44px on
 * touch screens. A few options that always fit are a `SegmentedControl`.
 */
export function PillStrip<V extends string = string>({ options, value, onChange, ref, className, ...aria }: PillStripProps<V>) {
  const strip = useRef<HTMLDivElement | null>(null);
  const setStrip = (el: HTMLDivElement | null) => {
    strip.current = el;
    if (typeof ref === 'function') ref(el);
    else if (ref) ref.current = el;
  };
  useEffect(() => {
    strip.current?.querySelector<HTMLElement>('[data-selected]')?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  }, [value]);
  return (
    <ToggleGroup
      ref={setStrip}
      aria-label={aria['aria-label']}
      variant="pill"
      size="sm"
      spacing={1.5}
      selectionMode="single"
      disallowEmptySelection
      selectedKeys={[value]}
      onSelectionChange={(keys: Set<Key>) => {
        const [k] = keys;
        if (k !== undefined && k !== value) onChange(String(k) as V);
      }}
      className={cn('w-auto max-w-full shrink-0 overflow-x-auto pb-0.5', className)}
    >
      {options.map((o) => {
        const name = o['aria-label'] ?? (typeof o.label === 'string' ? o.label : undefined);
        return (
          <ToggleGroupItem
            key={o.value}
            id={o.value}
            isDisabled={o.disabled}
            aria-label={name !== undefined && o.count !== undefined ? `${name} (${o.count})` : o['aria-label']}
            className="gap-1.5"
          >
            {o.label}
            {o.count !== undefined && <Badge count={o.count} max={999} size="sm" />}
          </ToggleGroupItem>
        );
      })}
    </ToggleGroup>
  );
}
