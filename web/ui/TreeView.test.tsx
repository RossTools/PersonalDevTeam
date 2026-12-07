import { useState } from 'react';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Button } from 'react-aria-components';
import { describe, expect, it, vi } from 'vitest';
import { TreeView, type TreeChildren, type TreeNode } from './TreeView';

const root: TreeNode[] = [
  { id: 'src', label: 'src', hasChildren: true },
  { id: 'README.md', label: 'README.md', trailing: <span>M</span> },
];
const tree: Record<string, TreeNode[]> = {
  src: [
    { id: 'src/lib', label: 'lib', hasChildren: true },
    { id: 'src/main.ts', label: 'main.ts' },
  ],
  'src/lib': [{ id: 'src/lib/a.ts', label: 'a.ts' }],
};

/** A loader like FolderView's: one "fetch" per opened folder, resolved by the test. */
function useFakeChildren(loaded: Set<string>, failed?: string) {
  return (node: TreeNode): TreeChildren<TreeNode> =>
    failed === node.id
      ? { status: 'error', message: 'Permission denied' }
      : loaded.has(node.id)
        ? { status: 'ready', items: tree[node.id] ?? [] }
        : { status: 'loading' };
}

function Files(props: { loaded?: Set<string>; failed?: string; onAction?: (n: TreeNode) => void; calls?: string[] }) {
  const loaded = props.loaded ?? new Set(Object.keys(tree));
  const load = useFakeChildren(loaded, props.failed);
  const [selected, setSelected] = useState<string | null>(null);
  return (
    <TreeView
      aria-label="Files"
      items={root}
      useChildren={(n) => {
        props.calls?.push(n.id);
        return load(n);
      }}
      selectedKey={selected}
      onAction={(n) => {
        setSelected(n.id);
        props.onAction?.(n);
      }}
    />
  );
}

