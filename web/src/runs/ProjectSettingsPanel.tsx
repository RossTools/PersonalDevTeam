import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Fragment, useEffect, useState, type ReactNode } from 'react';
import { Alert, Button, EmptyState, Field, MenuButton, Section, Select, SettingsRow, Skeleton, Switch, Textarea, type SelectOption } from '@ui';
import { AutoSaveRow, AutoSaveText, SaveStatus } from '../common/AutoSave';
import { api } from '../api/client';
import { runAction } from '../common/useAction';
import { useAgentAvailability } from '../common/useAgentAvailability';
import { useAgentDefaults } from '../common/useAgentDefaults';
import { agentOf, byDefault, choiceFor, newSession } from '../sessions/newSession';
import { openSettings, useOpenSession } from '../common/open';
import { AreasEditor } from '../tickets/Areas';
import { ConfigCommands } from './ApproveCommands';
import { BranchNames } from './BranchNames';
import type { CredentialPolicy } from '../api/gen/CredentialPolicy';
import type { PermissionMode } from '../api/gen/PermissionMode';
import type { AgentDocuments } from '../api/gen/AgentDocuments';
import type { AutoStart } from '../api/gen/AutoStart';
import type { AutoStartOrder } from '../api/gen/AutoStartOrder';
import type { ResolveConflicts } from '../api/gen/ResolveConflicts';
import type { TriageApproval } from '../api/gen/TriageApproval';
import type { MergeBy } from '../api/gen/MergeBy';
import { PERMISSION_LABEL, PERMISSION_MODES } from '../conversation/ConversationComposer';
import type { Project } from '../api/gen/Project';
import type { PushDef } from '../api/gen/PushDef';
import type { ProjectSettingsInput } from '../api/gen/ProjectSettingsInput';
import type { ProjectSettingsView } from '../api/gen/ProjectSettingsView';
import { CodeViewer } from '../files/LazyCodeViewer';
import { ConnectionPicker } from '../connections/ConnectionPicker';
import { fieldShown, fieldText } from '../connections/kinds';
import type { ProjectSettingsSchema } from '../api/gen/ProjectSettingsSchema';
import type { SettingsSection } from '../common/SettingsScreens';
import { projectKeys } from '../projects/queries';
import { invalidateSessions } from '../sessions/queries';
import { runKeys } from './queries';
import { ticketKeys } from '../tickets/queries';
import { LoadError } from '../common/QueryStatus';

/** The Select's value for "no override: use the host setting" (its empty value would show the placeholder). */
const HOST = 'host';
type CredsChoice = CredentialPolicy | typeof HOST;

/** PDT's built-in prompts (served by pdtd, so they work without a copy of PDT's repository). */
type SetupGuide = 'set-up-project' | 'set-up-workflow';
/** The agents a set-up prompt can start (in the host's default view). */
const SETUP_AGENTS = ['Claude', 'Codex', 'Devin'] as const;
type SetupAgent = (typeof SETUP_AGENTS)[number];

/**
 * Saves the project's settings: the fields given, and the stored value of every other one. Refuses until the settings
 * have loaded: the PUT always replaces `agentCredentials` and `runOverrides`, so saving without them would clear them.
 */
function useSaveProjectSettings(project: Project, current: ProjectSettingsView | undefined) {
  const qc = useQueryClient();
  return useMutation({
    meta: { errorShown: true },
    mutationFn: async (p: Partial<ProjectSettingsInput>) => {
      if (!current) throw new Error("The project's settings have not loaded, so nothing was saved. Try again once they have.");
      return api.saveProjectSettings(project.id, {
        agentCredentials: current.agentCredentials,
        runOverrides: current.runOverrides,
        ...p,
      });
    },
    onSuccess: (v) => {
      qc.setQueryData(projectKeys.settings(project.id), v);
      void qc.invalidateQueries({ queryKey: runKeys.configs(project.id) });
      void qc.invalidateQueries({ queryKey: runKeys.commands(project.id) });
      // The project's areas are its config's plus the overrides'.
      void qc.invalidateQueries({ queryKey: ticketKeys.areas(project.id) });
    },
  });
}

