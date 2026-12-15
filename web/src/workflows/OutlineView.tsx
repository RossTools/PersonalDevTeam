// The outline view: the document as a tree of steps with a branch per port (TreeView: Up/Down move, Left/Right
// close and open, Enter opens a step's panel). Each step's ⋯ menu (or right-click, Shift+F10) adds, moves and removes.
import { useRef, useState } from 'react';
import { CornerDownRight, Plus } from 'lucide-react';
import {
  Button, EmptyState, MenuButton, Popover, SectionLabel, StatusDot, TreeView, useMenuAt, type MenuEntry, type Status,
  type TreeNode,
} from '@ui';
import type { FlowStatus } from '@ui/FlowGraph';
import { rowInPlaceOf, useKeepFocus } from '@ui/lib/focusLost';
import type { KindSpec } from '../api/gen/KindSpec';
import type { WorkflowCheck } from '../api/gen/WorkflowCheck';
import type { WorkflowDoc } from '../api/gen/WorkflowDoc';
import { KindIcon, KindList } from './KindPicker';
import type { PathOverlay } from './GraphView';
import { fieldLabel, runForm } from './runInputs';
import {
  addNode, canMove, issuesOf, kindOf, moveInChain, newNode, nodeTitle, onlyPort, outline, portsOf, removeNode,
  spotAfter, type Catalog, type OutlineBranch, type OutlineItem,
} from './model';

export interface OutlineViewProps {
  doc: WorkflowDoc;
  onChange?: (doc: WorkflowDoc) => void;
  catalog: Catalog;
  check?: WorkflowCheck | null;
  selected: string | null;
  onSelect: (id: string | null) => void;
  readOnly?: boolean;
  path?: PathOverlay;
}

/** A step's run status as its dot: succeeded is green, skipped grey. */
const STATUS_DOT: Record<FlowStatus, Status> = {
  running: 'running', waiting: 'waiting', failed: 'failed', succeeded: 'running', skipped: 'idle',
};

/** "Add step" in a branch or after a step: the catalog in a popover. */
function AddStep({ catalog, onPick, label = 'Add step', triggers = false }: { catalog: Catalog; onPick: (k: KindSpec) => void; label?: string; triggers?: boolean }) {
  return (
    <Popover
      label={label}
      className="w-80 p-0"
      trigger={<Button size="sm" variant="ghost" className="text-muted-foreground" data-add-trigger={triggers || undefined}><Plus aria-hidden /> {label}</Button>}
    >
      {({ close }) => <KindList catalog={catalog} triggers={triggers} onPick={(k) => { close(); onPick(k); }} />}
    </Popover>
  );
}

/** A row: a step (`step` is its id), a port's branch, or a reference to a step shown elsewhere (`goTo`). */
interface Row extends TreeNode {
  step?: string;
  goTo?: string;
  kids: Row[];
}

/** Rows are keyed by kind so a step, a port and a reference never share a key. */
/** A step's row key in the outline's tree. */
export const stepKey = (id: string) => `step:${id}`;

