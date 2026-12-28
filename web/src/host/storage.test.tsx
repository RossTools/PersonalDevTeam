import { cleanup, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { BuiltinSettingsView } from '../api/gen/BuiltinSettingsView';
import type { StorageView } from '../api/gen/StorageView';
import { atRisk, sizeText } from '../projects/worktreeStorage';
import { renderWithQuery, stubApi } from '../test-utils';
import { BuiltinSettingsBanner } from '../workflows/BuiltinSettingsBanner';
import { Storage } from './StorageSettings';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const GB = 1024 ** 3;
const defaults = { lowGb: 20, criticalGb: 5, pausePickup: true, cleanNow: true };
const cleanupView = (over: Partial<BuiltinSettingsView> = {}, values: Record<string, unknown> = {}): BuiltinSettingsView => ({
  workflowId: 'w9', name: 'Clean up storage', enabled: true, customized: false, params: [],
  values: { ...defaults, ...values }, defaults, channels: [], ...over,
});
const size = (over: object = {}) => ({ total: 4 * GB, build: 3 * GB, uncommitted: false, unpushed: 0, neverPushed: false, measuredAt: 1, ...over });

const view = (over: Partial<StorageView> = {}): StorageView => ({
  disks: [{ folders: ['/data', '/work/app'], labels: ['PDT data', 'App'], space: { free: 12 * GB, total: 500 * GB }, level: 'low' }],
  projects: [{
    projectId: 'p', name: 'App', key: 'APP',
    buildOutput: { paths: ['target', '**/node_modules'], detected: true, error: null },
    settings: { cleanAfterDays: 2, removeAfterDays: 0, wontDo: 'now', wontDoAfterDays: 7 },
    total: 4 * GB, build: 3 * GB,
    worktrees: [
      { id: 'w1', branch: 'pdt-APP-1-x', path: '/work/app/.worktrees/a', missing: false, size: size(),
        ticket: { id: 't1', key: 'APP-1', title: 'Finished work', stage: 'done', finished: true } },
      { id: 'w2', branch: 'pdt-APP-2-y', path: '/work/app/.worktrees/b', missing: false, size: null,
        ticket: { id: 't2', key: 'APP-2', title: 'Ongoing', stage: 'in_progress', finished: false } },
    ],
  }],
  lowDiskGb: 20, criticalDiskGb: 5, autoStartPaused: false, pickupPause: null, measuring: false,
  ...over,
});

describe('worktree sizes', () => {
  it('says sizes and what would be lost for people', () => {
    expect(sizeText(size())).toBe('4.0 GB, 3.0 GB of it build output');
    expect(sizeText(null)).toBe('Not measured yet');
    expect(atRisk(size())).toBeNull();
    expect(atRisk(size({ uncommitted: true, unpushed: 2 }))).toBe("It has uncommitted changes and 2 commits its remote doesn't have.");
  });
});

describe('Settings › Storage', () => {
  it('says how many finished worktrees and how much space Clean all finished frees before it acts', async () => {
    const calls = stubApi({
      'GET /api/storage': view(),
      'GET /api/storage/cleanup': cleanupView(),
      'POST /api/storage/clean-finished': { cleaned: 1, freed: 3 * GB, skipped: [] },
    });
    renderWithQuery(<Storage />);
    await screen.findByText('12 GB free of 500 GB');
    await userEvent.click(screen.getByRole('button', { name: 'Clean all finished' }));
    const dialog = await screen.findByRole('alertdialog', { name: 'Clean 1 finished worktree?' });
    expect(dialog).toHaveTextContent('about 3.0 GB of build output');
    await userEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    expect(calls.some((c) => c.path === '/api/storage/clean-finished')).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Clean all finished' }));
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Clean all finished' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/storage/clean-finished')).toBe(true));
  });

  it('shows free space, each worktree with its ticket and size, and cleans one', async () => {
    const calls = stubApi({
      'GET /api/storage': view(),
      'GET /api/storage/cleanup': cleanupView(),
      'POST /api/worktrees/w1/clean': { freed: 3 * GB, removed: ['target'], kept: [], errors: [] },
    });
    renderWithQuery(<Storage />);
    expect(await screen.findByText('12 GB free of 500 GB')).toBeInTheDocument();
    expect(screen.getByText('Low')).toBeInTheDocument();
    expect(screen.getByRole('meter', { name: 'Disk used' })).toHaveAttribute('aria-valuenow', '98');
    // The folders by name, their paths a click away.
    await userEvent.click(screen.getByRole('button', { name: 'PDT data · App' }));
    const folders = await screen.findByRole('dialog', { name: 'Folders on this disk' });
    expect(folders).toHaveTextContent('PDT data/data');
    expect(folders).toHaveTextContent('App/work/app');
    await userEvent.keyboard('{Escape}');
    expect(screen.getByText('target, **/node_modules')).toBeInTheDocument();
    const rows = screen.getAllByRole('listitem');
    expect(rows[0]).toHaveTextContent('APP-1');
    expect(rows[0]).toHaveTextContent('Done');
    expect(rows[0]).toHaveTextContent('4.0 GB, 3.0 GB of it build output');
    expect(rows[1]).toHaveTextContent('Not measured yet');
    // Remove is offered for finished tickets' worktrees only.
    expect(within(rows[0]).getByRole('button', { name: /Remove/ })).toBeInTheDocument();
    expect(within(rows[1]).queryByRole('button', { name: /Remove/ })).toBeNull();
    await userEvent.click(within(rows[0]).getByRole('button', { name: /Clean/ }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/worktrees/w1/clean')).toBe(true));
  });

  it('shows Cleaning… while a clean runs, and neither Clean nor Remove… can start meanwhile', async () => {
    let finish!: (v: unknown) => void;
    const calls = stubApi({
      'GET /api/storage': view(),
      'GET /api/storage/cleanup': cleanupView(),
      'POST /api/worktrees/w1/clean': () => new Promise((r) => { finish = r; }),
    });
    renderWithQuery(<Storage />);
    const row = (await screen.findByText('APP-1')).closest('li')!;
    await userEvent.click(within(row).getByRole('button', { name: 'Clean pdt-APP-1-x' }));
    expect(await within(row).findByRole('status')).toHaveTextContent('Cleaning…');
    expect(within(row).getByRole('button', { name: 'Clean pdt-APP-1-x' })).toBeDisabled();
    expect(within(row).getByRole('button', { name: 'Remove pdt-APP-1-x…' })).toBeDisabled();
    // The other worktree's line is not held up.
    const other = screen.getByText('APP-2').closest('li')!;
    expect(within(other).getByRole('button', { name: 'Clean pdt-APP-2-y' })).toBeEnabled();
    finish({ freed: 3 * GB, removed: ['target'], kept: [], errors: [] });
    await waitFor(() => expect(within(row).queryByRole('status')).toBeNull());
    expect(within(row).getByRole('button', { name: 'Clean pdt-APP-1-x' })).toBeEnabled();
    expect(calls.filter((c) => c.path === '/api/worktrees/w1/clean')).toHaveLength(1);
  });

  it('moves focus to the next worktree once Remove… takes its row away, else to the project heading (PDT-1005)', async () => {
    const both = view();
    const finished = { ...both.projects[0].worktrees[1], ticket: { ...both.projects[0].worktrees[1].ticket!, stage: 'done' as const, finished: true } };
    let left = [both.projects[0].worktrees[0], finished];
    stubApi({
      'GET /api/storage': () => view({ projects: [{ ...both.projects[0], worktrees: left }] }),
      'GET /api/storage/cleanup': cleanupView(),
      'DELETE /api/worktrees/w1?force=false&deleteBranch=false': () => { left = [finished]; },
      'DELETE /api/worktrees/w2?force=false&deleteBranch=false': () => { left = []; },
    });
    renderWithQuery(<Storage />);
    const remove = async (branch: string) => {
      (await screen.findByRole('button', { name: `Remove ${branch}…` })).focus();
      await userEvent.keyboard('{Enter}');
      await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Remove worktree' }));
    };
    await remove('pdt-APP-1-x');
    await waitFor(() => expect(screen.queryByText('APP-1')).toBeNull());
    const next = screen.getByText('APP-2').closest('li')!;
    await waitFor(() => expect(next.contains(document.activeElement)).toBe(true));
    await remove('pdt-APP-2-y');
    await waitFor(() => expect(screen.getByRole('heading', { name: 'App' })).toHaveFocus());
  });

  it('says why pickup is paused, and resumes it', async () => {
    const pickupPause = { reason: 'the disk is almost full (3.0 GB free)', workflowId: 'w9', at: 1 };
    const calls = stubApi({
      'GET /api/storage': view({ autoStartPaused: true, pickupPause }),
      'GET /api/storage/cleanup': cleanupView(),
      'DELETE /api/pickup/pause': null,
    });
    renderWithQuery(<Storage />);
    expect(await screen.findByText(/Pickup is paused: the disk is almost full \(3.0 GB free\)/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Resume pickup' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/api/pickup/pause')).toBe(true));
  });
});