/**
 * Per-project host settings, as sections of the project's page: the repo's .pdt/project.toml and host overrides of
 * it, the agent instructions PDT gives every agent session here, and the agent credential policy. Each section saves
 * only its own fields. Nothing here is written to the repository. A Personal project has no run configuration or
 * merging.
 */
export function ProjectSettingsPanel({ project }: { project: Project }) {
  const { notice, sections } = useProjectSettingsSections(project);
  return (
    <>
      {notice}
      {sections.map((s) => <Fragment key={s.label}>{s.node}</Fragment>)}
    </>
  );
}

/** The panel's sections one by one (a phone shows each on a screen of its own), and a load error to show above them. */
export function useProjectSettingsSections(project: Project): { notice: ReactNode; sections: SettingsSection[] } {
  const qc = useQueryClient();
  const settings = useQuery({ queryKey: projectKeys.settings(project.id), queryFn: () => api.projectSettings(project.id) });
  // The integrations a project links to; they change only with PDT.
  const schemas = useQuery({ queryKey: projectKeys.settingsSchemas, queryFn: api.projectSettingsSchemas, staleTime: Infinity }).data ?? [];
  const openSession = useOpenSession();
  const agents = useAgentAvailability();
  const defaults = useAgentDefaults();
  // A Personal project has no repository: no runs, tests or merging.
  const personal = project.kind === 'personal';
  // An agent session in the main checkout, in the host's default view, whose first message is one of PDT's set-up
  // prompts.
  const setUp = (guide: SetupGuide, agent: SetupAgent) =>
    void runAction(async () => {
      const initialPrompt = await api.guide(guide);
      const choice = choiceFor(agentOf(agent)!, defaults.mode);
      const s = await api.createSession({ ...newSession(project.id, null, choice), initialPrompt });
      void invalidateSessions(qc, project.id);
      openSession(s);
    });
  // The agents this host has (all until the checks load), the default first, a logged-out one saying so.
  const agentEntries = (guide: SetupGuide) => () =>
    byDefault(SETUP_AGENTS.filter((a) => agents.offered(agentOf(a)!)), (a) => a, defaults).map((a) => {
      const hint = agents.hint(agentOf(a)!);
      return { label: hint ? `${a} · ${hint}` : a, onSelect: () => setUp(guide, a) };
    });
  const sections: (SettingsSection | false)[] = [
    !personal && { label: 'Runs on this host', node: <RunConfiguration project={project} settings={settings.data} setUpEntries={agentEntries('set-up-project')} /> },
    !personal && { label: 'Branch names', node: <BranchNames project={project} /> },
    { label: 'Agent instructions', node: <Instructions project={project} settings={settings.data} writeEntries={agentEntries('set-up-workflow')} /> },
    { label: 'Agents', node: <Agents project={project} settings={settings.data} /> },
    !personal && { label: 'Review', node: <Merging project={project} settings={settings.data} /> },
    { label: 'Pipeline and policies', node: <Pipeline project={project} settings={settings.data} personal={personal} /> },
    !personal && { label: 'Plugins', node: <Integrations project={project} settings={settings.data} schemas={schemas} /> },
  ];
  return {
    notice: settings.isError ? <LoadError what="Project settings" error={settings.error} /> : null,
    sections: sections.filter((x): x is SettingsSection => x !== false),
  };
}

type Entries = () => { label: string; onSelect: () => void }[];