describe('TreeView', () => {
  it('renders a labelled tree with branches collapsed and the trailing slot', () => {
    render(<Files />);
    const t = screen.getByRole('treegrid', { name: 'Files' });
    const src = within(t).getByRole('row', { name: 'src' });
    expect(src).toHaveAttribute('aria-expanded', 'false');
    expect(within(t).getByRole('row', { name: /README\.md/ })).toHaveTextContent('M');
    expect(within(t).queryByRole('row', { name: 'main.ts' })).toBeNull();
  });

  it('opens a row menu on right-click and Shift+F10', async () => {
    const onMenu = vi.fn();
    render(<TreeView aria-label="Files" items={root} onMenu={onMenu} />);
    const readme = screen.getByRole('row', { name: /README\.md/ });
    await userEvent.pointer({ keys: '[MouseRight]', target: readme, coords: { clientX: 3, clientY: 4 } });
    expect(onMenu).toHaveBeenLastCalledWith(expect.objectContaining({ id: 'README.md' }), { x: 3, y: 4 });
    readme.focus();
    await userEvent.keyboard('{Shift>}{F10}{/Shift}');
    expect(onMenu).toHaveBeenCalledTimes(2);
    expect(onMenu.mock.calls[1][0].id).toBe('README.md');
  });

  it('loads children only for open branches', async () => {
    const calls: string[] = [];
    render(<Files calls={calls} />);
    expect(calls).toEqual([]);
    await userEvent.click(screen.getByRole('row', { name: 'src' }));
    expect(screen.getByRole('row', { name: 'src' })).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('row', { name: 'main.ts' })).toBeInTheDocument();
    expect(new Set(calls)).toEqual(new Set(['src']));
  });

  it('shows a loading row, then an error row, for a branch', async () => {
    const { rerender } = render(<Files loaded={new Set()} />);
    await userEvent.click(screen.getByRole('row', { name: 'src' }));
    expect(screen.getByRole('img', { name: 'Loading…' })).toBeInTheDocument();
    rerender(<Files loaded={new Set()} failed="src" />);
    expect(screen.getByRole('alert')).toHaveTextContent('Permission denied');
  });

  it('opening a leaf calls onAction and marks it selected; branches are never selected', async () => {
    const onAction = vi.fn();
    render(<Files onAction={onAction} />);
    await userEvent.click(screen.getByRole('row', { name: /README\.md/ }));
    expect(onAction).toHaveBeenCalledWith(expect.objectContaining({ id: 'README.md' }));
    expect(screen.getByRole('row', { name: /README\.md/ })).toHaveAttribute('aria-selected', 'true');
    // A branch click with a leaf selected still toggles the branch (and leaves the selection alone).
    await userEvent.click(screen.getByRole('row', { name: 'src' }));
    expect(screen.getByRole('row', { name: 'src' })).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('row', { name: /README\.md/ })).toHaveAttribute('aria-selected', 'true');
    await userEvent.click(screen.getByRole('row', { name: 'main.ts' }));
    expect(onAction).toHaveBeenLastCalledWith(expect.objectContaining({ id: 'src/main.ts' }));
  });

  it('keyboard: arrows move, Right opens, Left closes, Enter opens a leaf', async () => {
    const onAction = vi.fn();
    render(<Files onAction={onAction} />);
    await userEvent.tab();
    const src = screen.getByRole('row', { name: 'src' });
    expect(src).toHaveFocus();
    await userEvent.keyboard('{ArrowRight}');
    expect(src).toHaveAttribute('aria-expanded', 'true');
    await userEvent.keyboard('{ArrowDown}{ArrowDown}');
    expect(screen.getByRole('row', { name: 'main.ts' })).toHaveFocus();
    await userEvent.keyboard('{Enter}');
    expect(onAction).toHaveBeenCalledWith(expect.objectContaining({ id: 'src/main.ts' }));
    await userEvent.keyboard('{ArrowUp}{ArrowUp}{ArrowLeft}');
    expect(src).toHaveAttribute('aria-expanded', 'false');
    await userEvent.keyboard('{End}');
    expect(screen.getByRole('row', { name: /README\.md/ })).toHaveFocus();
  });

  it('expanded state can be controlled', async () => {
    const onExpandedChange = vi.fn();
    render(
      <TreeView aria-label="Files" items={root} expandedKeys={['src']} onExpandedChange={onExpandedChange}
        useChildren={(n) => ({ status: 'ready', items: tree[n.id] ?? [] })} />,
    );
    expect(screen.getByRole('row', { name: 'lib' })).toBeInTheDocument();
    await userEvent.click(screen.getByRole('row', { name: 'src' }));
    expect(onExpandedChange).toHaveBeenCalledWith(new Set());
    // Controlled: still open until the parent says otherwise.
    expect(screen.getByRole('row', { name: 'lib' })).toBeInTheDocument();
  });

  it('an open empty folder says so and can still be closed', async () => {
    render(<TreeView aria-label="Files" items={[{ id: 'e', label: 'e', hasChildren: true }]} defaultExpandedKeys={['e']}
      useChildren={() => ({ status: 'ready', items: [] })} />);
    expect(screen.getByRole('row', { name: 'Empty' })).toBeInTheDocument();
    await userEvent.tab();
    await userEvent.keyboard('{ArrowLeft}');
    expect(screen.getByRole('row', { name: 'e' })).toHaveAttribute('aria-expanded', 'false');
  });

  it("a row's actions are pressed without opening it, and Right reaches them from an open row", async () => {
    const onPress = vi.fn();
    render(
      <TreeView<TreeNode> aria-label="Files" useChildren={(n) => ({ status: 'ready', items: tree[n.id] ?? [] })}
        items={[{ id: 'src', label: 'src', hasChildren: true, actions: <Button onPress={onPress}>Download src</Button> }]} />,
    );
    const src = screen.getByRole('row', { name: 'src' });
    await userEvent.click(within(src).getByRole('button', { name: 'Download src' }));
    expect(onPress).toHaveBeenCalledTimes(1);
    expect(src).toHaveAttribute('aria-expanded', 'false');
    src.focus();
    await userEvent.keyboard('{ArrowRight}');
    expect(src).toHaveAttribute('aria-expanded', 'true');
    await userEvent.keyboard('{ArrowRight}');
    expect(within(src).getByRole('button', { name: 'Download src' })).toHaveFocus();
    await userEvent.keyboard('{Enter}');
    expect(onPress).toHaveBeenCalledTimes(2);
    await userEvent.keyboard('{ArrowLeft}');
    expect(src).toHaveFocus();
  });

  it('a selectable branch is selected by a press and opened by its chevron; an unselectable leaf is only focused', async () => {
    const onAction = vi.fn();
    render(
      <TreeView<TreeNode> aria-label="Steps" onAction={onAction} useChildren={(n) => ({ status: 'ready', items: tree[n.id] ?? [] })}
        items={[{ id: 'src', label: 'src', hasChildren: true, selectable: true, detail: 'Asks for a branch' }, { id: 'group', label: 'group', heading: true, selectable: false }]} />,
    );
    const src = screen.getByRole('row', { name: /^src/ });
    expect(src).toHaveTextContent('Asks for a branch');
    await userEvent.click(src);
    expect(onAction).toHaveBeenCalledWith(expect.objectContaining({ id: 'src' }));
    expect(src).toHaveAttribute('aria-selected', 'true');
    expect(src).toHaveAttribute('aria-expanded', 'false');
    await userEvent.keyboard('{ArrowRight}');
    expect(src).toHaveAttribute('aria-expanded', 'true');
    // The 12px chevron is the only way to fold a selectable branch by touch, so it grows its hit area there.
    const chevron = src.querySelector('button')!;
    expect(chevron.className).toMatch(/\brelative\b.*\btouch-hit\b/);
    await userEvent.click(chevron);
    expect(src).toHaveAttribute('aria-expanded', 'false');
    await userEvent.click(screen.getByRole('row', { name: 'group' }));
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('row', { name: 'group' })).not.toHaveAttribute('aria-selected', 'true');
  });

  it('shows the empty state', () => {
    render(<TreeView aria-label="Files" items={[]} renderEmpty={() => 'No files.'} />);
    expect(screen.getByRole('treegrid', { name: 'Files' })).toHaveTextContent('No files.');
  });
});
