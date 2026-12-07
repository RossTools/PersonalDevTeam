// The Tickets screen's phone parts (PDT-118): the toolbar under the top bar (Backlog | Board, ⌕ search, ⚲ filters,
// then a line saying what the backlog shows) and the filters' bottom sheet with Save filter.
import { useEffect, useRef, useState } from 'react';
import { ChevronRight, Filter, Search } from 'lucide-react';
import { Badge, Button, FilterBar, IconButton, SegmentedControl, Sheet } from '@ui';
import { filterCount, stagesText, type BacklogFilters } from './model';
import { plural } from '../common/text';
import { FilterFields } from './FilterFields';
import { BoardViewMenu } from './BoardViewMenu';
import { SaveFilterDialog } from './TicketsList';
import type { BacklogState, TicketsMode } from './useBacklog';

/** What the backlog shows, in a line: "Draft, Ready · 6 tickets", "All open · 1 more filter · 2 tickets". */
function summary(f: BacklogFilters, total: number | undefined): string {
  // Every filter but the stages.
  const others = filterCount(f, true);
  return [
    stagesText(f.stages),
    others > 0 && `${plural(others, 'more filter')}`,
    total !== undefined && plural(total, 'ticket'),
  ].filter(Boolean).join(' · ');
}

/**
 * The filters in a bottom sheet: stage, priority, label, blocked, overlap, closed, grouping, sorting. The Board's
 * columns are the stages, so it has only priority, label, blocked and overlap.
 */
function FilterSheet({ backlog, labels, open, onOpenChange }: {
  backlog: BacklogState;
  /** Every label in the scope. */
  labels: string[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const board = backlog.mode === 'board';
  const [saving, setSaving] = useState(false);
  return (
    <>
      <Sheet
        side="bottom"
        title="Filters"
        open={open}
        onOpenChange={onOpenChange}
        className="max-h-[85dvh]"
        footer={
          <>
            <Button onClick={backlog.resetFilters} disabled={filterCount(backlog.filters, board) === 0}>Clear</Button>
            <Button onClick={() => { onOpenChange(false); setSaving(true); }}>Save filter…</Button>
            <Button variant="primary" onClick={() => onOpenChange(false)}>Done</Button>
          </>
        }
      >
        <FilterFields backlog={backlog} labels={labels} />
      </Sheet>
      {saving && <SaveFilterDialog onSave={backlog.saveFilter} onClose={() => setSaving(false)} />}
    </>
  );
}

/**
 * Under the top bar: Backlog | Board, (board) its View menu, then ⌕ to show the search box and ⚲ for the filters,
 * with a count; on the backlog, below them a line saying what it shows, which opens the filters too.
 */
export function PhoneToolbar({ backlog, labels, total }: {
  backlog: BacklogState;
  labels: string[];
  /** Tickets matching the filters, once loaded. */
  total?: number | undefined;
}) {
  const { mode, filters } = backlog;
  const [searching, setSearching] = useState(false);
  const [filtering, setFiltering] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const showSearch = searching || filters.q !== '';
  useEffect(() => {
    if (searching) search.current?.focus();
  }, [searching]);
  const n = filterCount(filters, mode === 'board');
  return (
    <div className="shrink-0 border-b border-border">
      <div className="flex items-center gap-1 px-3 py-1.5">
        <SegmentedControl<TicketsMode>
          aria-label="Tickets view"
          size="sm"
          options={[{ value: 'backlog', label: 'Backlog' }, { value: 'board', label: 'Board' }]}
          value={mode}
          onChange={backlog.setMode}
        />
        <span className="flex-1" />
        {mode === 'board' && backlog.projectId && <BoardViewMenu projectId={backlog.projectId} compact />}
        <IconButton
          label="Search tickets"
          noTooltip
          pressed={showSearch}
          onClick={() => {
            if (showSearch) { backlog.setFilters({ q: '' }); setSearching(false); } else setSearching(true);
          }}
        >
          <Search aria-hidden />
        </IconButton>
        <Button
          variant={n > 0 ? 'secondary' : 'ghost'}
          aria-label={n > 0 ? `Filters (${n})` : 'Filters'}
          aria-haspopup="dialog"
          onClick={() => setFiltering(true)}
        >
          <Filter aria-hidden />
          {n > 0 && <Badge aria-hidden size="sm" count={n} />}
        </Button>
      </div>
      {mode === 'backlog' && (
        <div className="px-1.5 pb-1">
          <Button
            variant="ghost"
            size="sm"
            aria-haspopup="dialog"
            aria-label={`Showing ${summary(filters, total)}. Edit filters`}
            onClick={() => setFiltering(true)}
            className="w-full justify-between font-normal text-muted-foreground"
          >
            <span className="min-w-0 truncate">{summary(filters, total)}</span>
            <span className="flex shrink-0 items-center text-foreground">Edit <ChevronRight aria-hidden /></span>
          </Button>
        </div>
      )}
      {showSearch && (
        <FilterBar
          search={filters.q}
          onSearchChange={(q) => backlog.setFilters({ q })}
          searchLabel="Search tickets"
          searchRef={search}
          slashToFocus={false}
          className="pt-0"
        />
      )}
      <FilterSheet backlog={backlog} labels={labels} open={filtering} onOpenChange={setFiltering} />
    </div>
  );
}