function RunConfiguration({ project, settings, setUpEntries }: { project: Project; settings: ProjectSettingsView | undefined; setUpEntries: Entries }) {
  const config = useQuery({ queryKey: runKeys.config(project.id, null), queryFn: () => api.runConfig(project.id, null) });
  const ignored = ignoredNote(config.data?.effective?.ignored);
  const stored = settings?.runOverrides ?? '';
  const [overrides, setOverrides] = useState('');
  useEffect(() => setOverrides(stored), [stored]);
  const save = useSaveProjectSettings(project, settings);
  const dirty = overrides !== stored;
  return (
    <form onSubmit={(e) => { e.preventDefault(); if (dirty) save.mutate({ runOverrides: overrides.trim() ? overrides : null }); }}>
      <Section
        label="Runs on this host"
        description="What Run starts for this project's branches: the repository's file, plus overrides kept on this host."
        actions={
          <MenuButton label="Set up with an agent" placement="bottom end" entries={setUpEntries}>
            <Button size="sm">Set up with an agent</Button>
          </MenuButton>
        }
        dirty={dirty}
        // Raw TOML keeps an explicit Save (PDT-231): half-typed TOML is never saved.
        footer={
          <>
            {save.isSuccess && !dirty && <SaveStatus state={{ kind: 'saved' }} />}
            <Button type="submit" variant="primary" size="sm" aria-label="Save run overrides" disabled={!dirty} pending={save.isPending}>Save</Button>
          </>
        }
      >
        <SettingsRow stacked label="Repository configuration" description={<span className="font-mono">{config.data?.filePath ?? '.pdt/project.toml'}</span>}>
          {config.isPending ? (
            <Skeleton lines={4} label="Loading the run configuration" />
          ) : config.isError ? (
            <LoadError what="The run configuration" error={config.error} onRetry={() => void config.refetch()} />
          ) : config.data.file ? (
            <div className="max-h-80 overflow-auto rounded-md border border-border">
              <CodeViewer name={config.data.filePath ?? 'project.toml'} text={config.data.file} />
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">This repository has no run configuration file.</p>
          )}
          {config.data?.error && <Alert tone="error">{config.data.error}</Alert>}
          {config.data?.effective?.branchError && <Alert tone="error">{config.data.effective.branchError}</Alert>}
          {ignored && <Alert>{ignored}</Alert>}
        </SettingsRow>
        <SettingsRow
          stacked
          label="Commands"
          description="What PDT runs for this project: runs, tests, local CI and regeneration rules. PDT runs a command only once you approve it here or when you start it, and asks again when it changes."
        >
          <ConfigCommands projectId={project.id} />
        </SettingsRow>
        {config.data?.effective?.forge === 'local' && <LocalForgeRow push={config.data.effective.push ?? null} />}
        <Field
          label="Host overrides (TOML)"
          hint="Merged over the repository's file, on this host only. Can hold the whole configuration, so nothing needs committing."
        >
          <Textarea
            mono
            rows={10}
            spellCheck={false}
            value={overrides}
            disabled={!settings}
            onChange={(e) => { setOverrides(e.target.value); save.reset(); }}
            className="text-xs"
          />
        </Field>
        {save.isError && <Alert tone="error">{save.error.message}</Alert>}
      </Section>
    </form>
  );
}

function Instructions({ project, settings, writeEntries }: { project: Project; settings: ProjectSettingsView | undefined; writeEntries: Entries }) {
  const save = useSaveProjectSettings(project, settings);
  return (
    <Section
      label="Agent instructions"
      description="Given to every Claude, Codex and Devin session in this project, with PDT's own context, on top of the repository's CLAUDE.md or AGENTS.md. Kept on this host, never written to the repository. New sessions get changes."
      actions={
        <MenuButton label="Write the instructions with an agent" placement="bottom end" entries={writeEntries}>
          <Button size="sm">Write instructions with an agent</Button>
        </MenuButton>
      }
    >
      <SettingsRow stacked label="Instructions" description="Saved when you leave the field (or press Ctrl+Enter).">
        <AutoSaveText
          multiline
          aria-label="Agent instructions"
          rows={6}
          spellCheck={false}
          placeholder={'How agents should work here, e.g.:\n- Make a branch and worktree through PDT for every change.\n- Run `make check` before pushing.'}
          value={settings?.agentInstructions ?? ''}
          disabled={!settings}
          onSave={(text) => save.mutateAsync({ agentInstructions: text })}
          className="text-xs"
        />
      </SettingsRow>
    </Section>
  );
}

