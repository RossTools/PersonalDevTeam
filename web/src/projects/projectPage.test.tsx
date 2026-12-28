import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Project } from '../api/gen/Project';
import { githubLinks, renderWithQuery, Reply, stubApi, type Call } from '../test-utils';
import { projectSections } from '../common/settingsSections';
import { AddProjectDialog } from './AddProjectDialog';
import { ProjectPage } from './ProjectPage';
import { projectKeys } from './queries';

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const project: Project = { id: 'p', name: 'PDT', repoPath: '/r', baseBranch: 'main', createdAt: 1, key: 'PDT', forge: githubLinks('o/pdt'), kind: 'repo' };
const wt = (id: string, branch: string, missing = false) => ({ id, projectId: 'p', branch, path: `/r/.worktrees/${branch}`, baseCommit: 'x', createdAt: 1, missing });
const base = {
  'GET /api/projects/p/worktrees': [wt('w1', 'feature/x'), wt('w2', 'old', true)],
  'GET /api/projects/p/settings': { runOverrides: null, agentCredentials: null },
  'GET /api/projects/p/run-config': { file: null, filePath: null, error: null, effective: null },
  'GET /api/projects/p/branches': [{ name: 'main', local: true }, { name: 'release', local: false }],
};

/** Remove… is in the worktree row's ⋯ menu. */
async function removeFrom(row: HTMLElement, branch: string) {
  await userEvent.click(within(row).getByRole('button', { name: `More actions for ${branch}` }));
  await userEvent.click(await screen.findByRole('menuitem', { name: 'Remove…' }));
}

