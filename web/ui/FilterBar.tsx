import type { ReactNode, RefObject } from 'react';
import { cn } from './lib/utils';
import { SearchInput } from './SearchInput';

export interface FilterBarProps {
  search: string;
  onSearchChange: (value: string) => void;
  /** Placeholder and accessible name of the search box. */
  searchLabel?: string;
  /** The search input, for the parent to focus it. */
  searchRef?: RefObject<HTMLInputElement | null>;
  /** `/` anywhere outside a text field focuses search (default true). */
  slashToFocus?: boolean;
  /** Filter chips (stage, priority, label menus) after the search box. */
  children?: ReactNode;
  /** Pinned to the end: group, sort, view options. */
  trailing?: ReactNode;
  className?: string;
}

/**
 * The filter row above a list: a `SearchInput` (`/` focuses it, Escape clears then leaves it), filter chips and a trailing
 * slot. Fixed height on desktop (h-10, the same as `BulkActionBar`, which replaces it in place); wraps on phones. The
 * search box keeps 12rem on desktop, so its placeholder and `/` hint aren't cut: the chips wrap first.
 */
export function FilterBar({
  search,
  onSearchChange,
  searchLabel = 'Search',
  searchRef,
  slashToFocus = true,
  children,
  trailing,
  className,
}: FilterBarProps) {
  return (
    <div
      role="search"
      data-slot="filter-bar"
      className={cn('flex min-h-10 flex-wrap items-center gap-x-2 gap-y-1.5 px-3 py-1.5', className)}
    >
      <SearchInput
        value={search}
        onChange={onSearchChange}
        label={searchLabel}
        inputRef={searchRef}
        slashToFocus={slashToFocus}
        landmark={false}
        className="w-full shrink-0 md:w-auto md:max-w-64 md:min-w-48 md:shrink md:grow md:basis-48"
      />
      {children != null && <div className="flex min-w-0 flex-wrap items-center gap-1.5">{children}</div>}
      {trailing != null && <div className="ml-auto flex shrink-0 items-center gap-1.5">{trailing}</div>}
    </div>
  );
}