/** The agent settings: selects, so each saves at once. */
function Agents({ project, settings }: { project: Project; settings: ProjectSettingsView | undefined }) {
  return (
    <Section label="Agents" description="How agents in this project sign in, and what workflow steps let them do without asking.">
      <Credentials project={project} settings={settings} />
      <StepPermissionMode project={project} settings={settings} />
    </Section>
  );
}

function Credentials({ project, settings }: { project: Project; settings: ProjectSettingsView | undefined }) {
  const save = useSaveProjectSettings(project, settings);
  const value: CredsChoice = settings?.agentCredentials ?? HOST;
  return (
    <AutoSaveRow label="Agent credentials" description="What agents in this project may use to sign in.">
      {(track) => (
        <Select<CredsChoice>
          aria-label="Agent credentials"
          className="w-72 max-w-full"
          options={[
            { value: HOST, label: `Use the host setting (${settings?.effectiveCredentials ?? '…'})` },
            { value: 'subscription', label: 'Subscription (remove API keys)' },
            { value: 'pass_through', label: 'Pass through' },
          ]}
          value={value}
          disabled={!settings}
          onChange={(c) => void track(save.mutateAsync({ agentCredentials: c === HOST ? null : c }))}
        />
      )}
    </AutoSaveRow>
  );
}

/** The Select's value for "no override" (sent as "", which clears it). */
const NO_MODE = 'none';
type StepModeChoice = PermissionMode | typeof NO_MODE;

/** The permission mode of every persona's session (workflow agent steps) here, over the persona's own. */
function StepPermissionMode({ project, settings }: { project: Project; settings: ProjectSettingsView | undefined }) {
  const save = useSaveProjectSettings(project, settings);
  const value: StepModeChoice = settings?.agentPermissionMode ?? NO_MODE;
  return (
    <AutoSaveRow
      label="Agent permission mode for workflow steps"
      description="Used by every persona's session in this project, over the persona's own mode. None: the persona's, else the host default."
    >
      {(track) => (
        <Select<StepModeChoice>
          aria-label="Agent permission mode for workflow steps"
          className="w-56 max-w-full"
          options={[{ value: NO_MODE, label: "None (the persona's)" }, ...PERMISSION_MODES.map((m) => ({ value: m, label: PERMISSION_LABEL[m] }))]}
          value={value}
          disabled={!settings}
          onChange={(m) => void track(save.mutateAsync({ agentPermissionMode: m === NO_MODE ? '' : m }))}
        />
      )}
    </AutoSaveRow>
  );
}

/** Merge through pull requests: a switch, so it saves at once. */
function Merging({ project, settings }: { project: Project; settings: ProjectSettingsView | undefined }) {
  const save = useSaveProjectSettings(project, settings);
  return (
    <Section label="Review" description="How finished work reaches the base branch.">
      <AutoSaveRow
        label="Merge through pull requests"
        description="Merge… only turns on auto-merge for the ticket's pull request (or asks the agent to open one); it never merges into the base branch on this machine."
      >
        {(track) => (
          <Switch
            aria-label="Merge through pull requests"
            checked={settings?.mergeViaPr ?? false}
            disabled={!settings || save.isPending}
            onChange={(on) => void track(save.mutateAsync({ mergeViaPr: on }))}
          />
        )}
      </AutoSaveRow>
    </Section>
  );
}

