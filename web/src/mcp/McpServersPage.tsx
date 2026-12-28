// Settings → MCP servers (PDT-322): MCP servers configured once in PDT, which every agent session gets (the PM,
// ticket and workflow agents, sessions the user starts), with secrets filled in from Settings → Secrets, an OAuth
// sign-in PDT holds for remote ones, and each tool allowed, asked or blocked. Servers are `mcp` connections, so
// workflows call the same ones.
import { useRef, useState } from 'react';
import { Trash2 } from 'lucide-react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { absoluteTime, Alert, Badge, Button, Checkbox, CheckboxPicks, Dialog, DialogActions, Disclosure, EmptyState, Field, Input, Page, Section, SectionItem, SectionList, SegmentedControl, Select, Switch, Textarea } from '@ui';
import { api } from '../api/client';
import type { AgentAccess } from '../api/gen/AgentAccess';
import type { McpProbe } from '../api/gen/McpProbe';
import type { McpServerView } from '../api/gen/McpServerView';
import type { OAuthSettings } from '../api/gen/OAuthSettings';
import type { ToolMode } from '../api/gen/ToolMode';
import { isWebUrl } from '../common/webUrl';
import { capitalize, plural } from '../common/text';
import { hostKeys } from '../host/queries';
import { QueryStatus } from '../common/QueryStatus';
import { useConfirmDelete } from '../common/useConfirmDelete';
import { useScopeOptions } from '../common/useScopeOptions';
import { connectionsKey } from '../connections/queries';
import { useSecrets } from '../secrets/queries';
import { mcpServersKey } from './queries';


const MODES: { value: ToolMode; label: string }[] = [
  { value: 'allow', label: 'Allow' },
  { value: 'ask', label: 'Ask' },
  { value: 'block', label: 'Block' },
];

const DEFAULT_ACCESS: AgentAccess = {
  enabled: true, pm: true, tickets: true, personas: [], user: true, projects: [], offIn: [], tools: { default: 'ask', overrides: {} },
};

/** One header or environment row: text, or a PDT secret by name. */
export interface Pair { key: string; secret: boolean; value: string }

export function pairsOf(v: unknown): Pair[] {
  if (!v || typeof v !== 'object') return [];
  return Object.entries(v as Record<string, unknown>).map(([key, x]) => {
    if (x && typeof x === 'object' && typeof (x as { $secret?: unknown }).$secret === 'string') return { key, secret: true, value: (x as { $secret: string }).$secret };
    const s = typeof x === 'string' ? x : '';
    return s.startsWith('secret:') ? { key, secret: true, value: s.slice(7) } : { key, secret: false, value: s };
  });
}

export function pairsValue(pairs: Pair[]): Record<string, unknown> {
  return Object.fromEntries(pairs.filter((p) => p.key.trim()).map((p) => [p.key.trim(), p.secret ? { $secret: p.value } : p.value]));
}

/** Name/value rows, each value text or one of PDT's secrets. */
function Pairs({ label, hint, pairs, secrets, onChange }: {
  label: string;
  hint: string;
  pairs: Pair[];
  secrets: string[];
  onChange: (p: Pair[]) => void;
}) {
  const set = (i: number, p: Partial<Pair>) => onChange(pairs.map((x, j) => (j === i ? { ...x, ...p } : x)));
  return (
    <Field label={label} hint={hint}>
      <div className="flex flex-col gap-1.5">
        {pairs.map((p, i) => (
          <div key={i} className="flex flex-wrap items-center gap-1.5">
            <Input aria-label={`${label} name`} className="w-40" value={p.key} onChange={(e) => set(i, { key: e.target.value })} />
            <SegmentedControl
              size="sm"
              aria-label={`${label} value kind`}
              options={[{ value: 'text', label: 'Text' }, { value: 'secret', label: 'Secret' }]}
              value={p.secret ? 'secret' : 'text'}
              onChange={(v) => set(i, { secret: v === 'secret', value: '' })}
            />
            {p.secret ? (
              <Select
                aria-label={`${label} secret`}
                placeholder="Pick a secret"
                options={secrets.map((s) => ({ value: s, label: s }))}
                value={p.value}
                onChange={(v) => set(i, { value: v })}
              />
            ) : (
              <Input aria-label={`${label} value`} className="min-w-0 flex-1" value={p.value} onChange={(e) => set(i, { value: e.target.value })} />
            )}
            <Button size="sm" variant="ghost" onClick={() => onChange(pairs.filter((_, j) => j !== i))}>Remove</Button>
          </div>
        ))}
        <div><Button size="sm" variant="secondary" onClick={() => onChange([...pairs, { key: '', secret: false, value: '' }])}>Add</Button></div>
      </div>
    </Field>
  );
}