describe('Settings › Storage › Cleanup (the Clean up storage workflow)', () => {
  const puts = (calls: { method: string; body: unknown }[]) => calls.filter((c) => c.method === 'PUT').map((c) => c.body);

  it("changes the workflow's inputs: the thresholds and what happens when a disk is almost full", async () => {
    let values: Record<string, unknown> = {};
    const calls = stubApi({
      'GET /api/storage': view(),
      'GET /api/storage/cleanup': () => cleanupView({}, values),
      'PUT /api/storage/cleanup': (c) => {
        values = { ...values, ...(c.body as { values: Record<string, unknown> }).values };
        return cleanupView({}, values);
      },
    });
    renderWithQuery(<Storage />);
    const low = await screen.findByRole('textbox', { name: 'Low-disk warning (GB)' });
    expect(low).toHaveValue('20');
    await userEvent.clear(low);
    await userEvent.type(low, '50');
    await userEvent.tab();
    await waitFor(() => expect(puts(calls)).toEqual([{ values: { lowGb: 50 } }]));
    await userEvent.click(screen.getByRole('switch', { name: 'Pause pickup' }));
    await waitFor(() => expect(puts(calls).at(-1)).toEqual({ values: { pausePickup: false } }));
    await userEvent.click(screen.getByRole('switch', { name: 'Clean finished worktrees now' }));
    await waitFor(() => expect(puts(calls).at(-1)).toEqual({ values: { cleanNow: false } }));
    expect(screen.getByRole('link', { name: 'Customize as a workflow →' })).toBeInTheDocument();
  });

  it('refuses a threshold that is not a whole number of GB', async () => {
    const calls = stubApi({ 'GET /api/storage': view(), 'GET /api/storage/cleanup': cleanupView() });
    renderWithQuery(<Storage />);
    const critical = await screen.findByRole('textbox', { name: 'Almost full below (GB)' });
    await userEvent.clear(critical);
    await userEvent.type(critical, '2.5');
    await userEvent.tab();
    expect(await screen.findByText(/a whole number of GB/)).toBeInTheDocument();
    expect(puts(calls)).toEqual([]);
  });

  it('names a customized workflow, with Open and Reset to default', async () => {
    let customized = true;
    const calls = stubApi({
      'GET /api/storage': view(),
      'GET /api/storage/cleanup': () => cleanupView({ customized }),
      'POST /api/storage/cleanup/reset': () => {
        customized = false;
        return cleanupView();
      },
    });
    renderWithQuery(<Storage />);
    expect(await screen.findByText('Cleanup follows your customized workflow Clean up storage.')).toBeInTheDocument();
    expect(screen.queryByRole('switch', { name: 'Pause pickup' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Open' })).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Reset to default' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/api/storage/cleanup/reset')).toBe(true));
    expect(await screen.findByRole('switch', { name: 'Pause pickup' })).toBeInTheDocument();
  });

  it('points the workflow editor at Settings', () => {
    renderWithQuery(<BuiltinSettingsBanner builtin="clean-up-storage" />);
    expect(screen.getByText(/Its settings are in Settings → This host → Storage/)).toBeInTheDocument();
  });
});