const MERGE_BY: SelectOption<MergeBy>[] = [
  { value: 'agents', label: 'Agents, workflows and people', description: 'Workflows and agents merge on their own, and so can you.' },
  { value: 'user', label: 'Only a person', description: 'Only you, with Merge… on the ticket.' },
  { value: 'external', label: 'Nobody in PDT (merged elsewhere)', description: 'Pull requests merge outside PDT; PDT notices when they do.' },
];
const AUTO_START: SelectOption<AutoStart>[] = [
  { value: 'off', label: 'Off' },
  { value: 'todo', label: 'To do tickets' },
  { value: 'ready', label: 'To do, then Ready tickets' },
];
const AUTO_START_ORDER: SelectOption<AutoStartOrder>[] = [
  { value: 'priority', label: 'Priority, then rank', description: 'The most urgent ticket first (urgent, high, medium, low, none), then backlog rank.' },
  { value: 'rank', label: 'Backlog rank', description: 'The top ticket first, whatever its priority.' },
];
const TRIAGE_APPROVAL: SelectOption<TriageApproval>[] = [
  { value: 'inbox', label: 'Wait in the Inbox', description: 'Approve moves it to To do, Reject to Won’t do.' },
  { value: 'off', label: 'Off: stay in the backlog', description: 'It stays where it is until you move it.' },
];
const AGENT_DOCUMENTS: SelectOption<AgentDocuments>[] = [
  { value: 'off', label: 'Off: always ask', description: 'You confirm each change.' },
  { value: 'own_ticket', label: 'On their own ticket', description: 'New documents on their ticket, and the ones already linked to it.' },
  { value: 'project', label: 'Across the project', description: 'Also new documents on the project, and any document linked to it.' },
];
const RESOLVE_CONFLICTS: SelectOption<ResolveConflicts>[] = [
  {
    value: 'merge_time',
    label: 'At merge time',
    description: 'When the ticket is next to merge, PDT merges the base in and regenerates generated files; only real conflicts reach an agent.',
  },
  { value: 'immediately', label: 'Immediately', description: 'The agent is told as soon as its pull request conflicts.' },
];
const START_DELAYS: { value: string; label: string }[] = [
  { value: '0', label: 'None: at once' },
  { value: '30', label: '30 seconds' },
  { value: '60', label: '1 minute' },
  { value: '120', label: '2 minutes' },
  { value: '300', label: '5 minutes' },
  { value: '600', label: '10 minutes' },
  { value: '1800', label: '30 minutes' },
];
const NO_CAP = 'none';
const CAPS = [1, 2, 3, 4, 5, 6, 8, 10];

/**
 * The project's policies, in three groups (PDT-850): merging (who may merge, a person's approval or green CI first
 * (PDT-151), conflicts), starting work (the cap on running tickets, auto-start and its quiet period, hot areas), and
 * what agents do without asking (the PM, PDT-81; documents; triage). Merge and Start enforce them, whatever a workflow
 * says. Each saves at once; each row's help is one line, and a choice's meaning is in its option's description.
 */