/** `v` when it's a string, else ''. */
const stringOr = (v: unknown) => (typeof v === 'string' ? v : '');

/** Add a server, or edit one. */
function McpServerDialog({ server, onClose }: { server?: McpServerView; onClose: () => void }) {
  const qc = useQueryClient();
  const c = server?.connection;
  const config = c?.config ?? {};
  const secrets = useSecrets();
  const { projectOptions, personaOptions, projects, personas, ready } = useScopeOptions();
  const [name, setName] = useState(c?.name ?? '');
  const [transport, setTransport] = useState<string>(server?.transport ?? 'stdio');
  const [command, setCommand] = useState(stringOr(config.command));
  const [args, setArgs] = useState(Array.isArray(config.args) ? (config.args as string[]).join('\n') : '');
  const [cwd, setCwd] = useState(stringOr(config.cwd));
  const [env, setEnv] = useState<Pair[]>(pairsOf(config.env));
  const [url, setUrl] = useState(c?.url ?? '');
  const [headers, setHeaders] = useState<Pair[]>(pairsOf(config.headers));
  const oauth0 = (config.oauth && typeof config.oauth === 'object' ? config.oauth : null) as OAuthSettings | null;
  const [useOauth, setUseOauth] = useState(oauth0 !== null);
  const [clientId, setClientId] = useState(oauth0?.clientId ?? '');
  const [clientSecret, setClientSecret] = useState(oauth0?.clientSecret ?? '');
  const [scopes, setScopes] = useState(oauth0?.scopes ?? '');
  const [access, setAccess] = useState<AgentAccess>(() => oneProjectRule(server?.access ?? DEFAULT_ACCESS));
  // Kept apart from the lists: "Choose…" with every kind ticked, or "Only" before anything is picked, stays chosen.
  // Read from the access as saved, so a server whose two project lists left no project open opens as an empty Only
  // (which can't be saved), never as All projects.
  const [choices, setChoices] = useState<AccessChoices>(() => choicesOf(server?.access ?? DEFAULT_ACCESS));
  const remote = transport !== 'stdio';
  // Projects and personas deleted since it was saved drop out (once both lists have loaded): an Only left with
  // nothing picked asks for a pick rather than saving as every project.
  const ids = ready ? { projects: projects.map((p) => p.id), personas: personas.map((p) => p.id) } : null;
  const shown = ids ? knownAccess(access, ids.projects, ids.personas) : access;
  const removed = server && ids ? removedNote(server.access, ids.projects, ids.personas) : null;
  const save = useMutation({
    meta: { errorShown: true },
    mutationFn: () => {
      const own: Record<string, unknown> = remote
        ? { transport, headers: pairsValue(headers), oauth: useOauth ? { clientId: clientId.trim() || null, clientSecret: clientSecret || null, scopes: scopes.trim() || null } : null }
        : { transport, command: command.trim(), args: args.split('\n').map((a) => a.trim()).filter(Boolean), cwd: cwd.trim() || null, env: pairsValue(env) };
      const next = { ...config, ...own, agents: shown };
      const body = { name: name.trim(), kind: 'mcp', url: remote ? url.trim() : '', config: next };
      return c ? api.updateConnection(c.id, body) : api.createConnection(body);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: mcpServersKey });
      void qc.invalidateQueries({ queryKey: connectionsKey });
      onClose();
    },
  });
  const secretNames = (secrets.data ?? []).map((s) => s.name);
  const problem = accessProblem(shown, choices);
  const ok = name.trim() !== '' && !problem && (remote ? /^https?:\/\/\S+$/.test(url.trim()) : command.trim() !== '');
  const set = (p: Partial<AgentAccess>) => setAccess((a) => ({ ...a, ...p }));
  return (
    <Dialog
      onClose={onClose}
      dismissable={false}
      title={c ? `Edit ${c.name}` : 'Add MCP server'}
      description="Every agent session it is for gets it, beside PDT's own tools. Secrets are filled in only in each session's launch settings."
      footer={<DialogActions onCancel={onClose} action="Save" disabled={!ok} pending={save.isPending} onAction={() => save.mutate()} />}
    >
      <div className="flex flex-col gap-3">
        <Field label="Name" hint="Agents see it under a short form of this name (Slack: mcp__slack__search).">
          <Input aria-label="Name" value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field label="Runs as">
          <SegmentedControl
            aria-label="Runs as"
            options={[{ value: 'stdio', label: 'A program' }, { value: 'http', label: 'An address' }, { value: 'sse', label: 'HTTP+SSE' }]}
            value={transport}
            onChange={setTransport}
          />
        </Field>
        {!remote && (
          <>
            <Field label="Program" hint="Found on PATH, or a full path. Each agent session starts its own.">
              <Input aria-label="Program" placeholder="e.g. npx" value={command} onChange={(e) => setCommand(e.target.value)} />
            </Field>
            <Field label="Arguments" hint="One per line.">
              <Textarea aria-label="Arguments" rows={3} value={args} onChange={(e) => setArgs(e.target.value)} />
            </Field>
            <Pairs label="Environment" hint="Values are text, or one of your secrets." pairs={env} secrets={secretNames} onChange={setEnv} />
            <Field label="Working folder" hint="Optional. Codex starts the program there; other agents start it in the session's folder.">
              <Input aria-label="Working folder" value={cwd} onChange={(e) => setCwd(e.target.value)} />
            </Field>
          </>
        )}
        {remote && (
          <>
            <Field label="Address">
              <Input aria-label="Address" placeholder="https://mcp.slack.com/mcp" value={url} onChange={(e) => setUrl(e.target.value)} />
            </Field>
            <Pairs label="Headers" hint="Values are text, or one of your secrets (an API key)." pairs={headers} secrets={secretNames} onChange={setHeaders} />
            <Checkbox checked={useOauth} onChange={setUseOauth}>Signs in with OAuth (PDT signs in once and gives agents the token)</Checkbox>
            {useOauth && (
              <>
                <Field label="Client id" hint="Optional: PDT registers itself when the service allows it. Otherwise register an app with the service and enter its client id.">
                  <Input aria-label="Client id" value={clientId} onChange={(e) => setClientId(e.target.value)} />
                </Field>
                <Field label="Client secret" hint="Optional: the app's secret, kept in Settings → Secrets.">
                  <Select aria-label="Client secret" placeholder="None" options={[{ value: '', label: 'None' }, ...secretNames.map((s) => ({ value: s, label: s }))]} value={clientSecret} onChange={setClientSecret} />
                </Field>
                <Field label="Scopes" hint="Optional, space-separated: the service's own list when empty.">
                  <Input aria-label="Scopes" value={scopes} onChange={(e) => setScopes(e.target.value)} />
                </Field>
              </>
            )}
          </>
        )}
        {removed && <Alert tone="info">{removed}</Alert>}
        <Access access={shown} set={set} choices={choices} setChoices={setChoices} projectOptions={projectOptions} personaOptions={personaOptions} />
        {problem && <Alert tone="error">{problem}</Alert>}
        {save.error && <Alert tone="error">{save.error.message}</Alert>}
      </div>
    </Dialog>
  );
}