describe('ProjectPage', () => {
  it('saves the name and key as they are left, and follows the new key', async () => {
    const onKeyChange = vi.fn();
    const calls = stubApi({ ...base, 'PATCH /api/projects/p': (c: Call) => ({ ...project, ...(c.body as object), key: 'CORE' }) });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} onKeyChange={onKeyChange} />);
    const form = screen.getByRole('region', { name: 'General' });
    expect(within(form).queryByRole('button', { name: 'Save' })).toBeNull();
    const key = within(form).getByRole('textbox', { name: 'Project key' });
    await userEvent.clear(key);
    await userEvent.type(key, 'core{Enter}');
    await waitFor(() => expect(calls).toContainEqual({ method: 'PATCH', path: '/api/projects/p', body: { key: 'core' } }));
    expect(await within(form).findByRole('status')).toHaveTextContent('Saved');
    await waitFor(() => expect(onKeyChange).toHaveBeenCalledWith('CORE'));
    expect(screen.getByRole('link', { name: /o\/pdt on GitHub/ })).toHaveAttribute('href', 'https://github.com/o/pdt');
  });

  it('saves the name on blur, and nothing when it did not change', async () => {
    const calls = stubApi({ ...base, 'PATCH /api/projects/p': (c: Call) => ({ ...project, ...(c.body as object) }) });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} />);
    const name = screen.getByRole('textbox', { name: 'Project name' });
    await userEvent.click(name);
    await userEvent.tab();
    expect(calls.some((c) => c.method === 'PATCH')).toBe(false);
    await userEvent.type(name, ' Core');
    await userEvent.tab();
    await waitFor(() => expect(calls).toContainEqual({ method: 'PATCH', path: '/api/projects/p', body: { name: 'PDT Core' } }));
  });

  it('changes the base branch to a local or origin branch at once', async () => {
    const calls = stubApi({ ...base, 'PATCH /api/projects/p': { ...project, baseBranch: 'release' } });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} />);
    const form = screen.getByRole('region', { name: 'General' });
    await userEvent.click(within(form).getByRole('button', { name: /Base branch/ }));
    await userEvent.click(await screen.findByRole('option', { name: 'release (origin)' }));
    await waitFor(() => expect(calls).toContainEqual({ method: 'PATCH', path: '/api/projects/p', body: { baseBranch: 'release' } }));
    expect(await within(form).findByRole('status')).toHaveTextContent('Saved');
  });

  it('shows why saving the key failed, and keeps what was typed', async () => {
    stubApi({ ...base, 'PATCH /api/projects/p': new Reply(409, { code: 'key_taken', message: 'the key CORE is taken' }) });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} />);
    const form = screen.getByRole('region', { name: 'General' });
    const key = within(form).getByRole('textbox', { name: 'Project key' });
    await userEvent.clear(key);
    await userEvent.type(key, 'core{Enter}');
    expect(await within(form).findByRole('alert')).toHaveTextContent('the key CORE is taken');
    expect(key).toHaveValue('core');
  });

  it('links worktrees to GitHub and removes one, confirming again when it has uncommitted changes', async () => {
    let first = true;
    const calls = stubApi({
      ...base,
      'DELETE /api/worktrees/w1?force=false&deleteBranch=true': () => (first ? ((first = false), new Reply(409, { code: 'worktree_dirty', message: 'dirty' })) : undefined),
      'DELETE /api/worktrees/w1?force=true&deleteBranch=true': undefined,
    });
    const open = vi.spyOn(window, 'open').mockReturnValue(null);
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} section="worktrees" />);
    const list = await screen.findByRole('region', { name: 'Worktrees' });
    const row = (await within(list).findByText('feature/x')).closest('li')!;
    await userEvent.click(within(row).getByRole('button', { name: 'Branch feature/x' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Open PR' }));
    expect(open).toHaveBeenCalledWith('https://github.com/o/pdt/compare/main...feature/x?expand=1', '_blank', 'noopener,noreferrer');
    await removeFrom(row, 'feature/x');
    const ask = await screen.findByRole('alertdialog', { name: 'Remove worktree feature/x?' });
    await userEvent.click(within(ask).getByRole('checkbox', { name: 'Also delete the branch' }));
    await userEvent.click(within(ask).getByRole('button', { name: 'Remove worktree' }));
    const again = await screen.findByRole('alertdialog', { name: 'feature/x has uncommitted changes' });
    expect(again).toHaveTextContent(/Removing it discards them/);
    expect(within(again).getByRole('checkbox', { name: 'Also delete the branch' })).toBeChecked();
    await userEvent.click(within(again).getByRole('button', { name: 'Remove anyway' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/api/worktrees/w1?force=true&deleteBranch=true')).toBe(true));
  });

  it('asks again before deleting a branch whose commits are nowhere else, and can keep the branch', async () => {
    const calls = stubApi({
      ...base,
      'DELETE /api/worktrees/w1?force=false&deleteBranch=true': new Reply(409, { code: 'branch_unpushed', message: 'unpushed' }),
      'DELETE /api/worktrees/w1?force=false&deleteBranch=true&forceBranch=true': undefined,
      'DELETE /api/worktrees/w1?force=false&deleteBranch=false': undefined,
    });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} section="worktrees" />);
    const row = (await screen.findByText('feature/x')).closest('li')!;
    const removeDeletingBranch = async () => {
      await removeFrom(row, 'feature/x');
      const ask = await screen.findByRole('alertdialog', { name: 'Remove worktree feature/x?' });
      await userEvent.click(within(ask).getByRole('checkbox', { name: 'Also delete the branch' }));
      await userEvent.click(within(ask).getByRole('button', { name: 'Remove worktree' }));
      const again = await screen.findByRole('alertdialog', { name: 'feature/x has commits nowhere else' });
      expect(again).toHaveTextContent(/Deleting it loses them/);
      expect(within(again).getByRole('checkbox', { name: 'Also delete the branch' })).toBeChecked();
      return again;
    };
    // Confirmed: the branch goes too.
    await userEvent.click(within(await removeDeletingBranch()).getByRole('button', { name: 'Remove worktree' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/api/worktrees/w1?force=false&deleteBranch=true&forceBranch=true')).toBe(true));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    // Unticked: only the worktree goes.
    const again = await removeDeletingBranch();
    await userEvent.click(within(again).getByRole('checkbox', { name: 'Also delete the branch' }));
    await userEvent.click(within(again).getByRole('button', { name: 'Remove worktree' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/api/worktrees/w1?force=false&deleteBranch=false')).toBe(true));
  });

  it('moves focus to the next worktree once Remove… or Forget takes its row away, else to the Worktrees heading (PDT-1005)', async () => {
    let left = [wt('w1', 'feature/x'), wt('w2', 'old', true)];
    stubApi({
      ...base,
      'GET /api/projects/p/worktrees': () => left,
      'DELETE /api/worktrees/w1?force=false&deleteBranch=false': () => { left = [wt('w2', 'old', true)]; },
      'DELETE /api/worktrees/w2?force=false&deleteBranch=false': () => { left = []; },
    });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} section="worktrees" />);
    const row = (await screen.findByText('feature/x')).closest('li')!;
    await removeFrom(row, 'feature/x');
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Remove worktree' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'Forget' })).toHaveFocus());
    await userEvent.keyboard('{Enter}');
    await waitFor(() => expect(screen.getByRole('heading', { name: 'Worktrees' })).toHaveFocus());
  });

  it('lists a worktree on one row with its menu, and its cleanup settings in a card of their own', async () => {
    const storage = {
      disks: [], lowDiskGb: 20, criticalDiskGb: 5, autoStartPaused: false, pickupPause: null, measuring: false,
      projects: [{
        projectId: 'p', name: 'PDT', key: 'PDT', buildOutput: { paths: ['target'], detected: true, error: null },
        settings: { cleanAfterDays: 2, removeAfterDays: 0, wontDo: 'now', wontDoAfterDays: 7 }, total: 2048, build: 1024,
        worktrees: [{ id: 'w1', branch: 'feature/x', path: '/r/.worktrees/feature/x', missing: false,
          size: { total: 2048, build: 1024, uncommitted: false, unpushed: 0, neverPushed: false, measuredAt: 1 },
          ticket: { id: 't1', key: 'PDT-7', title: 'Login form', stage: 'in_progress', finished: false } }],
      }],
    };
    const calls = stubApi({ ...base, 'GET /api/storage?project=p': storage, 'POST /api/worktrees/w1/clean': { removed: ['target'], freed: 1024 } });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} section="worktrees" />);
    const list = await screen.findByRole('region', { name: 'Worktrees' });
    const cleanup = await screen.findByRole('region', { name: 'Automatic cleanup' });
    expect(within(cleanup).getByRole('textbox', { name: 'Clean build output after (days)' })).toHaveValue('2');
    expect(within(list).queryByText('Clean build output after')).toBeNull();
    const row = (await within(list).findByText('PDT-7')).closest('li')!;
    expect(row).toHaveTextContent('2.0 KB');
    expect(within(row).getByRole('button', { name: 'Review changes on feature/x' })).toBeInTheDocument();
    expect(within(row).queryByRole('button', { name: /Clean|Remove/ })).toBeNull();
    await userEvent.click(within(row).getByRole('button', { name: 'More actions for feature/x' }));
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Clean build output' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/worktrees/w1/clean')).toBe(true));
  });

  it('shows Cleaning… or Removing… on the row while it runs, with its menu entries disabled', async () => {
    let finishClean!: (v: unknown) => void;
    let finishRemove!: (v: unknown) => void;
    const calls = stubApi({
      ...base,
      'POST /api/worktrees/w1/clean': () => new Promise((r) => { finishClean = r; }),
      'DELETE /api/worktrees/w1': () => new Promise((r) => { finishRemove = r; }),
    });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} section="worktrees" />);
    const row = (await screen.findByText('feature/x')).closest('li')!;
    const menuItem = async (name: string) => {
      await userEvent.click(within(row).getByRole('button', { name: 'More actions for feature/x' }));
      return screen.findByRole('menuitem', { name });
    };
    await userEvent.click(await menuItem('Clean build output'));
    expect(await within(row).findByRole('status')).toHaveTextContent('Cleaning…');
    expect(await menuItem('Clean build output')).toHaveAttribute('aria-disabled', 'true');
    expect(screen.getByRole('menuitem', { name: 'Remove…' })).toHaveAttribute('aria-disabled', 'true');
    await userEvent.keyboard('{Escape}');
    finishClean({ removed: [], freed: 0 });
    await waitFor(() => expect(within(row).queryByRole('status')).toBeNull());
    expect(calls.filter((c) => c.path === '/api/worktrees/w1/clean')).toHaveLength(1);

    // Removing shows only once confirmed, not while the dialog asks.
    await userEvent.click(await menuItem('Remove…'));
    const ask = await screen.findByRole('alertdialog', { name: 'Remove worktree feature/x?' });
    expect(within(row).queryByRole('status')).toBeNull();
    await userEvent.click(within(ask).getByRole('button', { name: 'Remove worktree' }));
    expect(await within(row).findByRole('status')).toHaveTextContent('Removing…');
    expect(await menuItem('Remove…')).toHaveAttribute('aria-disabled', 'true');
    await userEvent.keyboard('{Escape}');
    finishRemove(undefined);
    await waitFor(() => expect(within(row).queryByRole('status')).toBeNull());
  });

  it('says how a project gets worktrees when it has none', async () => {
    stubApi({ ...base, 'GET /api/projects/p/worktrees': [] });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} section="worktrees" />);
    expect(await screen.findByText('No worktrees. Starting a ticket makes one.')).toBeInTheDocument();
  });

  it('removes nothing when either worktree confirmation is cancelled', async () => {
    const calls = stubApi({
      ...base,
      'DELETE /api/worktrees/w1?force=false&deleteBranch=false': new Reply(409, { code: 'worktree_dirty', message: 'dirty' }),
    });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} section="worktrees" />);
    const row = (await screen.findByText('feature/x')).closest('li')!;
    await removeFrom(row, 'feature/x');
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
    await removeFrom(row, 'feature/x');
    await userEvent.click(await screen.findByRole('button', { name: 'Remove worktree' }));
    const again = await screen.findByRole('alertdialog', { name: 'feature/x has uncommitted changes' });
    await userEvent.click(within(again).getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(calls.filter((c) => c.method === 'DELETE').map((c) => c.path)).toEqual(['/api/worktrees/w1?force=false&deleteBranch=false']);
  });

  it('forgets a missing worktree and removes the project after confirming', async () => {
    const onRemoved = vi.fn();
    const calls = stubApi({ ...base, 'DELETE /api/worktrees/w2?force=false&deleteBranch=false': undefined, 'DELETE /api/projects/p': undefined });
    const { unmount } = renderWithQuery(<ProjectPage project={project} onRemoved={onRemoved} section="worktrees" />);
    const row = (await screen.findByText('old')).closest('li')!;
    expect(row).toHaveTextContent('folder missing');
    await userEvent.click(within(row).getByRole('button', { name: 'Forget' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/api/worktrees/w2?force=false&deleteBranch=false')).toBe(true));
    unmount();
    renderWithQuery(<ProjectPage project={project} onRemoved={onRemoved} section="danger-zone" />);
    // Cancelling keeps the project.
    await userEvent.click(screen.getByRole('button', { name: 'Remove project…' }));
    await userEvent.click(within(await screen.findByRole('alertdialog', { name: 'Remove PDT?' })).getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(calls.some((c) => c.path === '/api/projects/p')).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Remove project…' }));
    const ask = await screen.findByRole('alertdialog', { name: 'Remove PDT?' });
    expect(ask).toHaveTextContent(/Files on disk stay/);
    // Removing waits for the project's name to be typed.
    expect(within(ask).getByRole('button', { name: 'Remove project' })).toBeDisabled();
    await userEvent.type(within(ask).getByRole('textbox', { name: 'Type PDT to confirm' }), 'PDT');
    await userEvent.click(within(ask).getByRole('button', { name: 'Remove project' }));
    await waitFor(() => expect(onRemoved).toHaveBeenCalled());
    expect(calls).toContainEqual({ method: 'DELETE', path: '/api/projects/p', body: undefined });
  });

  it('sets and clears the permission mode for workflow steps, sending the other settings back', async () => {
    const calls = stubApi({
      ...base,
      'GET /api/projects/p/settings': { runOverrides: 'x = 1', agentCredentials: 'subscription', agentPermissionMode: null },
      'PUT /api/projects/p/settings': (c: Call) => ({ runOverrides: 'x = 1', agentCredentials: 'subscription', ...(c.body as object) }),
    });
    renderWithQuery(<ProjectPage project={project} onRemoved={() => {}} section="agents" />);
    const trigger = await screen.findByRole('button', { name: /Agent permission mode for workflow steps/ });
    await waitFor(() => expect(trigger).toBeEnabled());
    await userEvent.click(trigger);
    await userEvent.click(await screen.findByRole('option', { name: 'Plan' }));
    await waitFor(() => expect(calls).toContainEqual({
      method: 'PUT', path: '/api/projects/p/settings', body: { agentCredentials: 'subscription', runOverrides: 'x = 1', agentPermissionMode: 'plan' },
    }));
    await userEvent.click(screen.getByRole('button', { name: /Agent permission mode for workflow steps/ }));
    await userEvent.click(await screen.findByRole('option', { name: /^None/ }));
    await waitFor(() => expect(calls.filter((c) => c.method === 'PUT').at(-1)?.body).toMatchObject({ agentPermissionMode: '' }));
  });

  it('shows a Personal project as a folder, with no base branch, worktrees, runs or merging', async () => {
    const personal: Project = { ...project, kind: 'personal', baseBranch: '', forge: null, repoPath: '/data/personal/p' };
    const calls = stubApi(base);
    const { unmount } = renderWithQuery(<ProjectPage project={personal} onRemoved={() => {}} />);
    const form = screen.getByRole('region', { name: 'General' });
    expect(within(form).getByText(/Personal project \(no repository\)/)).toBeInTheDocument();
    // The folder's last part stays whole; the full path is in the tooltip, with Copy.
    expect(within(form).getByTitle('/data/personal/p')).toHaveTextContent('/data/personal/p');
    expect(within(form).getByText('/p')).toHaveClass('shrink-0');
    expect(within(form).getByRole('button', { name: 'Copy the path' })).toBeInTheDocument();
    expect(within(form).queryByRole('button', { name: /Base branch/ })).toBeNull();
    unmount();
    // On a phone its list of sections has no worktrees, runs or review.
    renderWithQuery(<ProjectPage project={personal} onRemoved={() => {}} drill />);
    const sections = screen.getByRole('grid', { name: 'Sections' });
    expect(within(sections).queryByText('Worktrees')).toBeNull();
    expect(within(sections).queryByText('Runs on this host')).toBeNull();
    expect(within(sections).queryByText('Review')).toBeNull();
    expect(within(sections).getByText('Agents')).toBeInTheDocument();
    expect(calls.some((c) => c.path.includes('/branches') || c.path.includes('/worktrees') || c.path.includes('/run-config'))).toBe(false);
  });
  it('lists every section it shows in the settings sidebar and search, in the same order', () => {
    stubApi(base);
    for (const p of [project, { ...project, kind: 'personal' } satisfies Project]) {
      const { unmount } = renderWithQuery(<ProjectPage project={p} onRemoved={() => {}} drill />);
      const shown = within(screen.getByRole('grid', { name: 'Sections' })).getAllByRole('row').map((r) => r.textContent);
      expect(shown).toEqual(projectSections(p.kind).map((s) => s.label));
      unmount();
    }
  });
});

describe('AddProjectDialog', () => {
  it('ends with Cancel then the action in its footer, as every create dialog does', async () => {
    stubApi({ 'GET /api/host/settings': { settings: {}, projectsDir: '/w', ownerFromEnv: null, tokenPresent: false, tokenError: null, remote: { active: true } } });
    const onClose = vi.fn();
    renderWithQuery(<AddProjectDialog onClose={onClose} onAdded={() => {}} />);
    const form = screen.getByRole('form', { name: 'Add project' });
    const footer = (name: string) => {
      const b = screen.getByRole('button', { name });
      expect(form).not.toContainElement(b);
      return [...b.parentElement!.querySelectorAll('button')].map((x) => x.textContent);
    };
    expect(footer('Add project')).toEqual(['Cancel', 'Add project']);
    await userEvent.click(screen.getByRole('radio', { name: 'Clone a URL' }));
    expect(footer('Clone and add')).toEqual(['Cancel', 'Clone and add']);
    await userEvent.click(screen.getByRole('radio', { name: 'Join a remote' }));
    await waitFor(() => expect(footer('Join project')).toEqual(['Cancel', 'Join project']));
    await userEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(onClose).toHaveBeenCalled();
  });

  it('adds a Personal project with a name and key only', async () => {
    const calls = stubApi({
      'GET /api/host/settings': { settings: {}, projectsDir: '/home/me/work', ownerFromEnv: null, tokenPresent: false, tokenError: null, remote: {} },
      'POST /api/projects': { ...project, id: 'n', kind: 'personal' },
    });
    renderWithQuery(<AddProjectDialog onClose={() => {}} onAdded={() => {}} />);
    await userEvent.click(screen.getByRole('radio', { name: 'Personal' }));
    expect(screen.queryByText('Repository path')).toBeNull();
    await userEvent.type(screen.getByLabelText('Name'), 'Errands');
    await userEvent.type(screen.getByLabelText('Key'), 'err');
    await userEvent.click(screen.getByRole('button', { name: 'Add project' }));
    await waitFor(() => expect(calls).toContainEqual({ method: 'POST', path: '/api/projects', body: { name: 'Errands', repoPath: '', kind: 'personal', key: 'err' } }));
  });

  it('clones a URL into the Projects folder by default', async () => {
    const onAdded = vi.fn();
    let clones: unknown[] = [];
    const calls = stubApi({
      'GET /api/host/settings': { settings: {}, projectsDir: '/home/me/work', ownerFromEnv: null, tokenPresent: false, tokenError: null, remote: {} },
      'GET /api/projects/clones': () => clones,
      'POST /api/projects/clone': (c) => {
        clones = [{ id: (c.body as { id: string }).id, url: 'u', dest: '/home/me/work/r', name: 'r', progress: '', startedAt: 1, result: { ok: true, projectId: 'n', finishedAt: 2 } }];
        return { ...project, id: 'n' };
      },
    });
    renderWithQuery(<AddProjectDialog onClose={() => {}} onAdded={onAdded} />);
    await userEvent.click(screen.getByRole('radio', { name: 'Clone a URL' }));
    expect(await screen.findByPlaceholderText('/home/me/work')).toBeInTheDocument();
    await userEvent.type(screen.getByLabelText('Repository URL'), 'https://github.com/o/r');
    await userEvent.type(screen.getByLabelText('Key'), 'rr');
    await userEvent.click(screen.getByRole('button', { name: 'Clone and add' }));
    await waitFor(() => expect(calls).toContainEqual({ method: 'POST', path: '/api/projects/clone', body: { url: 'https://github.com/o/r', key: 'rr', id: expect.any(String) } }));
    expect(onAdded).toHaveBeenCalledWith(expect.objectContaining({ id: 'n' }));
    // Its result on the list is the request's own: dismissed once listed, never shown twice.
    const id = (calls.find((c) => c.path === '/api/projects/clone')?.body as { id: string }).id;
    await waitFor(() => expect(calls).toContainEqual(expect.objectContaining({ method: 'DELETE', path: `/api/projects/clones/${id}` })));
    expect(screen.queryByText('Cloned and added r')).toBeNull();
  });

  it('never cancels its clone when something between answers for pdtd, and shows how it ended', async () => {
    let clones: unknown[] = [];
    let id = '';
    const calls = stubApi({
      'GET /api/host/settings': { settings: {}, projectsDir: '/w', ownerFromEnv: null, tokenPresent: false, tokenError: null, remote: {} },
      'GET /api/projects/clones': () => clones,
      // A proxy times the long request out while pdtd's clone goes on.
      'POST /api/projects/clone': (c) => {
        id = (c.body as { id: string }).id;
        clones = [{ id, url: 'u', dest: '/w/r', name: 'r', progress: 'Receiving objects:  5%', startedAt: 1 }];
        return new Reply(504, { code: 'http_error', message: 'Gateway Timeout' });
      },
    });
    const { qc } = renderWithQuery(<AddProjectDialog onClose={() => {}} onAdded={() => {}} mode="clone" />);
    await userEvent.type(screen.getByLabelText('Repository URL'), 'https://github.com/o/r');
    await userEvent.click(screen.getByRole('button', { name: 'Clone and add' }));
    await screen.findByText('Gateway Timeout');
    await qc.invalidateQueries({ queryKey: projectKeys.clones });
    await screen.findByRole('group', { name: 'Cloning r' });
    clones = [{ id, url: 'u', dest: '/w/r', name: 'r', progress: '', startedAt: 1, result: { ok: true, projectId: 'p', finishedAt: 2 } }];
    await qc.invalidateQueries({ queryKey: projectKeys.clones });
    expect(await screen.findByText('Cloned and added r')).toBeInTheDocument();
    expect(calls.filter((c) => c.method === 'DELETE')).toEqual([]);
  });

  it('shows how a clone ended for a page that reloaded meanwhile, and dismisses it', async () => {
    const calls = stubApi({
      'GET /api/host/settings': { settings: {}, projectsDir: '/w', ownerFromEnv: null, tokenPresent: false, tokenError: null, remote: {} },
      'GET /api/projects/clones': [
        { id: 'c1', url: 'u', dest: '/w/big', name: 'big', progress: '', startedAt: 1, result: { ok: false, error: { code: 'key_taken', message: 'another project already uses this key' }, finishedAt: 2 } },
        { id: 'c2', url: 'v', dest: '/w/small', name: 'small', progress: '', startedAt: 1, result: { ok: true, projectId: 'p2', finishedAt: 2 } },
      ],
      'DELETE /api/projects/clones/c1': undefined,
    });
    renderWithQuery(<AddProjectDialog onClose={() => {}} onAdded={() => {}} mode="clone" />);
    const failed = await screen.findByRole('alert');
    expect(failed).toHaveTextContent("Couldn't clone big");
    expect(failed).toHaveTextContent('another project already uses this key');
    expect(screen.getByText('Cloned and added small')).toBeInTheDocument();
    expect(screen.queryByRole('group', { name: 'Cloning big' })).toBeNull();
    await userEvent.click(within(failed).getByRole('button', { name: 'Dismiss' }));
    await waitFor(() => expect(calls).toContainEqual(expect.objectContaining({ method: 'DELETE', path: '/api/projects/clones/c1' })));
  });

  it('shows a clone under way with its progress, and cancels it', async () => {
    const calls = stubApi({
      'GET /api/host/settings': { settings: {}, projectsDir: '/home/me/work', ownerFromEnv: null, tokenPresent: false, tokenError: null, remote: {} },
      'GET /api/projects/clones': [{ id: 'c1', url: 'https://github.com/o/big', dest: '/home/me/work/big', name: 'big', progress: 'Receiving objects:  45% (450/1000)', startedAt: 1 }],
      'DELETE /api/projects/clones/c1': undefined,
    });
    renderWithQuery(<AddProjectDialog onClose={() => {}} onAdded={() => {}} mode="clone" />);
    const job = await screen.findByRole('group', { name: 'Cloning big' });
    expect(job).toHaveTextContent('/home/me/work/big');
    expect(job).toHaveTextContent('Receiving objects: 45% (450/1000)');
    await userEvent.click(within(job).getByRole('button', { name: 'Stop' }));
    await waitFor(() => expect(calls).toContainEqual(expect.objectContaining({ method: 'DELETE', path: '/api/projects/clones/c1' })));
  });

  it('refreshes the projects when a clone it showed is over', async () => {
    let clones: unknown[] = [{ id: 'c1', url: 'u', dest: '/w/big', name: 'big', progress: '', startedAt: 1 }];
    stubApi({
      'GET /api/host/settings': { settings: {}, projectsDir: '/w', ownerFromEnv: null, tokenPresent: false, tokenError: null, remote: {} },
      'GET /api/projects/clones': () => clones,
    });
    const { qc } = renderWithQuery(<AddProjectDialog onClose={() => {}} onAdded={() => {}} mode="clone" />);
    await screen.findByRole('group', { name: 'Cloning big' });
    const invalidate = vi.spyOn(qc, 'invalidateQueries');
    clones = [{ id: 'c1', url: 'u', dest: '/w/big', name: 'big', progress: '', startedAt: 1, result: { ok: true, projectId: 'p', finishedAt: 2 } }];
    await qc.invalidateQueries({ queryKey: projectKeys.clones });
    await waitFor(() => expect(invalidate).toHaveBeenCalledWith({ queryKey: projectKeys.all }));
  });
});