function Pipeline({ project, settings, personal }: { project: Project; settings: ProjectSettingsView | undefined; personal: boolean }) {
  const save = useSaveProjectSettings(project, settings);
  const set = (p: Partial<ProjectSettingsInput>) => save.mutateAsync(p);
  const p = settings?.policy;
  const cap = p?.maxRunningAttempts ? String(p.maxRunningAttempts) : NO_CAP;
  return (
    <>
      <Section
        label="Pipeline and policies"
        description="What workflows and agents may do here. Merge and Start keep to these whatever a workflow asks."
      />
      {!personal && (
        <Section label="Merging">
          <AutoSaveRow label="Who may merge" description="Who can merge this project's pull requests: you only, or also workflows and agents.">
            {(track) => (
              <Select<MergeBy>
                aria-label="Who may merge"
                className="w-72 max-w-full"
                options={MERGE_BY}
                value={p?.mergeBy ?? 'agents'}
                disabled={!settings}
                onChange={(m) => void track(set({ mergeBy: m }))}
              />
            )}
          </AutoSaveRow>
          <AutoSaveRow
            label="A person approves before an automated merge"
            description="An automated merge waits until you approve the branch's current head, in Changes or with Accept in the Inbox."
          >
            {(track) => (
              <Switch
                aria-label="A person approves before an automated merge"
                checked={p?.requireApproval ?? false}
                disabled={!settings || save.isPending}
                onChange={(on) => void track(set({ requireApproval: on }))}
              />
            )}
          </AutoSaveRow>
          {p?.requireApproval && (
            <SettingsRow
              label="Labels that merge without approval"
              description="A ticket with any of these labels may merge automatically without it. Comma-separated."
            >
              <AutoSaveText
                aria-label="Labels that merge without approval"
                className="w-72 max-w-full"
                placeholder="e.g. automerge"
                value={(p.approvalExemptLabels ?? []).join(', ')}
                disabled={!settings}
                onSave={(text) => set({ approvalExemptLabels: text.split(',').map((l) => l.trim()).filter(Boolean) })}
              />
            </SettingsRow>
          )}
          <AutoSaveRow
            label="An automated merge waits for green CI"
            description="A failure goes back to the coder. A repository without CI merges at once."
          >
            {(track) => (
              <Switch
                aria-label="An automated merge waits for green CI"
                checked={p?.requireGreenCi ?? true}
                disabled={!settings || save.isPending}
                onChange={(on) => void track(set({ requireGreenCi: on }))}
              />
            )}
          </AutoSaveRow>
          <AutoSaveRow
            label="When to resolve conflicts"
            description="When an agent is told that its pull request conflicts with the base branch."
          >
            {(track) => (
              <Select<ResolveConflicts>
                aria-label="When to resolve conflicts"
                className="w-56 max-w-full"
                options={RESOLVE_CONFLICTS}
                value={p?.resolveConflicts ?? 'merge_time'}
                disabled={!settings}
                onChange={(v) => void track(set({ resolveConflicts: v }))}
              />
            )}
          </AutoSaveRow>
        </Section>
      )}
      <Section
        label="Starting work"
        description="Auto-start is the built-in Pick up tickets workflow; edit or copy it in Workflows to pick up tickets your own way."
      >
        <AutoSaveRow
          label="Running tickets at once"
          description="Every ticket with an active attempt counts. Start asks before going over it; auto-start never does."
        >
          {(track) => (
            <Select<string>
              aria-label="Running tickets at once"
              className="w-56 max-w-full"
              options={[{ value: NO_CAP, label: p?.autoStart && p.autoStart !== 'off' ? 'No cap (auto-start: 1)' : 'No cap' }, ...CAPS.map((n) => ({ value: String(n), label: String(n) }))]}
              value={cap}
              disabled={!settings}
              onChange={(v) => void track(set({ maxRunningAttempts: v === NO_CAP ? 0 : Number(v) }))}
            />
          )}
        </AutoSaveRow>
        <AutoSaveRow
          label="Auto-start"
          description="Starts tickets on its own while the project is under its cap, skipping blocked and conflicting ones."
        >
          {(track) => (
            <Select<AutoStart>
              aria-label="Auto-start"
              className="w-56 max-w-full"
              options={AUTO_START}
              value={p?.autoStart ?? 'off'}
              disabled={!settings}
              onChange={(a) => void track(set({ autoStart: a }))}
            />
          )}
        </AutoSaveRow>
        {p && p.autoStart !== 'off' && (
          <AutoSaveRow
            label="Auto-start picks by"
            description="Which ticket goes first. To do tickets always come before Ready ones."
          >
            {(track) => (
              <Select<AutoStartOrder>
                aria-label="Auto-start picks by"
                className="w-56 max-w-full"
                options={AUTO_START_ORDER}
                value={p.autoStartOrder}
                disabled={!settings}
                onChange={(o) => void track(set({ autoStartOrder: o }))}
              />
            )}
          </AutoSaveRow>
        )}
        {p && p.autoStart !== 'off' && (
          <AutoSaveRow
            label="Quiet period before auto-start"
            description="Auto-start waits until a ticket has gone this long unchanged, so blockers linked late count. Start never waits."
          >
            {(track) => (
              <Select<string>
                aria-label="Quiet period before auto-start"
                className="w-56 max-w-full"
                options={START_DELAYS.some((d) => d.value === String(p.startDelaySeconds))
                  ? START_DELAYS
                  : [...START_DELAYS, { value: String(p.startDelaySeconds), label: `${p.startDelaySeconds} seconds` }]}
                value={String(p.startDelaySeconds)}
                disabled={!settings}
                onChange={(v) => void track(set({ startDelaySeconds: Number(v) }))}
              />
            )}
          </AutoSaveRow>
        )}
        <AutoSaveRow
          label="Hot areas"
          description="Areas where two tickets in flight often collide. Auto-start runs one ticket at a time in each, and the others show why they wait."
        >
          {(track) => (
            <div className="w-72 max-w-full">
              <AreasEditor
                projectId={project.id}
                areas={p?.hotAreas ?? []}
                disabled={!settings}
                onChange={(a) => void track(set({ hotAreas: a }))}
              />
            </div>
          )}
        </AutoSaveRow>
        {p && (p.hotAreas ?? []).length > 0 && (
          <AutoSaveRow
            label="Tickets without areas run alongside hot ones"
            description="A ticket without areas may touch anything. Off: it waits while a hot area's ticket is in flight, and the other way round."
          >
            {(track) => (
              <Switch
                aria-label="Tickets without areas run alongside hot ones"
                checked={p.untaggedAlongsideHot ?? true}
                disabled={save.isPending}
                onChange={(on) => void track(set({ untaggedAlongsideHot: on }))}
              />
            )}
          </AutoSaveRow>
        )}
      </Section>
      <Section label="Without asking" description="What agents may do before you confirm it.">
        <AutoSaveRow
          label="The PM acts without asking"
          description="The PM creates and edits this project's tickets and messages its sessions. Off: you confirm each change."
        >
          {(track) => (
            <Switch
              aria-label="The PM acts without asking"
              checked={p?.pmActs ?? false}
              disabled={!settings || save.isPending}
              onChange={(on) => void track(set({ pmActs: on }))}
            />
          )}
        </AutoSaveRow>
        <AutoSaveRow
          label="Agents change documents without asking"
          description="Agents other than the PM create, edit and link documents. Replying to or resolving comments always asks."
        >
          {(track) => (
            <Select<AgentDocuments>
              aria-label="Agents change documents without asking"
              className="w-56 max-w-full"
              options={AGENT_DOCUMENTS}
              value={p?.agentDocuments ?? 'off'}
              disabled={!settings}
              onChange={(v) => void track(set({ agentDocuments: v }))}
            />
          )}
        </AutoSaveRow>
        <AutoSaveRow
          label="Triaged tickets"
          description="Where a ticket that triage drafts from an issue waits for you."
        >
          {(track) => (
            <Select<TriageApproval>
              aria-label="Triaged tickets"
              className="w-56 max-w-full"
              options={TRIAGE_APPROVAL}
              value={p?.triageApproval ?? 'inbox'}
              disabled={!settings}
              onChange={(t) => void track(set({ triageApproval: t }))}
            />
          )}
        </AutoSaveRow>
      </Section>
    </>
  );
}

