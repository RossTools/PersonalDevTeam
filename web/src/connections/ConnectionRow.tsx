// One connection on its plugin's page (PDT-228): its name and details, Edit and Delete, why it is failing, and an MCP
// server's tools. Secrets stay in the OS keychain.
import { useRef } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Trash2 } from 'lucide-react';
import { Alert, Badge, Button, RelativeTime, SectionItem, errorMessage } from '@ui';
import { api } from '../api/client';
import type { Connection } from '../api/gen/Connection';
import { hookUrl, summaryText, useConnectionKinds, type ConnectionKind } from './kinds';
import { POLL } from '../common/poll';
import { connectionToolsKey, useConnectionStatus } from './queries';

/** An MCP server's tools: how many (their names on hover), or why listing them failed; List again asks it now. */
function McpToolsLine({ c }: { c: Connection }) {
  const qc = useQueryClient();
  const key = connectionToolsKey(c.id);
  const tools = useQuery({ queryKey: key, queryFn: () => api.connectionTools(c.id), refetchInterval: POLL.slow });
  const relist = useMutation({ mutationFn: () => api.refreshConnectionTools(c.id), onSuccess: (t) => qc.setQueryData(key, t) });
  const t = tools.data;
  return (
    <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground">
      {!t && <span>{tools.isLoading ? 'Loading tools…' : 'Tools not listed yet.'}</span>}
      {t && t.listedAt !== null && (
        <span title={t.tools.map((x) => x.name).join(', ')}>{t.tools.length === 1 ? '1 tool' : `${t.tools.length} tools`}: {t.tools.slice(0, 6).map((x) => x.name).join(', ')}{t.tools.length > 6 ? ', …' : ''}</span>
      )}
      {t?.error && <span className="text-destructive">{t.error}</span>}
      <Button size="sm" variant="ghost" pending={relist.isPending} onClick={() => relist.mutate()}>List again</Button>
    </div>
  );
}

/** How a connection is doing beyond OK or Failing, as its plugin tells it (a bot's DMs with the PM). */
function StatusLine({ c }: { c: Connection }) {
  const status = useConnectionStatus(c.id);
  const s = status.data;
  if (status.isError) return <p role="status" className="text-meta text-muted-foreground">Status could not be loaded: {errorMessage(status.error)}</p>;
  if (!s) return null;
  const tone = s.tone === 'failed' ? 'text-destructive' : s.tone === 'ok' ? 'text-foreground' : undefined;
  return (
    <p role="status" className="text-meta text-muted-foreground">
      {s.label}: <span className={tone}>{s.state}</span>
      {s.error && <span className={s.tone === 'failed' ? 'text-destructive' : undefined}>: {s.error}</span>}
    </p>
  );
}

/** What a connection is, in a line: a webhook's address, its kind's summary (a channel, a server), or its URL. */
export function connectionDetails(c: Connection, kind: ConnectionKind | undefined): string {
  if (c.kind === 'webhook') return hookUrl(c.name);
  return (kind?.summary ? summaryText(kind.summary, c.config) : null) ?? c.url;
}

export function ConnectionRow({ c, onEdit, onDelete }: { c: Connection; onEdit: () => void; onDelete: (row: Element | null) => void }) {
  const row = useRef<HTMLLIElement>(null);
  const { kindOf } = useConnectionKinds();
  const k = kindOf(c.kind);
  const details = connectionDetails(c, k);
  return (
    <SectionItem
      ref={row}
      title={c.name}
      badges={<>
        {c.lastError ? <Badge tone="failed">Failing</Badge> : <Badge tone="running">OK</Badge>}
        {!c.hasSecret && c.kind !== 'http' && !k?.secretOptional && <Badge tone="waiting">No secret</Badge>}
        {k?.pmActs && c.config.pmActs === true && <Badge>PM acts without asking</Badge>}
      </>}
      actions={<>
        <Button size="sm" variant="secondary" onClick={onEdit}>Edit</Button>
        <Button size="sm" variant="secondary" aria-label={`Delete ${c.name}…`} onClick={() => onDelete(row.current)}><Trash2 aria-hidden /> Delete…</Button>
      </>}
      notice={c.lastError && (
        <Alert tone="error">
          Failing{c.lastErrorAt !== null && <> since <RelativeTime time={c.lastErrorAt} /></>}: {c.lastError}
        </Alert>
      )}
      meta={details ? (c.kind === 'webhook' ? <code className="min-w-0 truncate">{details}</code> : <span className="min-w-0 truncate">{details}</span>) : undefined}
    >
      {c.kind === 'mcp' && <McpToolsLine c={c} />}
      {k?.status && <StatusLine c={c} />}
    </SectionItem>
  );
}
