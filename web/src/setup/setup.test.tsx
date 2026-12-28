import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { SetupView } from '../api/gen/SetupView';
import { forgeAccount, githubLogin, renderWithQuery, Reply, stubApi } from '../test-utils';
import { agentsSummary, firstOpenStep, foundAgents, SetupPage, type SetupPageProps } from './SetupPage';

afterEach(() => vi.unstubAllGlobals());

const tool = (found: boolean, path: string | null = null) => ({ found, ok: found, detail: '', path });
const checks = (o: { claude?: boolean; codex?: boolean; devin?: boolean; git?: boolean } = {}) => ({
  git: tool(o.git ?? true, '/usr/bin/git'),
  gitIdentity: tool(o.git ?? true),
  claude: tool(o.claude ?? true, '/u/.local/bin/claude'),
  codex: tool(o.codex ?? false),
  devin: tool(o.devin ?? false),
  tailscale: tool(false),
  acp: {},
  checkedAt: 1,
});

function view(o: Partial<Omit<SetupView, 'steps'>> & { steps?: Partial<SetupView['steps']> } = {}): SetupView {
  // Named already unless a test says otherwise: most tests are about the other steps.
  const steps = { name: 'done', agents: 'todo', github: 'todo', project: 'todo', defaultAgent: 'todo', permissions: 'todo', ...o.steps } as SetupView['steps'];
  return {
    state: { needed: true, dismissed: false, finished: false, githubSkipped: false, defaultAgentConfirmed: false, permissionsConfirmed: false },
    done: Object.values(steps).filter((s) => s !== 'todo').length,
    opensOnLaunch: true,
    defaultAgent: 'claude',
    ...o,
    steps,
  };
}

const notConnected = githubLogin();

function props(): SetupPageProps {
  return { onAddProject: vi.fn(), onBoard: vi.fn(), onPm: vi.fn(), onHostSettings: vi.fn(), onDismissed: vi.fn() };
}

function stub(v: SetupView, extra: Record<string, unknown> = {}) {
  return stubApi({
    'GET /api/host/setup': v,
    'GET /api/host/checks': checks(),
    'GET /api/forges/github/login': notConnected,
    'GET /api/projects': [],
    'GET /api/host/settings': { settings: { defaultAgent: 'claude' }, projectsDir: '/u/work', programs: [] },
    ...extra,
  });
}

const step = (name: string) => screen.findByRole('region', { name });