/** An integration's stored settings as the form's text (a field with a default shows it until set). */
function integrationText(schema: ProjectSettingsSchema, stored: Record<string, unknown> | undefined): Record<string, string> {
  const text: Record<string, string> = { connection: typeof stored?.connection === 'string' ? stored.connection : '' };
  for (const f of schema.fields) text[f.key] = stored && f.key in stored ? fieldText(f, stored[f.key]) : f.default ?? '';
  return text;
}

/** The settings the form's text makes: every field sent, so an emptied one is cleared (or takes its default). */
function integrationInput(schema: ProjectSettingsSchema, text: Record<string, string>): Record<string, unknown> {
  const out: Record<string, unknown> = { connection: text.connection ?? '' };
  for (const f of schema.fields) {
    const t = text[f.key] ?? '';
    out[f.key] = f.type === 'lines' ? t.split('\n').map((l) => l.trim()).filter(Boolean) : t.trim();
  }
  return out;
}

/**
 * The project's integrations (PDT-174): each integration that a project links to declares its connection kind and
 * fields, and its part of the page is made from them (a tracker's issues and Done, a CI's pipelines). Kept on this
 * host, never in the repository. Each field saves as it changes (PDT-231): a connection or choice at once, text on
 * blur or Enter.
 */
function Integrations({ project, settings, schemas }: { project: Project; settings: ProjectSettingsView | undefined; schemas: ProjectSettingsSchema[] }) {
  const save = useSaveProjectSettings(project, settings);
  const stored = (id: string) => settings?.integrations?.[id];
  /** Saves the integration's settings with one field changed (every field is sent, so the rest stay as they are). */
  const saveField = (s: ProjectSettingsSchema, key: string, value: string) =>
    save.mutateAsync({ integrations: { [s.integration]: integrationInput(s, { ...integrationText(s, stored(s.integration)), [key]: value }) } });
  return (
    <Section
      label="Plugins"
      description="Link this project to the services its issues and CI live in. Kept on this host, never written to the repository."
    >
      {schemas.length === 0 && (
        <EmptyState action={<Button size="sm" variant="secondary" onClick={() => openSettings({ kind: 'plugins', id: null })}>Open Plugins</Button>}>
          No plugin that links to projects is on. Jira and Buildkite can link this project to their issues and CI.
        </EmptyState>
      )}
      {schemas.map((s) => {
        const text = integrationText(s, stored(s.integration));
        return (
          <Fragment key={s.integration}>
            <AutoSaveRow label={s.label} description={s.description}>
              {(track) => (
                <div className="flex w-80 max-w-full flex-col gap-1">
                  <ConnectionPicker kind={s.connectionKind} label={`${s.label} connection`} value={text.connection ?? ''} disabled={!settings}
                    onChange={(c) => void track(saveField(s, 'connection', c))} />
                  {stored(s.integration) && (
                    <Button size="sm" variant="secondary" onClick={() => void track(save.mutateAsync({ integrations: { [s.integration]: null } }))}>Unlink {s.label}</Button>
                  )}
                </div>
              )}
            </AutoSaveRow>
            {text.connection && s.fields.filter((f) => fieldShown(f, text)).map((f) =>
              f.type === 'choice' ? (
                <AutoSaveRow key={f.key} label={f.label} description={f.hint}>
                  {(track) => (
                    <Select<string> aria-label={f.label} className="w-56 max-w-full" options={f.options ?? []} value={text[f.key] ?? ''}
                      onChange={(v) => void track(saveField(s, f.key, v))} />
                  )}
                </AutoSaveRow>
              ) : (
                <SettingsRow key={f.key} label={f.label} description={f.hint}>
                  <AutoSaveText
                    multiline={f.type === 'lines'}
                    mono={f.type === 'lines'}
                    rows={3}
                    aria-label={f.label}
                    className="w-80 max-w-full"
                    placeholder={f.placeholder ?? undefined}
                    value={text[f.key] ?? ''}
                    onSave={(v) => saveField(s, f.key, v)}
                  />
                </SettingsRow>
              ),
            )}
          </Fragment>
        );
      })}
    </Section>
  );
}

/** Sections written for a newer version are skipped, not refused; name them so a missing feature is not a mystery. */
/** Where the local forge's merges go (PDT-245): only the base here, or pushed on to a remote. */
function LocalForgeRow({ push }: { push: PushDef | null }) {
  return push ? (
    <SettingsRow
      label="Local forge"
      description={`PDT merges each ticket into its base once CI passes, then pushes the base to this remote with your own git credentials.${push.branches ? ' Ticket branches are pushed too.' : ''}`}
    >
      <span className="font-mono text-xs text-muted-foreground">{push.remote}</span>
    </SettingsRow>
  ) : (
    <SettingsRow label="Local forge" description="PDT merges each ticket into its base once CI passes.">
      <span className="text-xs text-muted-foreground">Pushes nowhere ([push] remote names a remote)</span>
    </SettingsRow>
  );
}

function ignoredNote(ignored: string[] | undefined): string | null {
  if (!ignored?.length) return null;
  const names = ignored.map((s) => `[${s}]`).join(', ');
  return ignored.length === 1
    ? `Skipped ${names}: this version does not know that section.`
    : `Skipped ${names}: this version does not know those sections.`;
}