export function OutlineView({ doc, onChange, catalog, check, selected, onSelect, readOnly = false, path }: OutlineViewProps) {
  const edit = readOnly || !onChange ? undefined : onChange;
  const tree = outline(doc, catalog, check);
  const { openMenu, menu: menuAt } = useMenuAt();
  // Every branch starts open; the user's closed ones are kept by key, so a step added later shows open.
  const [closed, setClosed] = useState<ReadonlySet<string>>(new Set());
  // Remove takes the step's row (and its menu's button) away: focus goes to the row in its place, else Add trigger.
  const keep = useKeepFocus();
  const box = useRef<HTMLDivElement>(null);
  const remove = (id: string) => {
    const row = box.current?.querySelector(`[role="row"][data-key="${CSS.escape(stepKey(id))}"]`);
    if (row) keep(row, rowInPlaceOf(row, () => box.current?.querySelector<HTMLElement>('[data-add-trigger]')));
    edit!(removeNode(doc, id));
    if (selected === id) onSelect(null);
  };
  const firstPort = (id: string) => portsOf(doc.nodes.find((n) => n.id === id)!, catalog, check)[0]?.id ?? 'out';

  const insert = (kind: KindSpec, after?: { node: string; port: string }) => {
    if (!edit) return;
    const node = newNode(doc, kind, spotAfter(doc, catalog, after?.node));
    // A kind whose ports come from its config has none to continue by yet: it joins the branch instead.
    const through = kind.dynamicPorts ? undefined : kind.ports[0]?.id;
    edit(after && through ? addNode(doc, node, after, through) : after ? { ...addNode(doc, node), edges: [...doc.edges, { from: after.node, port: after.port, to: node.id }] } : addNode(doc, node));
    onSelect(node.id);
  };

  const menu = (id: string): MenuEntry[] => {
    const node = doc.nodes.find((n) => n.id === id)!;
    const port = onlyPort(doc, node, catalog, check);
    const entries: MenuEntry[] = [{ label: 'Edit', onSelect: () => onSelect(id) }];
    if (!edit) return entries;
    if (port) {
      entries.push({
        submenu: 'Add step after',
        entries: catalog.filter((k) => k.category !== 'trigger').map((k) => ({ label: k.title, onSelect: () => insert(k, { node: id, port }) })),
      });
    }
    entries.push(
      { label: 'Move up', disabled: !canMove(doc, catalog, id, 'up'), onSelect: () => edit(moveInChain(doc, catalog, id, 'up', firstPort)) },
      { label: 'Move down', disabled: !canMove(doc, catalog, id, 'down'), onSelect: () => edit(moveInChain(doc, catalog, id, 'down', firstPort)) },
      { separator: true },
      { label: 'Remove', danger: true, onSelect: () => remove(id) },
    );
    return entries;
  };

  const item = (it: OutlineItem): Row[] => {
    const node = doc.nodes.find((n) => n.id === it.id);
    if (!node) return [];
    const title = nodeTitle(node, catalog);
    if (it.type === 'ref') {
      return [{
        id: `ref:${it.path}`, label: `Continues at ${title}`, goTo: it.id, kids: [],
        icon: <CornerDownRight aria-hidden className="size-4" />, labelClassName: 'text-muted-foreground',
      }];
    }
    const issues = issuesOf(check, it.id);
    const status = path?.status.get(it.id);
    // Run now's declared inputs (PDT-301).
    const inputs = node.kind === 'manual' ? runForm({ ...doc, nodes: [node] })?.fields ?? [] : [];
    const asks = inputs.map(fieldLabel).join(', ');
    const kids = it.branches.map(branch);
    return [{
      id: stepKey(it.id), label: title, step: it.id, kids, hasChildren: kids.length > 0, selectable: true,
      labelClassName: 'font-medium',
      icon: <span className="flex shrink-0 [&_svg]:size-4"><KindIcon category={kindOf(catalog, node.kind)?.category} /></span>,
      detail: asks ? `Asks for ${asks}` : undefined,
      trailing: (
        <>
          <span className="max-w-32 truncate font-mono text-meta text-muted-foreground">{it.id}</span>
          {status && <StatusDot status={STATUS_DOT[status]} label={status} />}
          {issues.length > 0 && (
            <StatusDot status={issues.some((i) => i.severity === 'error') ? 'failed' : 'waiting'}
              label={`${issues.some((i) => i.severity === 'error') ? 'Error' : 'Warning'}: ${issues.map((i) => i.message).join('; ')}`}
              title={issues.map((i) => i.message).join('\n')} />
          )}
        </>
      ),
      // Read-only, its one entry (Edit) is the row's own tap.
      actions: edit && <MenuButton label={`Actions for ${title}`} size="sm" entries={() => menu(it.id)} />,
    }];
  };

  const branch = (b: OutlineBranch): Row => {
    const kids = b.items.flatMap(item);
    return {
      id: `port:${b.from}:${b.port}`, label: b.label, kids, hasChildren: kids.length > 0, selectable: false,
      heading: true,
      trailing: (
        <>
          {/* A run that takes an outcome nothing follows ends there: normal, so it is said quietly. */}
          {kids.length === 0 && <span className="text-meta text-muted-foreground">→ ends here</span>}
          {edit && <AddStep catalog={catalog} onPick={(k) => insert(k, { node: b.from, port: b.port })} />}
        </>
      ),
    };
  };

  const branches = (rows: Row[]): string[] => rows.flatMap((r) => (r.hasChildren ? [r.id, ...branches(r.kids)] : []));
  const view = (label: string, rows: Row[], empty?: boolean) => {
    const all = branches(rows);
    return (
      <TreeView<Row>
        aria-label={label}
        items={rows}
        useChildren={(r) => ({ status: 'ready', items: r.kids })}
        expandedKeys={all.filter((k) => !closed.has(k))}
        onExpandedChange={(open) => setClosed((was) => new Set([...[...was].filter((k) => !all.includes(k)), ...all.filter((k) => !open.has(k))]))}
        selectedKey={selected ? stepKey(selected) : null}
        onAction={(r) => { const id = r.step ?? r.goTo; if (id) onSelect(id); }}
        onMenu={edit ? (r, at) => { if (r.step) openMenu(at, `Actions for ${r.label}`, () => menu(r.step!)); } : undefined}
        renderEmpty={empty ? () => <EmptyState size="inline" className="px-2">No steps yet. Add a trigger to start.</EmptyState> : undefined}
        className="gap-0.5"
      />
    );
  };

  const loose = tree.loose.flatMap(item);
  return (
    <div ref={box} className="min-h-0 flex-1 overflow-auto p-3">
      {view('Steps', tree.roots.flatMap(item), doc.nodes.length === 0)}
      {edit && <AddStep catalog={catalog} triggers label="Add trigger" onPick={(k) => insert(k)} />}
      {loose.length > 0 && (
        <section aria-label="Not connected" className="mt-4">
          <SectionLabel className="px-2 pb-1">Not connected</SectionLabel>
          {view('Not connected', loose)}
        </section>
      )}
      {menuAt}
    </div>
  );
}
