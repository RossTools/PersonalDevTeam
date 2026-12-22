// Settings → All connections (PDT-228): every connection from every plugin in one searchable list (and GitHub's
// login). A row opens its plugin's page, where connections are added and edited.
import { useState } from 'react';
import { Badge, Button, EmptyState, List, ListRow, Page, SearchInput, Skeleton } from '@ui';
import { useConnections } from '../connections/queries';
import { connectionDetails } from '../connections/ConnectionRow';
import { useConnectionKinds } from '../connections/kinds';
import { pluginOf } from './model';
import { useForgeLogin, usePlugins } from './queries';
import { LoadError } from '../common/QueryStatus';

interface Line {
  id: string;
  name: string;
  plugin: string | null;
  pluginLabel: string;
  details: string;
  failing: boolean;
}

export function AllConnectionsPage({ onOpen, onPlugins }: { onOpen: (pluginId: string) => void; onPlugins: () => void }) {
  const plugins = usePlugins();
  const { kindOf } = useConnectionKinds();
  const connections = useConnections();
  const github = useForgeLogin('github');
  const [q, setQ] = useState('');
  const ps = plugins.data ?? [];
  const lines: Line[] = [
    ...(github.data?.accounts ?? []).map((a) => ({
      id: `github-login:${a.host}`, name: `GitHub login (${a.host})`, plugin: 'github', pluginLabel: 'GitHub', details: a.login, failing: a.rejectedAt != null,
    })),
    ...(connections.data ?? []).map((c) => {
      const p = pluginOf(ps, c);
      return { id: c.id, name: c.name, plugin: p?.id ?? null, pluginLabel: p?.label ?? c.kind, details: connectionDetails(c, kindOf(c.kind)), failing: c.lastError !== null };
    }),
  ];
  const needle = q.trim().toLowerCase();
  const shown = needle ? lines.filter((l) => `${l.name} ${l.pluginLabel} ${l.details}`.toLowerCase().includes(needle)) : lines;
  return (
    <Page crumb="Settings" title="All connections" className="max-w-5xl" description="Every connection, from every plugin. Add and edit them on their plugin’s page. Their secrets stay in this machine’s keychain.">
      <LoadError what="Connections" error={connections.error} />
      <LoadError what="Plugins" error={plugins.error} />
      {(connections.isLoading || plugins.isLoading) && <Skeleton label="Loading connections" className="h-24" />}
      {connections.data && plugins.data && lines.length === 0 && (
        <EmptyState action={<Button size="sm" variant="secondary" onClick={onPlugins}>Open Plugins</Button>}>
          No connections yet. Add them on a plugin’s page.
        </EmptyState>
      )}
      {connections.data && plugins.data && lines.length > 0 && (
        <div className="flex flex-col gap-3">
          <SearchInput label="Search connections" value={q} onChange={setQ} />
          {shown.length === 0 ? (
            <EmptyState size="inline">No connections match.</EmptyState>
          ) : (
            <List
              aria-label="Connections"
              // A connection of a kind no plugin declares has no page to open.
              onAction={(id) => { const plugin = shown.find((l) => l.id === id)?.plugin; if (plugin) onOpen(plugin); }}
              className="rounded-lg border border-border bg-card p-1"
            >
              {shown.map((l) => (
                <ListRow
                  key={l.id}
                  id={l.id}
                  textValue={l.name}
                  title={<span className="font-medium">{l.name}</span>}
                  secondary={l.details ? `${l.pluginLabel} · ${l.details}` : l.pluginLabel}
                  trailing={l.failing ? <Badge tone="failed">Failing</Badge> : <Badge tone="running">OK</Badge>}
                />
              ))}
            </List>
          )}
        </div>
      )}
    </Page>
  );
}