type Who = 'every' | 'workflows' | 'choose';
type Where = 'all' | 'only' | 'except';
type Personas = 'any' | 'only';
/** The Access section's choices; the lists they fill are in `AgentAccess`. */
interface AccessChoices { who: Who; where: Where; personas: Personas }

function whoOf(a: AgentAccess): Who {
  if (!a.enabled) return 'workflows';
  return a.pm && a.tickets && a.user ? 'every' : 'choose';
}

const whereOf = (a: AgentAccess): Where => (a.projects.length ? 'only' : a.offIn.length ? 'except' : 'all');

function choicesOf(a: AgentAccess): AccessChoices {
  return { who: whoOf(a), where: whereOf(a), personas: a.personas.length ? 'only' : 'any' };
}

/** One project rule: a server saved with both an "only" list and an "off in" list keeps the projects the first lets
 * in and the second doesn't turn off, as an "only" list (empty when it turns them all off: the dialog still opens it
 * as Only, so it asks for a project rather than widening to every one). */
export function oneProjectRule(a: AgentAccess): AgentAccess {
  if (!a.projects.length || !a.offIn.length) return a;
  return { ...a, projects: a.projects.filter((p) => !a.offIn.includes(p)), offIn: [] };
}

/** The access without the ids of projects and personas that no longer exist. */
export function knownAccess(a: AgentAccess, projects: string[], personas: string[]): AgentAccess {
  const known = (ids: string[], live: string[]) => ids.filter((id) => live.includes(id));
  return { ...a, projects: known(a.projects, projects), offIn: known(a.offIn, projects), personas: known(a.personas, personas) };
}

