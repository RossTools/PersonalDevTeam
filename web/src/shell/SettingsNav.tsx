import { useEffect, useState, type ReactNode } from 'react';
import { ChevronRight, Plus, Search } from 'lucide-react';
import { Badge, Disclosure, EmptyState, IconButton, Input, List, ListHeading, ListRow } from '@ui';
import type { Project } from '../api/gen/Project';
import { ProjectKey } from '../common/BranchChip';
import { HOST_PAGES, HOST_SECTIONS, projectSections, sectionMatches, shownSection, type SectionInfo } from '../common/settingsSections';
import { sectionSlug, type SettingsPage } from './route';
import { useHostSettings } from '../host/queries';
import { usePlugins } from '../plugins/queries';

const HOST = 'host';

export interface SettingsNavProps {
  projects: Project[];
  /** The page on show (`index` is This host's first section on a desktop). */
  page: SettingsPage;
  /** A phone: no row is marked current on the list screen. */
  phone: boolean;
  onGo: (page: SettingsPage) => void;
  onAddProject: () => void;
}

/**
 * The Settings sidebar (PDT-231): a search box, then This host's sections, the host's other pages, and each project's
 * sections, in groups that open and close. Search filters by section names and the settings on them, opening every
 * group with a match.
 */
export function SettingsNav({ projects, page, phone, onGo, onAddProject }: SettingsNavProps) {
  const [query, setQuery] = useState('');
  const searching = query.trim() !== '';
  // Settings → Network saved but not applied yet: a "restart" badge until PDT restarts.
  const host = useHostSettings();
  const restart = host.data?.network?.restartNeeded ?? false;
  // The plugins' names find the Plugins pages.
  const plugins = usePlugins({ enabled: searching }).data ?? [];
  const more = (s: { label: string }) => (s.label === 'Plugins' ? plugins.map((p) => p.label) : []);
  const currentGroup = page.kind === 'project' ? page.key : page.kind === 'host' || page.kind === 'index' ? HOST : null;
  const [open, setOpen] = useState<Set<string>>(() => new Set(currentGroup ? [currentGroup] : []));
  // The group of the screen on show opens (a link, the palette, Back).
  useEffect(() => {
    if (currentGroup) setOpen((o) => (o.has(currentGroup) ? o : new Set([...o, currentGroup])));
  }, [currentGroup]);
  const toggle = (g: string) => setOpen((o) => {
    const next = new Set(o);
    if (!next.delete(g)) next.add(g);
    return next;
  });
  const isOpen = (g: string) => searching || open.has(g);
  // The section marked current: on a desktop a page's own path shows its first section.
  const currentSlug = (sections: readonly SectionInfo[], slug: string | null) => {
    if (phone && slug === null) return null;
    const s = shownSection(sections, slug);
    return s ? sectionSlug(s.label) : null;
  };
  const hostSlug = page.kind === 'host' || (page.kind === 'index' && !phone) ? currentSlug(HOST_SECTIONS, page.kind === 'host' ? page.section : null) : null;
  const hostShown = HOST_SECTIONS.filter((s) => sectionMatches(s, query));
  const pagesShown = HOST_PAGES.filter((p) => sectionMatches(p, query, more(p)));
  const projectsShown = projects
    .map((p) => {
      const all = projectSections(p.kind);
      // The project's own name finds all its sections.
      const named = sectionMatches({ label: p.name, terms: [p.key] }, query);
      return { p, all, shown: named ? all : all.filter((s) => sectionMatches(s, query, more(s))) };
    })
    .filter((x) => !searching || x.shown.length > 0);
  const nothing = searching && hostShown.length === 0 && pagesShown.length === 0 && projectsShown.length === 0;
  return (
    <nav aria-label="Settings sections" className="flex flex-col gap-0.5 px-2 py-1">
      <div className="relative mb-1 px-1">
        <Search aria-hidden className="pointer-events-none absolute top-1/2 left-3 size-3.5 -translate-y-1/2 text-muted-foreground" />
        <Input
          aria-label="Search settings"
          type="search"
          placeholder="Search settings"
          className="w-full pl-7"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => { if (e.key === 'Escape') setQuery(''); }}
        />
      </div>
      {nothing && <EmptyState size="inline" className="px-3 py-2">No settings match “{query.trim()}”.</EmptyState>}
      {hostShown.length > 0 && (
        <Group label="This host" expanded={isOpen(HOST)} onToggle={() => toggle(HOST)}>
          {hostShown.map((s) => {
            const slug = sectionSlug(s.label);
            return (
              <Item key={slug} id={slug} label={s.label} chevron={phone} current={hostSlug === slug} onPress={() => onGo({ kind: 'host', section: slug })}
                badge={slug === 'network' && restart ? <Badge tone="waiting">restart</Badge> : null} />
            );
          })}
        </Group>
      )}
      {pagesShown.length > 0 && (
        <List aria-label="Host pages">
          {pagesShown.map((p) => (
            <Item key={p.id} id={p.id} label={p.label} top chevron={phone} current={page.kind === p.id} onPress={() => onGo(pageFor(p.id))} />
          ))}
        </List>
      )}
      <ListHeading
        as="h3"
        className="px-2"
        trailing={
          <IconButton label="Add project" size="xs" noTooltip onClick={onAddProject}>
            <Plus aria-hidden />
          </IconButton>
        }
      >
        Projects
      </ListHeading>
      {projectsShown.map(({ p, all, shown }) => {
        const here = page.kind === 'project' && page.key === p.key;
        const slug = here ? currentSlug(all, page.section) : null;
        return (
          <Group key={p.id} label={p.name} trailing={<ProjectKey projectKey={p.key} />} expanded={isOpen(p.key)} onToggle={() => toggle(p.key)}>
            {shown.map((s) => {
              const ss = sectionSlug(s.label);
              return (
                <Item key={ss} id={ss} label={s.label} chevron={phone} current={slug === ss} onPress={() => onGo({ kind: 'project', key: p.key, section: ss })} />
              );
            })}
          </Group>
        );
      })}
      {phone && (
        <List aria-label="Add a project">
          <Item id="add-project" label="Add project" top leading={<Plus aria-hidden className="size-4 text-muted-foreground" />} onPress={onAddProject} />
        </List>
      )}
    </nav>
  );
}