describe('Get started', () => {
  it('opens the first step not done', () => {
    expect(firstOpenStep(view())).toBe('agents');
    expect(firstOpenStep(view({ steps: { name: 'todo' } }))).toBe('name');
    expect(firstOpenStep(view({ steps: { agents: 'done', github: 'skipped' } }))).toBe('project');
    expect(firstOpenStep(view({ steps: { agents: 'done', github: 'done', project: 'done', defaultAgent: 'done' } }))).toBe('permissions');
    expect(firstOpenStep(view({ steps: { agents: 'done', github: 'done', project: 'done', defaultAgent: 'done', permissions: 'done' } }))).toBeNull();
    expect(foundAgents(checks({ codex: true }))).toEqual(['claude', 'codex']);
    expect(foundAgents(checks({ codex: true }), ['codex'])).toEqual(['claude']);
  });

  it('shows the progress and each step’s state, and lists git and the agents with their paths', async () => {
    stub(view({ steps: { agents: 'done', github: 'skipped' } }));
    renderWithQuery(<SetupPage {...props()} />);
    expect(await screen.findByRole('progressbar', { name: 'Setup progress' })).toHaveAttribute('aria-valuenow', '3');
    expect(screen.getByText('3 of 6')).toBeInTheDocument();
    expect(within(await step('Agents on this machine')).getByRole('img', { name: 'done' })).toBeInTheDocument();
    expect(within(await step('Connect GitHub')).getByRole('img', { name: 'skipped' })).toBeInTheDocument();
    expect(within(await step('Add a project')).getByRole('img', { name: 'to do' })).toBeInTheDocument();
    // The project step is open (the first not done); open the agents.
    const agents = await step('Agents on this machine');
    await userEvent.click(within(agents).getByRole('button', { expanded: false }));
    // Each path cuts in the middle (the folders shrink, the program's name stays), with the whole path in a tooltip.
    const claude = await within(agents).findByTitle('/u/.local/bin/claude');
    expect(claude).toHaveTextContent('/u/.local/bin/claude');
    expect(within(claude).getByText('/claude')).toHaveClass('shrink-0');
    expect(within(claude).getByText('/u/.local/bin')).toHaveClass('truncate');
    expect(claude.closest('td')).toHaveClass('w-full', 'max-w-0');
    expect(within(agents).getByTitle('/usr/bin/git')).toBeInTheDocument();
    const devin = within(agents).getByRole('row', { name: /Devin/ });
    expect(within(devin).getByRole('link', { name: /How to install/ })).toHaveAttribute('href', 'https://cli.devin.ai');
    expect(screen.queryByText(/You’re set up/)).not.toBeInTheDocument();
  });

  it('says how to set git’s name and email when it has none', async () => {
    stub(view(), { 'GET /api/host/checks': { ...checks(), gitIdentity: { found: true, ok: false, detail: 'no name or email set' } } });
    renderWithQuery(<SetupPage {...props()} />);
    const agents = await step('Agents on this machine');
    const alert = (await within(agents).findByText('git doesn’t know who you are')).closest<HTMLElement>('[role=status]')!;
    expect(within(alert).getByRole('group', { name: 'Set your git identity' })).toHaveTextContent('git config --global user.email "you@example.com"');
  });

  it('tells a found agent that is logged out from a ready one, with how to log in and the credentials setting', async () => {
    const loggedOut = { ...checks({ codex: true }), claude: { found: true, ok: false, detail: 'not logged in: run `claude` and log in', path: '/u/.local/bin/claude' } };
    expect(agentsSummary(loggedOut)).toBe('Found Codex, logged in. PDT needs at least one, and git.');
    expect(agentsSummary({ ...loggedOut, codex: { ...loggedOut.codex, ok: false } })).toMatch(/^Found Claude Code and Codex, but not logged in/);
    const p = props();
    stub(view(), {
      'GET /api/host/checks': loggedOut,
      'GET /api/host/settings': { settings: { defaultAgent: 'claude', agentCredentials: 'subscription' }, projectsDir: '/u/work', programs: [] },
    });
    renderWithQuery(<SetupPage {...p} />);
    const agents = await step('Agents on this machine');
    const claude = await within(agents).findByRole('row', { name: /Claude Code/ });
    expect(claude).toHaveTextContent('Not logged in');
    expect(within(agents).getByRole('row', { name: /Codex/ })).toHaveTextContent('Logged in');
    const hint = within(agents).getByText((_, el) => el?.tagName === 'P' && /^Claude Code: To log in/.test(el.textContent ?? ''));
    expect(hint).toHaveTextContent('ANTHROPIC_API_KEY');
    await userEvent.click(within(hint).getByRole('link', { name: 'Settings › This host › Agents' }));
    expect(p.onHostSettings).toHaveBeenCalledWith('agents');
  });

  it('says a found agent whose check did not finish couldn’t be checked, not that it is logged out', async () => {
    const timedOut = { found: true, ok: false, inconclusive: true, detail: 'could not check claude: timed out after 30 s', path: '/u/.local/bin/claude' };
    const c = { ...checks(), claude: timedOut };
    expect(agentsSummary(c)).toBe('Found Claude Code; PDT couldn’t confirm it’s logged in (the check didn’t finish). Check again.');
    // One logged in is enough: the summary names that one.
    expect(agentsSummary({ ...c, codex: tool(true) })).toBe('Found Codex, logged in. PDT needs at least one, and git.');
    stub(view(), { 'GET /api/host/checks': c });
    renderWithQuery(<SetupPage {...props()} />);
    const agents = await step('Agents on this machine');
    const claude = await within(agents).findByRole('row', { name: /Claude Code/ });
    expect(claude).toHaveTextContent('Couldn’t check');
    expect(agents).not.toHaveTextContent(/not logged in/i);
  });

  it('cuts a Windows path in the middle too, keeping the program\'s name', async () => {
    const win = 'C:\\Users\\me\\AppData\\Roaming\\npm\\claude.cmd';
    stub(view(), { 'GET /api/host/checks': { ...checks(), claude: tool(true, win) } });
    renderWithQuery(<SetupPage {...props()} />);
    const claude = await within(await step('Agents on this machine')).findByTitle(win);
    expect(within(claude).getByText('\\claude.cmd')).toHaveClass('shrink-0');
    expect(within(claude).getByText('~\\AppData\\Roaming\\npm')).toHaveClass('truncate');
  });

  it('saves an agent path set by hand, then checks again', async () => {
    const calls = stub(view(), {
      'PUT /api/host/settings': { settings: {}, projectsDir: null, programs: [] },
      'POST /api/host/checks/refresh': checks({ codex: true }),
    });
    renderWithQuery(<SetupPage {...props()} />);
    const agents = await step('Agents on this machine');
    await userEvent.click(within(agents).getByRole('button', { name: 'Set a path by hand…' }));
    await userEvent.click(within(within(agents).getByRole('form', { name: 'Agent program path' })).getByRole('button', { name: /Agent/ }));
    await userEvent.click(await screen.findByRole('option', { name: 'Codex' }));
    await userEvent.type(within(agents).getByRole('textbox', { name: 'Program path' }), '/opt/codex/bin/codex');
    await userEvent.click(within(agents).getByRole('button', { name: 'Save path' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/host/checks/refresh')).toBe(true));
    expect(calls.find((c) => c.method === 'PUT' && c.path === '/api/host/settings')?.body).toEqual({ codexProgram: '/opt/codex/bin/codex' });
  });

  it('skips GitHub, or shows the code to enter while connecting', async () => {
    const skipped = view({ steps: { agents: 'done', github: 'skipped' } });
    const calls = stub(view({ steps: { agents: 'done' } }), {
      'PUT /api/host/setup': skipped,
      'POST /api/forges/github/login/device': { ...notConnected, pending: { userCode: '4F2A-9C1D', verificationUri: 'https://github.com/login/device', expiresAt: 0 } },
    });
    renderWithQuery(<SetupPage {...props()} />);
    const gh = await step('Connect GitHub');
    expect(within(gh).getByText('Optional')).toBeInTheDocument();
    await userEvent.click(await within(gh).findByRole('button', { name: 'Connect GitHub' }));
    expect(await within(gh).findByText('4F2A-9C1D')).toBeInTheDocument();
    expect(within(gh).getByRole('link', { name: /github\.com\/login\/device/ })).toHaveAttribute('href', 'https://github.com/login/device');
    await userEvent.click(within(gh).getByRole('button', { name: 'Skip, my projects aren’t on GitHub' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT' && c.path === '/api/host/setup')?.body).toEqual({ githubSkipped: true }));
    expect(await within(await step('Connect GitHub')).findByText(/Skipped: projects without GitHub merge locally/)).toBeInTheDocument();
  });

  it('adds a project through the dialog, offering Clone from GitHub only when connected', async () => {
    const p = props();
    stub(view({ steps: { agents: 'done', github: 'done' } }), { 'GET /api/forges/github/login': githubLogin({ accounts: [forgeAccount('me')] }) });
    renderWithQuery(<SetupPage {...p} />);
    const proj = await step('Add a project');
    await userEvent.click(within(proj).getByRole('button', { name: 'Choose a folder…' }));
    expect(p.onAddProject).toHaveBeenCalledWith();
    await userEvent.click(await within(proj).findByRole('button', { name: 'Clone from GitHub…' }));
    expect(p.onAddProject).toHaveBeenCalledWith('clone');
    expect(await within(proj).findByText('/u/work')).toBeInTheDocument();
    await userEvent.click(within(proj).getByRole('link', { name: 'change' }));
    expect(p.onHostSettings).toHaveBeenCalledWith('projects-folder');
  });

  it('cuts a long project path in the step’s summary in the middle instead of running off the card', async () => {
    const repoPath = '/private/var/folders/xc/1dctjgbs0wzc9g83j2hjy3qc0000gn/T/scratch/7600/data/website/acme-shop';
    stub(view({ steps: { agents: 'done', github: 'done', project: 'done' } }), { 'GET /api/projects': [{ id: 'p1', name: 'Acme Shop', repoPath }] });
    renderWithQuery(<SetupPage {...props()} />);
    const path = await within(await step('Add a project')).findByTitle(repoPath);
    expect(path.closest('span.gap-1')?.parentElement).toHaveTextContent(`Acme Shop ·${repoPath}`);
    expect(within(path).getByText('/acme-shop')).toHaveClass('shrink-0');
    expect(within(path).getByText('/private/var/folders/xc/1dctjgbs0wzc9g83j2hjy3qc0000gn/T/scratch/7600/data/website')).toHaveClass('truncate');
  });

  it('hides Clone from GitHub while GitHub is not connected', async () => {
    stub(view({ steps: { agents: 'done', github: 'skipped' } }));
    renderWithQuery(<SetupPage {...props()} />);
    const proj = await step('Add a project');
    expect(within(proj).getByRole('button', { name: 'Choose a folder…' })).toBeInTheDocument();
    expect(within(proj).queryByRole('button', { name: 'Clone from GitHub…' })).not.toBeInTheDocument();
  });

  it('picks a default agent among the ones found', async () => {
    const calls = stub(view({ steps: { agents: 'done', github: 'done', project: 'done' } }), {
      'GET /api/host/checks': checks({ codex: true }),
      'PUT /api/host/settings': { settings: { defaultAgent: 'codex' }, projectsDir: null, programs: [] },
    });
    renderWithQuery(<SetupPage {...props()} />);
    const def = await step('Pick a default agent');
    const group = within(def).getByRole('radiogroup', { name: 'Default agent' });
    expect(await within(group).findByRole('radio', { name: /Devin/ })).toBeDisabled();
    expect(within(group).getByRole('radio', { name: /Claude Code/ })).toBeChecked();
    expect(within(def).queryByText(/No agent is installed yet/)).toBeNull();
    await userEvent.click(within(group).getByRole('radio', { name: /Codex/ }));
    await userEvent.click(within(def).getByRole('button', { name: 'Use Codex' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT' && c.path === '/api/host/settings')?.body).toEqual({ defaultAgent: 'codex' }));
  });

  it('says why no default agent can be picked when none is installed, and links to the agents step', async () => {
    stub(view({ steps: { agents: 'todo', github: 'done', project: 'done' } }), { 'GET /api/host/checks': checks({ claude: false }) });
    renderWithQuery(<SetupPage {...props()} />);
    const def = await step('Pick a default agent');
    await userEvent.click(within(def).getByRole('button', { expanded: false }));
    expect(await within(def).findByText(/No agent is installed yet/)).toBeInTheDocument();
    expect(within(def).getByRole('button', { name: 'Use Claude Code' })).toBeDisabled();
    await userEvent.click(within(def).getByText('Agents on this machine'));
    expect(within(await step('Agents on this machine')).getByRole('button', { expanded: true })).toBeInTheDocument();
  });

  it('says an installed agent is turned off, not missing, and links to where it is turned on', async () => {
    const p = props();
    stub(view({ steps: { agents: 'done', github: 'done', project: 'done' } }), {
      'GET /api/host/settings': { settings: { defaultAgent: 'claude', disabledAgents: ['claude'] }, projectsDir: '/u/work', programs: [] },
    });
    renderWithQuery(<SetupPage {...p} />);
    const def = await step('Pick a default agent');
    expect(await within(def).findByText(/Claude Code is installed but turned off\. Turn it on in/)).toBeInTheDocument();
    expect(within(def).queryByText(/No agent is installed yet/)).toBeNull();
    await userEvent.click(within(def).getByText('Settings › This host › Agents'));
    expect(p.onHostSettings).toHaveBeenCalledWith('agents');
  });

  it('says it couldn’t check when the checks fail, rather than nothing', async () => {
    stub(view({ steps: { agents: 'done', github: 'done', project: 'done' } }), {
      'GET /api/host/checks': new Reply(500, { code: 'internal', message: 'boom' }),
    });
    renderWithQuery(<SetupPage {...props()} />);
    const def = await step('Pick a default agent');
    expect(await within(def).findByText(/PDT couldn’t check which agents are installed/)).toBeInTheDocument();
    expect(within(def).queryByText(/No agent is installed yet|turned off/)).toBeNull();
  });

  it('counts an ACP agent found here: listed, in the summary, and offered as the default', async () => {
    const onlyAcp = { ...checks({ claude: false }), acp: { 'acp:omp': tool(true, '/u/bin/omp'), 'acp:cursor': tool(false) } };
    const acpAgents = [{ agent: 'acp:omp', label: 'OhMyPi' }, { agent: 'acp:cursor', label: 'Cursor' }];
    expect(foundAgents(onlyAcp)).toEqual(['acp:omp']);
    expect(foundAgents(onlyAcp, ['acp:omp'])).toEqual([]);
    // PDT can't tell whether an ACP agent is logged in: it is only found.
    expect(agentsSummary(onlyAcp, [], acpAgents as never)).toBe('Found OhMyPi. PDT needs at least one, and git.');
    expect(agentsSummary({ ...onlyAcp, codex: tool(true) }, [], acpAgents as never)).toBe('Found Codex, logged in, and OhMyPi. PDT needs at least one, and git.');
    expect(agentsSummary(checks({ claude: false }))).toMatch(/^No agent found yet\. PDT needs at least one \(Claude Code, Codex, Devin or an ACP agent/);
    const calls = stub(view({ steps: { agents: 'done', github: 'skipped', project: 'done' } }), {
      'GET /api/host/checks': onlyAcp,
      'GET /api/host/settings': { settings: { defaultAgent: 'claude' }, projectsDir: '/u/work', programs: [], acpAgents },
    });
    renderWithQuery(<SetupPage {...props()} />);
    const def = await step('Pick a default agent');
    const group = within(def).getByRole('radiogroup', { name: 'Default agent' });
    expect(await within(group).findByRole('radio', { name: /OhMyPi/ })).toBeChecked();
    await userEvent.click(within(def).getByRole('button', { name: 'Use OhMyPi' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT' && c.path === '/api/host/settings')?.body).toEqual({ defaultAgent: 'acp:omp' }));
    const agents = await step('Agents on this machine');
    await userEvent.click(within(agents).getByRole('button', { expanded: false }));
    expect(await within(agents).findByTitle('/u/bin/omp')).toBeInTheDocument();
    expect(within(agents).getByRole('row', { name: /OhMyPi/ })).toHaveTextContent(/Found$/);
    // One not found isn't listed.
    expect(within(agents).queryByRole('row', { name: /Cursor/ })).toBeNull();
  });

  it('picks tickets’ permission mode, Ask until the user picks another', async () => {
    const calls = stub(view({ steps: { agents: 'done', github: 'done', project: 'done', defaultAgent: 'done' } }), {
      'GET /api/host/settings': { settings: { defaultAgent: 'claude', ticketPermissionMode: 'ask' }, projectsDir: '/u/work', programs: [] },
      'PUT /api/host/settings': { settings: { defaultAgent: 'claude', ticketPermissionMode: 'bypass' }, projectsDir: null, programs: [] },
    });
    renderWithQuery(<SetupPage {...props()} />);
    const perms = await step('Choose tickets’ permissions');
    const group = within(perms).getByRole('radiogroup', { name: 'Ticket permissions' });
    expect(await within(group).findByRole('radio', { name: /^Ask/ })).toBeChecked();
    expect(within(group).queryByRole('radio', { name: /^Plan/ })).not.toBeInTheDocument();
    await userEvent.click(within(group).getByRole('radio', { name: /Bypass \(dangerous\)/ }));
    await userEvent.click(within(perms).getByRole('button', { name: 'Use Bypass (dangerous)' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT' && c.path === '/api/host/settings')?.body).toEqual({ ticketPermissionMode: 'bypass' }));
  });

  it('names the instance, starting from the name it goes by', async () => {
    const calls = stub(view({ steps: { name: 'todo' } }), {
      'GET /api/health': { instanceName: 'studio-mini' },
      'PUT /api/host/settings': { settings: { instanceName: 'studio' }, projectsDir: '/u/work', programs: [] },
    });
    renderWithQuery(<SetupPage {...props()} />);
    const name = await step('Name this instance');
    const input = await within(name).findByRole('textbox', { name: 'Instance name' });
    await waitFor(() => expect(input).toHaveValue('studio-mini'));
    await userEvent.clear(input);
    await userEvent.type(input, 'studio');
    await userEvent.click(within(name).getByRole('button', { name: 'Use this name' }));
    await waitFor(() => expect(calls).toContainEqual({ method: 'PUT', path: '/api/host/settings', body: { instanceName: 'studio' } }));
  });

  it('says so when every step is done, with the board and the PM', async () => {
    const p = props();
    stub(view({ steps: { agents: 'done', github: 'done', project: 'done', defaultAgent: 'done', permissions: 'done' } }));
    renderWithQuery(<SetupPage {...p} />);
    expect(await screen.findByText(/You’re set up/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Go to the board' }));
    await userEvent.click(screen.getByRole('button', { name: 'Open the PM' }));
    expect(p.onBoard).toHaveBeenCalled();
    expect(p.onPm).toHaveBeenCalled();
  });

  it('dismisses setup on the host', async () => {
    const p = props();
    const calls = stub(view(), { 'PUT /api/host/setup': view({ opensOnLaunch: false }) });
    renderWithQuery(<SetupPage {...p} />);
    expect(await screen.findByText(/Reopen this any time from Settings › This host › Checks/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Dismiss setup' }));
    await waitFor(() => expect(p.onDismissed).toHaveBeenCalled());
    expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({ dismissed: true });
  });
});