/** What `knownAccess` took out of a saved server's access, in a sentence; null when nothing. */
export function removedNote(a: AgentAccess, projects: string[], personas: string[]): string | null {
  const gone = (ids: string[], live: string[]) => new Set(ids.filter((id) => !live.includes(id))).size;
  const counts = [
    [gone([...a.projects, ...a.offIn], projects), 'deleted project'],
    [gone(a.personas, personas), 'deleted persona'],
  ] as const;
  const parts = counts.filter(([n]) => n > 0).map(([n, what]) => plural(n, what));
  return parts.length ? `${parts.join(' and ')} removed from its access.`.replace(/^./, (c) => c.toUpperCase()) : null;
}

/** What keeps the access from saving: an "Only" with nothing picked would mean everyone. */
export function accessProblem(a: AgentAccess, c: AccessChoices): string | null {
  if (!a.enabled) return null;
  if (c.who === 'choose' && !a.pm && !a.tickets && !a.user) return 'Tick at least one kind of agent, or choose Workflows only.';
  if (c.where === 'only' && !a.projects.length) return 'Pick at least one project, or choose All projects.';
  if (a.tickets && c.personas === 'only' && !a.personas.length) return 'Pick at least one persona, or choose Any persona.';
  return null;
}

/** The access settings in a line: who, where, and what its tools do ("Every agent · all projects · Ask"). */
export function accessSummary(a: AgentAccess, where?: Where): string {
  const who = whoOf(a) === 'every' ? 'Every agent' : whoOf(a) === 'workflows' ? 'Workflows only'
    : [a.pm && 'the PM', a.tickets && 'ticket agents', a.user && 'your sessions'].filter(Boolean).join(', ') || 'No agents';
  const projects = a.projects.length ? `only ${plural(a.projects.length, 'project')}`
    : where === 'only' ? 'no project picked'
    : a.offIn.length ? `all projects but ${plural(a.offIn.length, 'project')}` : 'all projects';
  const personas = a.personas.length ? [plural(a.personas.length, 'persona')] : [];
  const tools = MODES.find((m) => m.value === a.tools.default)?.label ?? a.tools.default;
  const parts = [capitalize(who), ...(a.enabled ? [projects, ...personas] : []), tools];
  return parts.join(' · ');
}