function pageFor(id: (typeof HOST_PAGES)[number]['id']): SettingsPage {
  return id === 'plugins' ? { kind: 'plugins', id: null } : { kind: id };
}

function Group({ label, trailing, expanded, onToggle, children }: {
  label: string;
  trailing?: ReactNode;
  expanded: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  return (
    <Disclosure
      variant="row"
      title={label}
      trailing={trailing}
      open={expanded}
      onOpenChange={onToggle}
      aria-label={label}
      triggerClassName="font-semibold hover:bg-accent"
      panelClassName="pt-0.5"
    >
      <List aria-label={label}>{children}</List>
    </Disclosure>
  );
}

function Item({ id, label, current = false, top = false, chevron = false, leading, badge, onPress }: {
  id: string;
  label: string;
  current?: boolean;
  /** A phone: the row opens a screen of its own, like the rows of a page's list of sections. */
  chevron?: boolean;
  /** A page of its own at the top level, not a group's section. */
  top?: boolean;
  leading?: ReactNode;
  badge?: ReactNode;
  onPress: () => void;
}) {
  const trailing = chevron ? (
    <>
      {badge}
      <ChevronRight aria-hidden className="size-4 text-muted-foreground" />
    </>
  ) : badge;
  return (
    <ListRow
      id={id}
      title={label}
      // "Network restart": the badge is part of the row's name.
      textValue={badge ? `${label} restart` : label}
      leading={leading}
      trailing={trailing ?? undefined}
      current={current}
      onAction={onPress}
      className={top ? 'font-semibold' : 'pl-7'}
    />
  );
}
