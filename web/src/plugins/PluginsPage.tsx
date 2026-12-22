// Settings → Plugins (PDT-228): the catalog of what this PDT works with. Search, All · On · Needs attention, and cards
// or a list (remembered on this device; a phone always lists), grouped under category headings (PDT-695: no category
// chips, which repeated the headings). Both are a `List` (PDT-952): a card or row opens the plugin's page;
// its switch turns it on or off. A turned-off plugin adds nothing (no connection kinds, workflow steps, PM tools or
// checks); its connections, project settings and workflows are kept for when it is on again.
import { useState } from 'react';
import { LayoutGrid, List as ListIcon } from 'lucide-react';
import { Alert, EmptyState, List, ListRow, Page, SearchInput, SectionLabel, SegmentedControl, Skeleton, useStoredState } from '@ui';
import { cn } from '@ui/lib/utils';
import {
  CATEGORY_LABEL, NO_FILTER, filterPlugins, groupPlugins, LAYOUT_KEY, needsAttention,
  type Plugin, type PluginFilter, type PluginLayout, type PluginTab,
} from './model';
import { PluginIcon, PluginStatusBadge, PluginSwitch, usePluginSwitch } from './parts';
import { usePlugins } from './queries';
import { LoadError } from '../common/QueryStatus';

/** A plugin as a card (the grid) or a row (the list). The row opens its page; the switch only switches. */
function item(p: Plugin, card: boolean, pending: boolean, onToggle: (on: boolean) => void) {
  const status = <PluginStatusBadge p={p} />;
  const toggle = <PluginSwitch p={p} pending={pending} onChange={onToggle} />;
  if (card) {
    return (
      <ListRow
        key={p.id}
        id={p.id}
        textValue={p.label}
        leading={<PluginIcon p={p} />}
        title={<span className="font-semibold">{p.label}</span>}
        trailing={toggle}
        details={
          <>
            <span>{p.description || 'This PDT was built without it.'}</span>
            {status && <span className="mt-1.5">{status}</span>}
          </>
        }
        className={cn(
          'min-h-32 content-start gap-y-2 rounded-lg border border-border bg-card p-3.5 data-hovered:border-primary data-hovered:bg-card',
          !p.built && 'border-dashed bg-transparent data-hovered:bg-transparent',
        )}
      />
    );
  }
  return (
    <ListRow
      key={p.id}
      id={p.id}
      textValue={p.label}
      leading={<PluginIcon p={p} size="sm" />}
      title={<span className="font-semibold">{p.label}</span>}
      secondary={p.description || undefined}
      trailing={<>{status}{toggle}</>}
      className="py-1.5"
    />
  );
}

export interface PluginsPageProps {
  /** Opens a plugin's page. */
  onOpen: (id: string) => void;
  /** A phone: always list rows. */
  phone?: boolean;
}

export function PluginsPage({ onOpen, phone = false }: PluginsPageProps) {
  const list = usePlugins();
  const all = list.data ?? [];
  const sw = usePluginSwitch(all);
  const [filter, setFilter] = useState<PluginFilter>(NO_FILTER);
  const [layout, pickLayout] = useStoredState<PluginLayout>(LAYOUT_KEY, (v) => (v === 'list' ? v : undefined), 'cards');
  const shown = filterPlugins(all, filter);
  const attention = all.filter(needsAttention).length;
  const set = (f: Partial<PluginFilter>) => setFilter((x) => ({ ...x, ...f }));
  const asList = phone || layout === 'list';
  return (
    <Page
      crumb="Settings"
      title="Plugins"
      className="max-w-5xl"
      description="What this PDT works with. Turn one on and it adds its connections, workflow steps, templates and PM tools. Turning one off keeps its settings, connections and workflows for later."
    >
      <LoadError what="Plugins" error={list.error} />
      {list.isLoading && <Skeleton label="Loading plugins" className="h-24" />}
      {list.data && (
        <div className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center gap-2">
            <SearchInput label="Search plugins" className="min-w-48 flex-1" value={filter.q} onChange={(q) => set({ q })} />
            <SegmentedControl<PluginTab>
              aria-label="Show"
              value={filter.tab}
              onChange={(tab) => set({ tab })}
              options={[
                { value: 'all', label: 'All' },
                { value: 'on', label: 'On' },
                { value: 'attention', label: attention ? `Needs attention · ${attention}` : 'Needs attention' },
              ]}
            />
            {!phone && (
              <SegmentedControl<PluginLayout>
                aria-label="Layout"
                value={layout}
                onChange={pickLayout}
                options={[
                  { value: 'cards', label: '', icon: <LayoutGrid className="size-4" />, 'aria-label': 'Cards' },
                  { value: 'list', label: '', icon: <ListIcon className="size-4" />, 'aria-label': 'List' },
                ]}
              />
            )}
          </div>
          {shown.length === 0 && <EmptyState size="inline">No plugins match.</EmptyState>}
          {groupPlugins(shown).map(([c, ps]) => (
            <section key={c} aria-label={CATEGORY_LABEL[c]} className="flex flex-col gap-2">
              <SectionLabel className="mt-2">{CATEGORY_LABEL[c]}</SectionLabel>
              <List
                aria-label={CATEGORY_LABEL[c]}
                layout={asList ? 'stack' : 'grid'}
                onAction={onOpen}
                className={asList ? 'rounded-lg border border-border bg-card p-1' : 'grid-cols-[repeat(auto-fill,minmax(14rem,1fr))]'}
              >
                {ps.map((p) => item(p, !asList, sw.pending, (on) => sw.toggle(p, on)))}
              </List>
            </section>
          ))}
          <p className="mt-4 rounded-lg border border-dashed border-border px-3.5 py-3 text-xs text-muted-foreground">
            Later: an <b>Available</b> section for plugins installed from outside PDT. Every plugin is built in for now.
          </p>
        </div>
      )}
      {sw.error && <Alert tone="error">{sw.error.message}</Alert>}
      {sw.dialog}
    </Page>
  );
}