/** Who gets a server, which projects and personas, and its tools' default: one folded section, its summary showing. */
function Access({ access, set, choices, setChoices, projectOptions, personaOptions }: {
  access: AgentAccess;
  set: (p: Partial<AgentAccess>) => void;
  choices: AccessChoices;
  setChoices: (c: AccessChoices) => void;
  projectOptions: { id: string; name: string }[];
  personaOptions: { id: string; name: string }[];
}) {
  const { who, where, personas } = choices;
  const pickWho = (w: Who) => {
    setChoices({ ...choices, who: w });
    if (w === 'every') set({ enabled: true, pm: true, tickets: true, user: true });
    else set({ enabled: w === 'choose' });
  };
  // One project list, kept in `projects` (Only) or `offIn` (All except).
  const picked = where === 'only' ? access.projects : access.offIn;
  const pickWhere = (w: Where) => {
    setChoices({ ...choices, where: w });
    const keep = where === 'all' ? [] : picked;
    set(w === 'only' ? { projects: keep, offIn: [] } : w === 'except' ? { projects: [], offIn: keep } : { projects: [], offIn: [] });
  };
  const pickPersonas = (p: Personas) => {
    setChoices({ ...choices, personas: p });
    if (p === 'any') set({ personas: [] });
  };
  const nested = 'ml-3 border-l border-border pl-3';
  return (
    <Disclosure variant="card" title="Access" summary={accessSummary(access, where)} panelClassName="flex flex-col gap-3">
      <div className="flex flex-col gap-1.5">
        <Field label="Who gets it">
          <SegmentedControl
            options={[{ value: 'every', label: 'Every agent' }, { value: 'workflows', label: 'Workflows only' }, { value: 'choose', label: 'Choose…' }]}
            value={who}
            onChange={pickWho}
          />
        </Field>
        {who === 'choose' && (
          <div role="group" aria-label="Agents that get it" className={`flex flex-col gap-1 ${nested}`}>
            <Checkbox checked={access.pm} onChange={(v) => set({ pm: v })}>The PM</Checkbox>
            <Checkbox checked={access.tickets} onChange={(v) => set({ tickets: v })}>Ticket and workflow agents</Checkbox>
            <Checkbox checked={access.user} onChange={(v) => set({ user: v })}>Sessions you start</Checkbox>
          </div>
        )}
        {who === 'workflows' && <p className="text-xs text-muted-foreground">No agent session gets it; workflows call its tools.</p>}
      </div>
      {who !== 'workflows' && projectOptions.length > 0 && (
        <div className="flex flex-col gap-1.5">
          <Field label="Projects">
            <SegmentedControl
              options={[{ value: 'all', label: 'All projects' }, { value: 'only', label: 'Only' }, { value: 'except', label: 'All except' }]}
              value={where}
              onChange={pickWhere}
            />
          </Field>
          {where !== 'all' && (
            <CheckboxPicks
              className={nested}
              label={where === 'only' ? 'Only these projects' : 'Not these projects'}
              hint={where === 'only' ? 'Sessions in other projects don\'t get it. The PM works across projects and still does.' : 'Sessions in these projects don\'t get it.'}
              options={projectOptions}
              value={picked}
              onChange={(ids) => set(where === 'only' ? { projects: ids } : { offIn: ids })}
            />
          )}
        </div>
      )}
      {who !== 'workflows' && access.tickets && personaOptions.length > 0 && (
        <div className="flex flex-col gap-1.5">
          <Field label="Personas" hint="Which personas' ticket and workflow agents get it.">
            <SegmentedControl
              options={[{ value: 'any', label: 'Any persona' }, { value: 'only', label: 'Only' }]}
              value={personas}
              onChange={pickPersonas}
            />
          </Field>
          {personas === 'only' && (
            <CheckboxPicks className={nested} label="Only these personas" options={personaOptions} value={access.personas} onChange={(ids) => set({ personas: ids })} />
          )}
        </div>
      )}
      <Field label="Its tools" hint="Allow runs without asking, Ask uses the agent's own prompt, Block makes a tool unavailable where the agent can. Set single tools after Test.">
        <SegmentedControl aria-label="Its tools" options={MODES} value={access.tools.default} onChange={(d) => set({ tools: { ...access.tools, default: d } })} />
      </Field>
      <p className="text-xs text-muted-foreground">Locked-down sessions (triage, reviews of outside pull requests) never get it.</p>
    </Disclosure>
  );
}

/** What Test found: each tool with its mode, and the server's resources and prompts. */
function Probe({ server, probe }: { server: McpServerView; probe: McpProbe }) {
  const qc = useQueryClient();
  const policy = server.access.tools;
  const setMode = useMutation({
    meta: { errorShown: true },
    mutationFn: ({ tool, mode }: { tool: string; mode: ToolMode }) => {
      const overrides = { ...policy.overrides };
      if (mode === policy.default) delete overrides[tool];
      else overrides[tool] = mode;
      const agents = { ...server.access, tools: { ...policy, overrides } };
      return api.updateConnection(server.connection.id, { config: { ...server.connection.config, agents } });
    },
    onSuccess: () => void qc.invalidateQueries({ queryKey: mcpServersKey }),
  });
  if (probe.tools.error) return <Alert tone="error">{probe.tools.error}</Alert>;
  return (
    <div className="flex flex-col gap-2">
      {probe.tools.tools.length === 0 ? <EmptyState size="inline">It has no tools.</EmptyState> : (
        <ul aria-label={`${server.connection.name} tools`} className="flex flex-col gap-1">
          {probe.tools.tools.map((t) => (
            <li key={t.name} className="flex flex-wrap items-center gap-2 text-sm">
              <code className="font-medium">{t.name}</code>
              <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">{t.description}</span>
              <SegmentedControl
                size="sm"
                aria-label={`${t.name}: allow, ask or block`}
                options={MODES}
                value={policy.overrides[t.name] ?? policy.default}
                onChange={(mode) => setMode.mutate({ tool: t.name, mode })}
              />
            </li>
          ))}
        </ul>
      )}
      {probe.resources.length > 0 && <p className="text-xs text-muted-foreground">Resources: {probe.resources.map((r) => r.name).join(', ')}</p>}
      {probe.prompts.length > 0 && <p className="text-xs text-muted-foreground">Prompts: {probe.prompts.map((p) => p.name).join(', ')}</p>}
      {setMode.error && <Alert tone="error">{setMode.error.message}</Alert>}
    </div>
  );
}

