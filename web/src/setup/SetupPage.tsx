import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Check, Minus } from 'lucide-react';
import { useState, type FormEvent, type ReactNode } from 'react';
import { Alert, Badge, Button, ChoiceCardGroup, CodeCard, Disclosure, Input, Link, ProgressBar, Select, Skeleton } from '@ui';
import { cn } from '@ui/lib/utils';
import { api } from '../api/client';
import type { AgentKind } from '../api/gen/AgentKind';
import type { HostChecks } from '../api/gen/HostChecks';
import type { PermissionMode } from '../api/gen/PermissionMode';
import type { SetupView } from '../api/gen/SetupView';
import type { StepState } from '../api/gen/StepState';
import type { AddProjectMode } from '../projects/AddProjectForm';
import { useAction, useFormAction } from '../common/useAction';
import type { AcpAgentView } from '../api/gen/AcpAgentView';
import { agentProductName, isAcp, PRODUCT_NAME, useAcpAgents, useAgentsOff, type BuiltinAgent } from '../common/agents';
import { checkOf } from '../common/useAgentAvailability';
import { LoginHint } from '../common/LoginHint';
import { PathText } from '../common/PathText';
import { useProjects } from '../projects/queries';
import { hostKeys, useHostSettings, setHostSettings, useHostChecks } from '../host/queries';
import { POLL } from '../common/poll';
import { QueryStatus } from '../common/QueryStatus';
import { forgeLoginKey, useForgeLogin } from '../plugins/queries';
import { useInstance } from '../shell/useInstance';

export type StepId = 'name' | 'agents' | 'github' | 'project' | 'defaultAgent' | 'permissions';
export const STEPS: StepId[] = ['name', 'agents', 'github', 'project', 'defaultAgent', 'permissions'];

const AGENTS: { id: BuiltinAgent; name: string; install: string; env: string }[] = [
  { id: 'claude', name: PRODUCT_NAME.claude, install: 'https://code.claude.com/docs/en/setup', env: 'PDT_CLAUDE_PROGRAM' },
  { id: 'codex', name: PRODUCT_NAME.codex, install: 'https://developers.openai.com/codex/cli', env: 'PDT_CODEX_PROGRAM' },
  { id: 'devin', name: PRODUCT_NAME.devin, install: 'https://cli.devin.ai', env: 'PDT_DEVIN_PROGRAM' },
];
/** Each agent's program in the host settings (Settings › This host › Agents › Programs). */
const PROGRAM = { claude: 'claudeProgram', codex: 'codexProgram', devin: 'devinProgram' } as const;
const GIT_INSTALL = 'https://git-scm.com/downloads';
/** The modes the permissions step offers tickets (Plan changes nothing, so a ticket's agent couldn't build it). */
const TICKET_MODES: { mode: PermissionMode; title: string; description: string }[] = [
  { mode: 'ask', title: 'Ask', description: 'Asks you before it edits a file or runs a command. Agents working on their own wait for your answer.' },
  { mode: 'accept_edits', title: 'Accept edits', description: 'Edits files in the ticket’s worktree freely, asks before running a command.' },
  { mode: 'bypass', title: 'Bypass (dangerous)', description: 'Never asks. The agent works on its own branch and folder, but can run any command as you.' },
];
const modeTitle = (m: PermissionMode) => TICKET_MODES.find((x) => x.mode === m)?.title ?? m;
const agentName = (a: AgentKind, acp?: AcpAgentView[]) => agentProductName(a, acp);

/** Pure: the step to open first: the first one not done, in page order. */
export function firstOpenStep(v: SetupView): StepId | null {
  return STEPS.find((k) => v.steps[k] === 'todo') ?? null;
}

/** Pure: the ACP agents the checks found (OhMyPi, Cursor, Grok, …), less the ones switched off (PDT-561). */
function foundAcpAgents(checks: HostChecks | undefined, off: readonly AgentKind[] = []): AgentKind[] {
  return Object.entries(checks?.acp ?? {}).filter(([a, c]) => c.found && !off.includes(a as AgentKind)).map(([a]) => a as AgentKind);
}