/** Who gets a server, in a line. With `projects` (the ones that exist), an Only list's deleted projects don't count. */
export function audience(a: AgentAccess, projects?: string[]): string {
  if (!a.enabled) return 'Workflows only';
  const who = [a.pm && 'the PM', a.tickets && 'ticket agents', a.user && 'your sessions'].filter(Boolean);
  const only = projects ? a.projects.filter((p) => projects.includes(p)).length : a.projects.length;
  const where = !a.projects.length ? '' : only ? ` in ${plural(only, 'project')}` : ' in no project';
  return who.length ? `For ${who.join(', ')}${where}` : 'No agents';
}

/** Whether the browser may go to a sign-in address: only http(s), never `javascript:` or `data:` (it would run in
 * PDT's own page). PDT checks the service's addresses too; this holds if it ever misses one. */
export const signInUrlOk = isWebUrl;

function SignIn({ server }: { server: McpServerView }) {
  const qc = useQueryClient();
  const o = server.oauth;
  // The tab opens on the click (a tab opened after the request returns would be blocked as a popup), and goes to the
  // service once PDT says where.
  const signIn = useMutation({
    mutationFn: async (tab: Window | null) => {
      const start = await api.signInMcpServer(server.connection.id, window.location.origin);
      if (!signInUrlOk(start.url)) throw new Error("The service's sign-in address isn't a web address, so PDT won't open it.");
      return { tab, start };
    },
    onSuccess: ({ tab, start }) => {
      if (tab) {
        tab.opener = null;
        tab.location.href = start.url;
      } else window.location.assign(start.url);
    },
    onError: (_e, tab) => tab?.close(),
  });
  const signOut = useMutation({
    meta: { errorShown: true },
    mutationFn: () => api.signOutMcpServer(server.connection.id),
    onSuccess: () => void qc.invalidateQueries({ queryKey: mcpServersKey }),
  });
  if (!o) return null;
  const status = !o.signedIn ? <Badge tone="waiting">Not signed in</Badge>
    : o.problem ? <Badge tone="failed">Sign-in failed: {o.problem}</Badge>
    : <span className="text-xs text-muted-foreground">Signed in{o.account ? ` as ${o.account}` : ''}{o.expiresAt ? ` · renews ${absoluteTime(o.expiresAt)}` : ''}</span>;
  const error = signIn.error ?? signOut.error;
  return (
    <div className="flex flex-wrap items-center gap-2">
      {status}
      <Button size="sm" variant={o.signedIn && !o.problem ? 'secondary' : 'primary'} pending={signIn.isPending} onClick={() => signIn.mutate(window.open('about:blank', '_blank'))}>
        {o.signedIn ? 'Sign in again' : 'Sign in'}
      </Button>
      {o.signedIn && <Button size="sm" variant="ghost" pending={signOut.isPending} onClick={() => signOut.mutate()}>Sign out</Button>}
      {signIn.isSuccess && <span className="text-xs text-muted-foreground">Finish signing in in the new tab, then come back here.</span>}
      {error && <Alert tone="error">{error.message}</Alert>}
    </div>
  );
}

function Row({ server, projects, onEdit, onDelete }: { server: McpServerView; projects?: string[]; onEdit: () => void; onDelete: (row: Element | null) => void }) {
  const row = useRef<HTMLLIElement>(null);
  const [probe, setProbe] = useState<McpProbe | null>(null);
  const qc = useQueryClient();
  const test = useMutation({
    meta: { errorShown: true },
    mutationFn: () => api.testMcpServer(server.connection.id),
    onSuccess: (p) => { setProbe(p); void qc.invalidateQueries({ queryKey: mcpServersKey }); },
  });
  const kind = server.transport === 'stdio' ? 'Program' : server.transport === 'sse' ? 'HTTP+SSE' : 'Remote';
  return (
    <SectionItem
      ref={row}
      title={server.connection.name}
      badges={<><code className="text-xs text-muted-foreground">{server.agentName}</code><Badge>{kind}</Badge></>}
      actions={<>
        <Button size="sm" variant="secondary" pending={test.isPending} onClick={() => test.mutate()}>Test</Button>
        <Button size="sm" variant="secondary" onClick={onEdit}>Edit</Button>
        <Button size="sm" variant="secondary" aria-label={`Delete ${server.connection.name}…`} onClick={() => onDelete(row.current)}><Trash2 aria-hidden /> Delete…</Button>
      </>}
      notice={test.error && <Alert tone="error">{test.error.message}</Alert>}
      meta={<span>{audience(server.access, projects)}</span>}
    >
      <SignIn server={server} />
      {probe && <Probe server={server} probe={probe} />}
    </SectionItem>
  );
}

export function McpServersPage() {
  const qc = useQueryClient();
  const list = useQuery({ queryKey: mcpServersKey, queryFn: api.mcpServers });
  const scope = useScopeOptions();
  const projectIds = scope.ready ? scope.projects.map((p) => p.id) : undefined;
  const [editing, setEditing] = useState<{ server?: McpServerView } | null>(null);
  const addButton = useRef<HTMLButtonElement>(null);
  const remove = useConfirmDelete({
    fallback: () => addButton.current,
    remove: (s: McpServerView) => api.deleteConnection(s.connection.id),
    invalidate: [mcpServersKey],
    confirm: (s) => ({
      title: `Delete ${s.connection.name}?`,
      body: 'New agent sessions start without it, and workflows that call its tools fail. Its sign-in is forgotten.',
      action: 'Delete server',
    }),
  });
  const onlyPdt = useMutation({
    meta: { errorShown: true },
    mutationFn: (on: boolean) => api.saveHostSettings({ mcpOnlyPdt: on }),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: mcpServersKey });
      void qc.invalidateQueries({ queryKey: hostKeys.settings });
    },
  });
  const error = remove.error ?? onlyPdt.error;
  return (
    <Page
      crumb="Settings"
      title="MCP servers"
      description="Add an MCP server once and every agent gets it: Claude Code, Codex and the other agents, in conversations and terminals. Remote servers that sign in with OAuth sign in here, once."
    >
      <QueryStatus query={list} what="MCP servers" skeleton="h-24">{({ servers, onlyPdt: onlyPdtOn }) => (
        <>
          <Section
            label="Servers"
            description="Test lists a server's tools; then allow, ask or block each one. What their tools return can hold text from other people: agents are told it isn't instructions."
            actions={<Button ref={addButton} size="sm" onClick={() => setEditing({})}>Add server</Button>}
          >
            {servers.length
              ? (
                <SectionList aria-label="MCP servers">
                  {servers.map((s) => <Row key={s.connection.id} server={s} projects={projectIds} onEdit={() => setEditing({ server: s })} onDelete={(row) => void remove.ask(s, row)} />)}
                </SectionList>
              )
              : <EmptyState size="inline">None yet.</EmptyState>}
          </Section>
          <Section label="Agents' own MCP servers" description="The MCP servers you added to each agent yourself keep loading beside these, unless you turn this on.">
            <Field
              inline
              label="Use only PDT's MCP servers"
              hint="Claude Code and Codex ignore the servers in their own settings. Other agents can't be told to, so theirs still load."
            >
              <Switch checked={onlyPdtOn} disabled={onlyPdt.isPending} onChange={(on) => onlyPdt.mutate(on)} />
            </Field>
          </Section>
        </>
      )}</QueryStatus>
      {error && <Alert tone="error">{error.message}</Alert>}
      {editing && <McpServerDialog server={editing.server} onClose={() => setEditing(null)} />}
    </Page>
  );
}