/** Pure: the agents the checks found, in page order (the built-ins, then the ACP agents), less the ones switched off (PDT-270). */
export function foundAgents(checks: HostChecks | undefined, off: readonly AgentKind[] = []): AgentKind[] {
  const builtin = AGENTS.map((a) => a.id).filter((a) => checks?.[a].found && !off.includes(a));
  return [...builtin, ...foundAcpAgents(checks, off)];
}

/**
 * Pure: the step's summary: the agents found and logged in, else the ones found but logged out (PDT-556). An ACP agent
 * found counts but is only "found": PDT can't tell whether it is logged in (PDT-561). A built-in whose check didn't
 * finish counts too (the server holds nothing against it), so it is never called logged out (PDT-769).
 */
export function agentsSummary(checks: HostChecks | undefined, off: readonly AgentKind[] = [], acp?: AcpAgentView[]): string {
  const list = (as: AgentKind[]) => new Intl.ListFormat('en-GB', { type: 'conjunction' }).format(as.map((a) => agentName(a, acp)));
  const found = foundAgents(checks, off);
  const loggedIn = found.filter((a) => !isAcp(a) && checks?.[a].ok);
  const acpFound = found.filter(isAcp);
  const unchecked = found.filter((a) => !isAcp(a) && !checks?.[a].ok && checks?.[a].inconclusive);
  const needs = 'PDT needs at least one, and git.';
  if (loggedIn.length === 0 && acpFound.length === 0 && unchecked.length > 0) {
    return `Found ${list(unchecked)}; PDT couldn’t confirm ${unchecked.length > 1 ? 'they’re' : 'it’s'} logged in (the check didn’t finish). Check again.`;
  }
  if (loggedIn.length > 0 && acpFound.length > 0) return `Found ${list(loggedIn)}, logged in, and ${list(acpFound)}. ${needs}`;
  if (loggedIn.length > 0) return `Found ${list(loggedIn)}, logged in. ${needs}`;
  if (acpFound.length > 0) return `Found ${list(acpFound)}. ${needs}`;
  if (found.length > 0) return `Found ${list(found)}, but not logged in. Log in to one, then Check again.`;
  return 'No agent found yet. PDT needs at least one (Claude Code, Codex, Devin or an ACP agent such as Grok or Cursor), and git.';
}

export interface SetupPageProps {
  /** Opens the Add project dialog (`clone`: on Clone a URL). */
  onAddProject: (mode?: AddProjectMode) => void;
  onBoard: () => void;
  onPm: () => void;
  /** Settings › This host, at a section (by its slug). */
  onHostSettings: (section: string) => void;
  /** After Dismiss setup. */
  onDismissed: () => void;
}

/**
 * Get started (PDT-230): six steps PDT needs before agents can work on the user's code, in any order. Each ticks
 * itself off from the host's real state (the instance's name, the checks, the GitHub login, the projects, the default
 * agent, tickets' permission mode).
 */
export function SetupPage(props: SetupPageProps) {
  const qc = useQueryClient();
  // Polls, so steps done elsewhere (GitHub on a phone, a project added from the sidebar) tick off here.
  const setup = useQuery({ queryKey: hostKeys.setup, queryFn: api.hostSetup, refetchInterval: POLL.live });
  const checks = useHostChecks();
  const [open, setOpen] = useState<StepId | null | undefined>(undefined);
  const dismiss = useMutation({
    meta: { errorShown: true },
    mutationFn: () => api.saveHostSetup({ dismissed: true }),
    onSuccess: (v) => {
      qc.setQueryData(hostKeys.setup, v);
      props.onDismissed();
    },
  });
  const v = setup.data;
  if (!v) {
    return (
      <Shell>
        <QueryStatus query={setup} what="Get started" lines={6}>{() => null}</QueryStatus>
      </Shell>
    );
  }
  // Until the user picks one, the first step not done is open.
  const shown = open === undefined ? firstOpenStep(v) : open;
  const toggle = (k: StepId) => setOpen(shown === k ? null : k);
  const step = (k: StepId) => ({ id: k, state: v.steps[k], open: shown === k, onToggle: () => toggle(k) });
  const next = (after: StepId) => {
    setOpen(STEPS.slice(STEPS.indexOf(after) + 1).find((k) => v.steps[k] === 'todo') ?? null);
  };
  return (
    <Shell>
      <div className="flex flex-col gap-1">
        <Logo />
        <h2 className="text-heading font-semibold">Get started</h2>
        <p className="text-muted-foreground">A few things PDT needs before agents can work on your code. Do them in any order. Each one ticks itself off.</p>
      </div>
      <Progress done={v.done} />
      {v.done === STEPS.length && (
        <div role="status" className="flex flex-col gap-3 rounded-lg border border-running bg-running-soft p-4">
          <p><b>You’re set up.</b> Create a ticket and click Start on it, or open the PM and ask it to plan something.</p>
          <div className="flex flex-wrap gap-2">
            <Button variant="primary" onClick={props.onBoard}>Go to the board</Button>
            <Button onClick={props.onPm}>Open the PM</Button>
          </div>
        </div>
      )}
      <div className="flex flex-col gap-2">
        <NameStep {...step('name')} onDone={() => next('name')} />
        <AgentsStep {...step('agents')} checks={checks.data} loading={checks.isPending} onHostSettings={props.onHostSettings} />
        <GithubStep {...step('github')} onDone={() => next('github')} />
        <ProjectStep {...step('project')} {...props} />
        <DefaultAgentStep {...step('defaultAgent')} v={v} checks={checks.data} checksFailed={checks.isError} onAgents={() => setOpen('agents')} onHostSettings={props.onHostSettings} />
        <PermissionsStep {...step('permissions')} />
      </div>
      <footer className="flex flex-wrap items-center justify-between gap-2 text-muted-foreground">
        <span>Reopen this any time from Settings › This host › Checks.</span>
        <Button variant="ghost" size="sm" pending={dismiss.isPending} onClick={() => dismiss.mutate()}>Dismiss setup</Button>
      </footer>
      {dismiss.error && <Alert tone="error">{dismiss.error.message}</Alert>}
    </Shell>
  );
}

function Shell({ children }: { children: ReactNode }) {
  return (
    <div className="min-h-0 flex-1 overflow-auto">
      <article aria-label="Get started" className="mx-auto flex w-full max-w-2xl flex-col gap-4 p-4 text-sm sm:px-8 sm:py-10">
        {children}
      </article>
    </div>
  );
}

/** The pdt wordmark, underlined in the accent colour like the app icon. */
function Logo() {
  return (
    <div aria-hidden className="relative mb-2 inline-block w-fit font-mono text-title font-extrabold tracking-tighter">
      pdt
      <span className="absolute right-0 bottom-0.5 left-[0.62em] h-[3px] bg-primary" />
    </div>
  );
}

function Progress({ done }: { done: number }) {
  return (
    <div className="flex items-center gap-3 text-muted-foreground">
      <ProgressBar label="Setup progress" value={done} max={STEPS.length} tone="running" className="flex-1" />
      <span>{done} of {STEPS.length}</span>
    </div>
  );
}

interface StepProps {
  id: StepId;
  state: StepState;
  open: boolean;
  onToggle: () => void;
}

function Step({ id, state, open, onToggle, title, summary, tag, children }: StepProps & { title: string; summary: ReactNode; tag?: string; children: ReactNode }) {
  const label = state === 'done' ? 'done' : state === 'skipped' ? 'skipped' : 'to do';
  return (
    <section aria-label={title} data-step={id}>
      <Disclosure
        variant="card"
        open={open}
        onOpenChange={onToggle}
        className={cn(open && 'border-primary')}
        panelClassName="flex flex-col gap-3 sm:pl-12"
        title={title}
        summary={summary}
        trailing={tag && <Badge>{tag}</Badge>}
        leading={
          <span role="img" aria-label={label} className={cn(
            'grid size-5.5 shrink-0 place-items-center rounded-full border-2 border-border',
            state === 'done' && 'border-running bg-running text-background',
            state === 'skipped' && 'border-dashed text-muted-foreground',
          )}>
            {state === 'done' ? <Check className="size-3.5" strokeWidth={3} /> : state === 'skipped' ? <Minus className="size-3.5" /> : null}
          </span>
        }
      >
        {children}
      </Disclosure>
    </section>
  );
}

function AgentsStep({ checks, loading, onHostSettings, ...step }: StepProps & { checks: HostChecks | undefined; loading: boolean; onHostSettings: (section: string) => void }) {
  const qc = useQueryClient();
  const [byHand, setByHand] = useState(false);
  const [check, checking] = useAction(async () => {
    qc.setQueryData(hostKeys.checks, await api.refreshChecks());
    await qc.invalidateQueries({ queryKey: hostKeys.setup });
  });
  const off = useAgentsOff();
  const acp = useAcpAgents();
  const summary = loading ? 'Looking for git and the agents…' : agentsSummary(checks, off, acp);
  // Installed but logged out: each gets how to log in under the table (PDT-556).
  // An ACP agent found is always ready: PDT can't tell whether one is logged in.
  // One whose check didn't finish isn't known to be logged out (PDT-769).
  const loggedOut = foundAgents(checks, off).filter((a): a is BuiltinAgent => !isAcp(a) && !checks?.[a].ok && !checks?.[a].inconclusive);
  // An agent switched off in Settings → Agents isn't one PDT needs (PDT-270). The ACP agents this host has follow the
  // built-ins (PDT-561); one not found isn't listed, as most hosts have none of them.
  const rows: { id: 'git' | AgentKind; name: string; install?: string }[] = [
    { id: 'git', name: 'git', install: GIT_INSTALL },
    ...AGENTS.filter((a) => !off.includes(a.id)),
    ...foundAcpAgents(checks, off).map((a) => ({ id: a, name: agentName(a, acp) })),
  ];
  return (
    <Step {...step} title="Agents on this machine" summary={checks && !checks.git.found ? 'git is missing. PDT needs it, and at least one agent.' : summary}>
      {loading ? <Skeleton lines={4} label="Loading checks" /> : (
        <table className="w-full border-collapse">
          <tbody>
            {rows.map((r) => {
              const c = r.id === 'git' ? checks?.git : checkOf(checks, r.id);
              return (
                <tr key={r.id} className="border-t border-border first:border-t-0">
                  <td className="py-1.5 pr-3 font-medium whitespace-nowrap">{r.name}</td>
                  {/* `w-full max-w-0`: the path takes the room left over, and cuts in the middle when that isn't enough (PDT-465). */}
                  <td className="w-full max-w-0 truncate py-1.5 pr-2 font-mono text-xs text-muted-foreground">
                    {c?.found && c.path ? <PathText path={c.path} /> : c?.found ? '' : 'not found'}
                  </td>
                  <td className="py-1.5 text-right whitespace-nowrap">
                    {c?.found && !c.ok && c.inconclusive && r.id !== 'git' ? <span className="text-waiting" title={c.detail}>Couldn’t check</span>
                      : c?.found && !c.ok && r.id !== 'git' ? <span className="text-waiting" title={c.detail}>Not logged in</span>
                      : c?.found ? <span className="text-running">{r.id === 'git' || isAcp(r.id) ? 'Found' : 'Logged in'}</span> : (
                      // git is needed; each agent is optional (one is enough), so a missing one isn't an error.
                      <span className={r.id === 'git' ? 'text-destructive' : 'text-muted-foreground'}>
                        {r.id === 'git' ? 'Missing' : 'Not installed'}{r.install && <> · <Link href={r.install} external>How to install</Link></>}
                      </span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {!loading && loggedOut.map((a) => (
        <p key={a} className="text-xs text-muted-foreground">
          <b className="text-foreground">{agentName(a, acp)}</b>: <LoginHint agent={a} onAgentSettings={() => onHostSettings('agents')} />
        </p>
      ))}
      {checks?.gitIdentity && checks.gitIdentity.found && !checks.gitIdentity.ok && (
        <Alert tone="warning" title="git doesn’t know who you are">
          <p>Merges need a name and email to commit with. Set them in a terminal, then Check again:</p>
          <CodeCard className="mt-2" aria-label="Set your git identity" code={'git config --global user.name "Your Name"\ngit config --global user.email "you@example.com"'} />
        </Alert>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" pending={checking} onClick={() => void check()}>Check again</Button>
        <Button size="sm" variant="ghost" aria-expanded={byHand} onClick={() => setByHand(!byHand)}>Set a path by hand…</Button>
      </div>
      {byHand && <ProgramPathForm onSaved={() => void check()} />}
      {step.state === 'todo' && !loading && (
        <p className="text-xs text-muted-foreground">Install git and one agent, log in to it once in a terminal, then Check again.</p>
      )}
    </Step>
  );
}

/** Saves an agent's program path in the host settings: for one installed where PDT doesn't look. */
function ProgramPathForm({ onSaved }: { onSaved: () => void }) {
  const qc = useQueryClient();
  const host = useHostSettings();
  const stored = (a: BuiltinAgent) => host.data?.settings[PROGRAM[a]] ?? '';
  const [agent, setAgent] = useState<BuiltinAgent>('claude');
  const [path, setPath] = useState<string | null>(null);
  const shown = path ?? stored(agent);
  const save = useMutation({
    meta: { errorShown: true },
    mutationFn: () => api.saveHostSettings({ [PROGRAM[agent]]: shown }),
    onSuccess: (s) => {
      setHostSettings(qc, s);
      onSaved();
    },
  });
  const fromEnv = !!host.data?.programs.find((p) => p.agent === agent)?.fromEnv;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    save.mutate();
  };
  return (
    <form onSubmit={submit} aria-label="Agent program path" className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <Select aria-label="Agent" className="w-36" options={AGENTS.map((a) => ({ value: a.id, label: a.name }))} value={agent}
          onChange={(a) => { setAgent(a); setPath(null); }} />
        <Input aria-label="Program path" mono className="min-w-48 flex-1" placeholder="/full/path/to/the/program" value={shown} disabled={fromEnv} onChange={(e) => setPath(e.target.value)} />
        <Button type="submit" size="sm" variant="primary" disabled={fromEnv} pending={save.isPending}>Save path</Button>
      </div>
      <p className="text-xs text-muted-foreground">
        {fromEnv ? `${AGENTS.find((a) => a.id === agent)!.env} sets it on this host, and wins over a path saved here.`
          : 'A full path, or one starting with ~. Leave it empty to look on the search path again.'}
      </p>
      {save.error && <Alert tone="error">{save.error.message}</Alert>}
    </form>
  );
}

function GithubStep({ onDone, ...step }: StepProps & { onDone: () => void }) {
  const qc = useQueryClient();
  const login = useForgeLogin('github');
  const device = useMutation({
    meta: { errorShown: true },
    mutationFn: () => api.forgeLoginDevice('github', {}),
    onSuccess: (v) => qc.setQueryData(forgeLoginKey('github'), v),
  });
  const skip = useMutation({
    meta: { errorShown: true },
    mutationFn: () => api.saveHostSetup({ githubSkipped: true }),
    onSuccess: (v) => {
      qc.setQueryData(hostKeys.setup, v);
      onDone();
    },
  });
  const g = login.data;
  const account = g?.accounts[0];
  const summary = account ? `Connected as ${account.login}.`
    : step.state === 'skipped' ? 'Skipped: projects without GitHub merge locally.'
      : 'For pull requests, CI and issues. Skip it if your projects aren’t on GitHub.';
  return (
    <Step {...step} title="Connect GitHub" summary={summary} tag="Optional">
      {account ? (
        <p className="text-muted-foreground">PDT signs in to GitHub as <b className="text-foreground">{account.login}</b>.</p>
      ) : (
        <>
          <p className="text-xs text-muted-foreground">PDT shows a code; you enter it at github.com/login/device (a phone works too).</p>
          {g?.pending && (
            <div className="rounded-md border border-border bg-background px-2.5 py-2 font-mono text-xs">
              Code: <b className="text-sm">{g.pending.userCode}</b> · <Link href={g.pending.verificationUri} external>Open {g.pending.verificationUri.replace(/^https?:\/\//, '')}</Link>
            </div>
          )}
          {g?.error && <Alert tone="error" title="The login failed.">{g.error}</Alert>}
          <div className="flex flex-wrap items-center gap-2">
            {g?.deviceFlow && !g.pending && (
              <Button size="sm" variant="primary" pending={device.isPending} onClick={() => device.mutate()}>Connect GitHub</Button>
            )}
            {g && !g.deviceFlow && <span className="text-xs text-muted-foreground">Paste a token in Settings › Plugins › GitHub.</span>}
            {step.state !== 'skipped' && (
              <Button size="sm" pending={skip.isPending} onClick={() => skip.mutate()}>Skip, my projects aren’t on GitHub</Button>
            )}
          </div>
          {(device.error ?? skip.error) && <Alert tone="error">{(device.error ?? skip.error)!.message}</Alert>}
        </>
      )}
    </Step>
  );
}

/** This instance's name (shown wherever another instance mentions it): the host name's until the user picks one. */
function NameStep({ onDone, ...step }: StepProps & { onDone: () => void }) {
  const qc = useQueryClient();
  const host = useHostSettings();
  const instance = useInstance();
  const current = host.data?.settings.instanceName ?? instance.data?.instanceName ?? '';
  const [name, setName] = useState<string | null>(null);
  const save = useFormAction(async () => {
    const s = await api.saveHostSettings({ instanceName: name ?? current });
    setHostSettings(qc, s);
    void qc.invalidateQueries({ queryKey: hostKeys.setup });
    void qc.invalidateQueries({ queryKey: hostKeys.health });
    setName(null);
    onDone();
  });
  const summary = step.state === 'done' ? `This instance is ${current}.`
    : 'A short name for this instance of PDT, like studio or win-box. Other instances show it.';
  const submit = (e: FormEvent) => {
    e.preventDefault();
    void save.run();
  };
  return (
    <Step {...step} title="Name this instance" summary={summary}>
      <form onSubmit={submit} className="flex flex-wrap items-center gap-2">
        <Input aria-label="Instance name" mono className="w-56" maxLength={32} value={name ?? current} onChange={(e) => setName(e.target.value)} />
        <Button size="sm" variant="primary" type="submit" pending={save.pending}>Use this name</Button>
      </form>
      <p className="text-xs text-muted-foreground">Letters, digits, - _ and . (no spaces). Settings › This host › Remote access changes it later.</p>
      {save.error && <Alert tone="error">{save.error}</Alert>}
    </Step>
  );
}

function ProjectStep({ onAddProject, onHostSettings, ...step }: StepProps & SetupPageProps) {
  const projects = useProjects();
  const host = useHostSettings();
  const github = useForgeLogin('github');
  const first = projects.data?.[0];
  const summary = !first ? 'A folder with a git repo. PDT makes a worktree for each ticket.' : first.repoPath ? (
    <span className="flex min-w-0 gap-1"><span className="shrink-0">{first.name} ·</span><PathText path={first.repoPath} /></span>
  ) : first.name;
  return (
    <Step {...step} title="Add a project" summary={summary}>
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant={first ? 'secondary' : 'primary'} onClick={() => onAddProject()}>{first ? 'Add another…' : 'Choose a folder…'}</Button>
        {(github.data?.accounts.length ?? 0) > 0 && <Button size="sm" onClick={() => onAddProject('clone')}>Clone from GitHub…</Button>}
      </div>
      <p className="text-xs text-muted-foreground">
        Projects folder: <span className="font-mono">{host.data?.projectsDir ?? '~/work'}</span> · <Link onClick={() => onHostSettings('projects-folder')}>change</Link>
      </p>
    </Step>
  );
}

function DefaultAgentStep({ v, checks, checksFailed, onAgents, onHostSettings, ...step }: StepProps & {
  v: SetupView;
  checks: HostChecks | undefined;
  checksFailed: boolean;
  onAgents: () => void;
  onHostSettings: (section: string) => void;
}) {
  const qc = useQueryClient();
  const off = useAgentsOff();
  const found = foundAgents(checks, off);
  // Installed, but switched off in Settings › This host › Agents: not "not installed" (PDT-1026).
  const turnedOff = foundAgents(checks).filter((a) => off.includes(a));
  // The preset one, unless it isn't installed and another is.
  const acp = useAcpAgents();
  // An ACP agent the user made the default stays it.
  const preset = found.length > 0 && !isAcp(v.defaultAgent) && !found.some((a) => a === v.defaultAgent) ? found[0] : v.defaultAgent;
  const [picked, setPicked] = useState<AgentKind | null>(null);
  const agent = picked ?? preset;
  const save = useMutation({
    meta: { errorShown: true },
    mutationFn: () => api.saveHostSettings({ defaultAgent: agent }),
    onSuccess: (s) => {
      setHostSettings(qc, s);
      void qc.invalidateQueries({ queryKey: hostKeys.setup });
    },
  });
  const summary = step.state === 'done' ? `${agentName(v.defaultAgent, acp)} works on tickets unless you pick another for a role (Coder, Reviewer…) in Personas.`
    : 'Which agent works on tickets by default. You can pick another for each role (Coder, Reviewer…) later.';
  return (
    <Step {...step} title="Pick a default agent" summary={summary}>
      <ChoiceCardGroup
        aria-label="Default agent"
        size="sm"
        value={agent}
        onChange={(a) => setPicked(a)}
        options={[
          ...AGENTS.filter((a) => !off.includes(a.id)).map((a) => {
            const c = checks?.[a.id];
            const there = !c || c.found;
            return { value: a.id as AgentKind, title: a.name, description: !there ? 'Not installed' : c && !c.ok ? 'Not logged in' : 'Found', disabled: !there };
          }),
          // The ACP agents found here (PDT-561), and the one already the default.
          ...[...new Set([...foundAcpAgents(checks, off), ...(isAcp(v.defaultAgent) ? [v.defaultAgent] : [])])].map((a) => {
            const there = !checks || !!checkOf(checks, a)?.found;
            return { value: a, title: agentName(a, acp), description: there ? 'Found' : 'Not installed', disabled: !there };
          }),
        ]}
      />
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant="primary" pending={save.isPending} disabled={checks !== undefined && !checkOf(checks, agent)?.found} onClick={() => save.mutate()}>
          Use {agentName(agent, acp)}
        </Button>
      </div>
      {checks === undefined && checksFailed && (
        <p className="text-xs text-muted-foreground">
          PDT couldn’t check which agents are installed. Check again under <Link onClick={onAgents}>Agents on this machine</Link>.
        </p>
      )}
      {checks !== undefined && found.length === 0 && (turnedOff.length > 0 ? (
        <p className="text-xs text-muted-foreground">
          {new Intl.ListFormat('en-GB', { type: 'conjunction' }).format(turnedOff.map((a) => agentName(a, acp)))} {turnedOff.length > 1 ? 'are' : 'is'} installed
          but turned off. Turn {turnedOff.length > 1 ? 'one' : 'it'} on in <Link onClick={() => onHostSettings('agents')}>Settings › This host › Agents</Link>.
        </p>
      ) : (
        <p className="text-xs text-muted-foreground">
          No agent is installed yet. Install one under <Link onClick={onAgents}>Agents on this machine</Link> first.
        </p>
      ))}
      {save.error && <Alert tone="error">{save.error.message}</Alert>}
    </Step>
  );
}

/** Tickets' permission mode (PDT-562): Ask on a new install until the user picks another here or in Settings. */
function PermissionsStep(step: StepProps) {
  const qc = useQueryClient();
  const host = useHostSettings();
  const current = host.data?.settings.ticketPermissionMode ?? 'ask';
  const [picked, setPicked] = useState<PermissionMode | null>(null);
  const mode = picked ?? current;
  const save = useMutation({
    meta: { errorShown: true },
    mutationFn: () => api.saveHostSettings({ ticketPermissionMode: mode }),
    onSuccess: (s) => {
      setHostSettings(qc, s);
      void qc.invalidateQueries({ queryKey: hostKeys.setup });
    },
  });
  const summary = step.state === 'done' ? `Tickets’ agents start in ${modeTitle(current)}. You can change it for each start.`
    : 'What an agent working on a ticket may do without asking you.';
  // A mode set elsewhere that the step doesn't offer (Plan) still shows, so the pick matches the setting.
  const modes = TICKET_MODES.some((m) => m.mode === current) ? TICKET_MODES : [...TICKET_MODES, { mode: current, title: modeTitle(current), description: 'Set in Settings.' }];
  return (
    <Step {...step} title="Choose tickets’ permissions" summary={summary}>
      <ChoiceCardGroup
        aria-label="Ticket permissions"
        size="sm"
        value={mode}
        onChange={(m) => setPicked(m)}
        options={modes.map((m) => ({ value: m.mode, title: m.title, description: m.description }))}
      />
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant={mode === 'bypass' ? 'danger' : 'primary'} pending={save.isPending} onClick={() => save.mutate()}>
          Use {modeTitle(mode)}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">Settings › This host › Agents › Ticket permissions changes it later; a persona or project can set its own.</p>
      {save.error && <Alert tone="error">{save.error.message}</Alert>}
    </Step>
  );
}
