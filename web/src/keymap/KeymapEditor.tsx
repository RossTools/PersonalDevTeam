// Settings › Keyboard shortcuts' body (PDT-805, PDT-847): the prefix and every action by group, one row each with its
// keys in columns (anywhere, after the prefix, in the Inbox), and a search. Clicking a key takes the next key pressed
// (Esc cancels); a + adds a key a shortcut has off. A key another shortcut has asks to swap or cancel; one the
// terminal, an agent CLI or the browser needs asks to use it anyway. A row's keys can be turned off or reset, and the
// whole list reset. A reset whose default another shortcut has asks to swap or cancel too, and a key two shortcuts
// share (a new default, or a change from another platform) is flagged on both rows. The keys are plain chips, not Kbd
// hints, so they show on touch screens too (an iPad with a keyboard). Given the changes and told of new ones, so the
// gallery shows it without a host.
import { useEffect, useRef, useState } from 'react';
import { Plus, Search } from 'lucide-react';
import { Alert, Badge, Button, Dialog, DialogActions, EmptyState, Input, MenuButton, Section, SectionList, type MenuEntry } from '@ui';
import { cn } from '@ui/lib/utils';
import type { KeymapOverrides } from '../api/gen/KeymapOverrides';
import { chordKeyOf, comboOf, formatChordKey, MODIFIER_KEYS } from './combo';
import { canSwap, checkKey, cleaned, defaultKey, isChanged, keyText, resolve, setRecording, swapped, withDefault, withKey, type Keymap, type KeyIssue } from './keymap';
import { isMac } from './platform';
import { DEFAULT_PREFIX, SHORTCUTS, SHORTCUT_GROUPS, type Shortcut, type ShortcutGroup } from './shortcuts';

type Target = Shortcut | 'prefix';
type Kind = Shortcut['kind'];

const idOf = (t: Target) => (t === 'prefix' ? 'prefix' : t.id);

const HOW: Record<Kind, string> = {
  chord: 'After the prefix',
  direct: 'Anywhere',
  inbox: 'In the Inbox',
};

/** The columns, in this order; a group shows those its shortcuts use. */
const KINDS: readonly Kind[] = ['direct', 'chord', 'inbox'];

/** The row's grid on a wide screen: the action, one cell per column, the ⋯. On a phone the cells stack under the name. */
const GRID: Record<number, string> = {
  1: 'sm:grid-cols-[minmax(0,1fr)_minmax(0,18rem)_auto]',
  2: 'sm:grid-cols-[minmax(0,1fr)_minmax(0,13rem)_minmax(0,15rem)_auto]',
};

const plainLabel = (s: Shortcut) => s.label.replace(/ \(second key\)$/, '');

/** One action: every shortcut that runs it (one-step, chord, a Mac's second key); Go to tab 1–9 is one. */
interface ActionRow {
  id: string;
  label: string;
  group: ShortcutGroup;
  shortcuts: Shortcut[];
}

const ROWS: ActionRow[] = (() => {
  const rows: ActionRow[] = [];
  for (const s of SHORTCUTS) {
    const id = s.action.type === 'tab' ? 'tab' : s.action.type === 'inboxKey' ? `inbox.${s.action.key}` : s.action.type;
    const row = rows.find((r) => r.id === id);
    if (row) row.shortcuts.push(s);
    else rows.push({ id, label: id === 'tab' ? 'Go to tab 1–9' : plainLabel(s), group: s.group, shortcuts: [s] });
  }
  return rows;
})();

/** A key proposed for a shortcut, waiting on the user because of what's wrong with it. */
interface Proposal {
  target: Target;
  key: string;
  issues: KeyIssue[];
}

export interface KeymapEditorProps {
  overrides: KeymapOverrides;
  onChange: (o: KeymapOverrides) => void;
  /** A Mac's keys (⌘); the browser's platform when left out. */
  mac?: boolean;
}

type Conflict = Extract<KeyIssue, { kind: 'conflict' }>;
const conflicts = (issues: KeyIssue[]) => issues.filter((i): i is Conflict => i.kind === 'conflict');

export function KeymapEditor({ overrides: saved, onChange, mac = isMac() }: KeymapEditorProps) {
  // What can apply: a save drops ids no shortcut has and keys no press can be.
  const overrides = cleaned(saved);
  const km = resolve(overrides, mac);
  // The changes apply on the other platform too, over its defaults.
  const otherKm = resolve(overrides, !mac);
  const [query, setQuery] = useState('');
  const [recording, setRecordingId] = useState<string | null>(null);
  const [proposal, setProposal] = useState<Proposal | null>(null);
  const [resetting, setResetting] = useState(false);
  // What a screen reader hears, in one region that stays mounted (one inserted with its text is often not read):
  // waiting for a key, the key taken, or what's wrong with it.
  const [said, say] = useState('');

  const targetOf = (id: string): Target | undefined => (id === 'prefix' ? 'prefix' : SHORTCUTS.find((s) => s.id === id));

  const propose = (t: Target, key: string) => {
    setRecordingId(null);
    const now = t === 'prefix' ? km.prefix : km.keys.get(t.id);
    if (key === now) {
      say(`${nameOf(t)} is still ${keyText(km, t, key) ?? key}`);
      return;
    }
    const issues = checkKey(km, t, key, otherKm);
    if (issues.length === 0) {
      setProposal(null);
      take(t, key);
    } else {
      const p = { target: t, key, issues };
      setProposal(p);
      say(proposalSaid(km, p));
    }
  };

  const take = (t: Target, key: string) => {
    say(`${nameOf(t)} is now ${keyText(km, t, key) ?? key}`);
    onChange(withKey(overrides, t, key, mac));
  };

  // The listener reads the latest keymap through refs (the changes may arrive while recording).
  const latest = useRef(propose);
  latest.current = propose;
  const latestKm = useRef(km);
  latestKm.current = km;

  // Recording: the next key pressed is the shortcut's, not anything's on the page (no shortcut runs meanwhile).
  useEffect(() => {
    if (!recording) return;
    const t = targetOf(recording);
    if (!t) return;
    setRecording(true);
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (MODIFIER_KEYS.has(e.key)) return;
      if (e.key === 'Escape' && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey) {
        setRecordingId(null);
        say(`Cancelled. ${nameOf(t)} stays ${keyText(latestKm.current, t) ?? 'off'}`);
        return;
      }
      const key = t !== 'prefix' && t.kind === 'chord' ? chordKeyOf(e) : comboOf(e);
      if (key) latest.current(t, key);
    };
    window.addEventListener('keydown', onKey, true);
    return () => {
      window.removeEventListener('keydown', onKey, true);
      setRecording(false);
    };
  }, [recording]);

  // Back to its default, unless another shortcut has that key now: then swap or cancel, as when recording.
  const reset = (t: Target) => {
    setProposal(null);
    const key = t === 'prefix' ? DEFAULT_PREFIX : defaultKey(t, mac);
    const issues = key === null ? [] : conflicts(checkKey(km, t, key));
    if (key !== null && issues.length > 0) {
      const p = { target: t, key, issues };
      setProposal(p);
      say(proposalSaid(km, p));
    } else {
      say(`${nameOf(t)} is back to ${keyText(km, t, key) ?? 'off'}`);
      onChange(withDefault(overrides, t));
    }
  };

  // A row back to its defaults, unless one of them would then share its key with another shortcut: that one asks first.
  const resetRow = (r: ActionRow) => {
    setProposal(null);
    const changed = r.shortcuts.filter((s) => isChanged(overrides, s));
    const after = changed.reduce<KeymapOverrides>((o, s) => withDefault(o, s), overrides);
    const clash = changed.find((s) => othersWithKey(resolve(after, mac), s).length > 0);
    if (clash) {
      reset(clash);
    } else {
      say(`${r.label} is back to its default keys`);
      onChange(after);
    }
  };

  const record = (t: Target) => {
    setProposal(null);
    const stop = recording === idOf(t);
    setRecordingId(stop ? null : idOf(t));
    say(stop ? `Cancelled. ${nameOf(t)} stays ${keyText(km, t) ?? 'off'}` : `Press the new key for ${nameOf(t)}. Escape cancels.`);
  };

  const prefixText = formatPrefix(km);
  const column = (k: Kind) => (k === 'chord' ? `After ${prefixText}` : HOW[k]);

  const q = query.trim().toLowerCase();
  const matches = (r: ActionRow) =>
    !q || [r.label, r.group, ...r.shortcuts.flatMap((s) => [s.label, HOW[s.kind], column(s.kind), keyText(km, s) ?? 'off'])]
      .some((x) => x.toLowerCase().includes(q));
  const groups = SHORTCUT_GROUPS.map((g) => {
    const all = ROWS.filter((r) => r.group === g);
    const kinds = KINDS.filter((k) => all.some((r) => r.shortcuts.some((s) => s.kind === k)));
    return { group: g, kinds, rows: all.filter(matches) };
  }).filter((g) => g.rows.length > 0);
  const prefixShown = !q || ['prefix', prefixText.toLowerCase()].some((x) => x.includes(q));
  const anyChanged = overrides.prefix != null || Object.keys(overrides.keys).length > 0;

  /** Under a row: the proposal for one of its keys, else a warning for each key it shares with another shortcut. */
  const noticeFor = (targets: Target[]) => {
    if (proposal && targets.some((t) => idOf(t) === idOf(proposal.target))) {
      return (
        <ProposalNotice
          km={km}
          p={proposal}
          onUse={(key) => { setProposal(null); take(proposal.target, key); }}
          onSwap={(key, other) => {
            const next = swapped(overrides, km, proposal.target, key, other);
            setProposal(null);
            if (!next) return;
            const was = keyText(km, other, proposal.target === 'prefix' ? km.prefix : km.keys.get(proposal.target.id) ?? null);
            say(`${nameOf(proposal.target)} is now ${keyText(km, proposal.target, key) ?? key}, and ${nameOf(other)} is now ${was ?? 'off'}`);
            onChange(next);
          }}
          onRetry={() => record(proposal.target)}
          onCancel={() => { setProposal(null); say(`Cancelled. ${nameOf(proposal.target)} stays ${keyText(km, proposal.target) ?? 'off'}`); }}
        />
      );
    }
    const shared = targets.flatMap((t) => {
      const with_ = othersWithKey(km, t);
      const text = keyText(km, t);
      return with_.length > 0 && text !== null ? [{ t, text, with_ }] : [];
    });
    return shared.map(({ t, text, with_ }) => (
      <Alert key={idOf(t)} tone="warning" title={`${text} is also ${with_.map((c) => (c.with === 'prefix' ? 'the prefix' : `“${c.label}”`)).join(' and ')}`}>
        Only one of them runs. Give one of them another key.
      </Alert>
    ));
  };

  const chip = (t: Target, label: string, how: string, text: string | null) => (
    <KeyChip key={idOf(t)} name={`${label} (${how.toLowerCase()})`} text={text} recording={recording === idOf(t)} onClick={() => record(t)} />
  );

  /** A column's keys: each one on as a chip, then a + for the first one off; a dash when the action has none here. */
  const cell = (r: ActionRow, k: Kind) => {
    const of = r.shortcuts.filter((s) => s.kind === k);
    if (of.length === 0) return <><span className="text-muted-foreground" aria-hidden>—</span><span className="sr-only">No key {HOW[k].toLowerCase()}</span></>;
    const on = of.filter((s) => km.keys.get(s.id) != null || recording === s.id);
    const off = of.find((s) => !on.includes(s));
    return (
      <>
        {on.map((s) => chip(s, plainLabel(s), HOW[k], cellText(km, s)))}
        {off && chip(off, plainLabel(off), HOW[k], null)}
      </>
    );
  };

  const menu = (r: ActionRow) => {
    const changed = r.shortcuts.filter((s) => isChanged(overrides, s));
    const defaults = r.shortcuts.map((s) => keyText(km, s, defaultKey(s, mac))).filter((x) => x !== null);
    return () => [
      ...r.shortcuts.filter((s) => km.keys.get(s.id) != null).map((s) => ({
        label: `Turn off ${keyText(km, s)}`,
        onSelect: () => { setProposal(null); onChange(withKey(overrides, s, null, mac)); },
      })),
      {
        label: 'Reset to default',
        detail: defaults.length === 0 ? 'off' : defaults.length <= 3 ? defaults.join(', ') : undefined,
        onSelect: () => resetRow(r),
        disabled: changed.length === 0,
      },
    ];
  };

  return (
    <>
      <span role="status" className="sr-only">{said}</span>
      <p className="hidden text-sm text-muted-foreground pointer-coarse:block">Shortcuts need a hardware keyboard.</p>
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-48 flex-1">
          <Search aria-hidden className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            aria-label="Search shortcuts"
            type="search"
            placeholder="Search shortcuts"
            className="w-full pl-7"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Escape') setQuery(''); }}
          />
        </div>
        <Button variant="secondary" disabled={!anyChanged} onClick={() => setResetting(true)}>Reset all…</Button>
      </div>
      {prefixShown && (
        <Section label="Prefix" description="A chord is the prefix, then one more key. Press the prefix twice to send it to the terminal.">
          <SectionList aria-label="Prefix">
            <Row
              label="Prefix"
              note="Needs Ctrl, Alt or ⌘"
              columns={1}
              changed={isChanged(overrides, 'prefix')}
              cells={[{ name: 'Prefix', keys: chip('prefix', 'Prefix', 'the prefix', prefixText) }]}
              menu={() => [{
                label: 'Reset to default',
                detail: DEFAULT_PREFIX,
                onSelect: () => reset('prefix'),
                disabled: !isChanged(overrides, 'prefix'),
              }]}
              notice={noticeFor(['prefix'])}
            />
          </SectionList>
        </Section>
      )}
      {groups.map(({ group, kinds, rows }) => (
        <Section key={group} label={group}>
          <div data-flush aria-hidden className={cn('hidden gap-x-4 px-4 py-1.5 text-meta text-muted-foreground sm:grid', GRID[kinds.length])}>
            <span />
            {kinds.map((k) => <span key={k}>{column(k)}</span>)}
            <span className="w-6" />
          </div>
          <SectionList aria-label={group}>
            {rows.map((r) => (
              <Row
                key={r.id}
                label={r.label}
                columns={kinds.length}
                changed={r.shortcuts.some((s) => isChanged(overrides, s))}
                cells={kinds.map((k) => ({ name: column(k), keys: cell(r, k) }))}
                menu={menu(r)}
                notice={noticeFor(r.shortcuts)}
              />
            ))}
          </SectionList>
        </Section>
      ))}
      {!prefixShown && groups.length === 0 && <EmptyState size="inline">No shortcuts match “{query.trim()}”.</EmptyState>}
      {resetting && (
        <Dialog
          onClose={() => setResetting(false)}
          title="Reset every shortcut?"
          description="Every shortcut and the prefix go back to PDT's keys, and shortcuts you turned off come back on."
          footer={<DialogActions onCancel={() => setResetting(false)} action="Reset all" onAction={() => { setResetting(false); setProposal(null); say('Every shortcut is back to its default keys'); onChange({ prefix: null, keys: {} }); }} />}
        />
      )}
    </>
  );
}

/** A shortcut as the announcements name it, as its chip does: "Rename the tab (after the prefix)". */
const nameOf = (t: Target) => (t === 'prefix' ? 'The prefix' : `${plainLabel(t)} (${HOW[t.kind].toLowerCase()})`);

/** A proposal's alert title: why the key waits on the user. */
function proposalTitle(km: Keymap, p: Proposal): string {
  const shown = keyText(km, p.target, p.key) ?? p.key;
  if (p.issues.some((i) => i.kind === 'error')) return `${shown} can't be used`;
  const conflict = conflicts(p.issues)[0];
  if (conflict) return `${shown} is already ${conflict.with === 'prefix' ? 'the prefix' : `“${conflict.label}”`}`;
  return `${shown} may be needed elsewhere`;
}

/** A proposal as the editor's status says it: the alert's title and what the user can do. */
function proposalSaid(km: Keymap, p: Proposal): string {
  const error = p.issues.find((i) => i.kind === 'error');
  if (error) return `${proposalTitle(km, p)}. ${error.message}`;
  const conflict = conflicts(p.issues)[0];
  return `${proposalTitle(km, p)}. ${conflict ? (canSwap(km, p.target, conflict.with) ? 'Swap or cancel.' : 'Cancel, and give that one another key first.') : 'Use it anyway or cancel.'}`;
}

const formatPrefix = (km: Keymap) => keyText(km, 'prefix') ?? DEFAULT_PREFIX;

/** A key as its column shows it: a chord's key alone (the column says "After Ctrl+]"), else the whole key. */
function cellText(km: Keymap, s: Shortcut): string | null {
  const key = km.keys.get(s.id) ?? null;
  if (key === null) return null;
  return s.kind === 'chord' ? formatChordKey(key) : keyText(km, s);
}

/** Who else has `t`'s key in force (a new default, or a change made on another platform): only one of them runs. */
function othersWithKey(km: Keymap, t: Target): Conflict[] {
  const key = t === 'prefix' ? km.prefix : km.keys.get(t.id) ?? null;
  return key === null ? [] : conflicts(checkKey(km, t, key));
}

/** An action's row: its name, a cell of keys per column, and ⋯ (turn a key off, reset). */
function Row({ label, note, columns, changed, cells, menu, notice }: {
  label: string;
  note?: string;
  columns: number;
  changed: boolean;
  cells: { name: string; keys: React.ReactNode }[];
  menu: () => MenuEntry[];
  notice: React.ReactNode;
}) {
  return (
    <li aria-label={label} className="flex flex-col gap-1.5 px-4 py-2">
      <div className={cn('grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1.5', GRID[columns])}>
        <div className="flex min-w-0 flex-wrap items-center gap-x-2">
          <span className="font-medium">{label}</span>
          {changed && <Badge>Changed</Badge>}
          {note && <span className="text-meta text-muted-foreground">{note}</span>}
        </div>
        {cells.map((c) => (
          <div key={c.name} className="col-span-2 flex min-w-0 items-center gap-2 sm:col-span-1">
            <span className="w-24 shrink-0 text-meta text-muted-foreground sm:hidden">{c.name}</span>
            <span className="flex min-w-0 flex-wrap items-center gap-1.5">{c.keys}</span>
          </div>
        ))}
        <span className="col-start-2 row-start-1 sm:col-start-auto sm:row-start-auto">
          <MenuButton label={`More for ${label}`} size="sm" entries={menu} />
        </span>
      </div>
      {notice}
    </li>
  );
}

/** A key: click it to record another in its place. With no key (off), a + that adds one. Compact on touch screens
 * too, so a row of keys stays a row. */
function KeyChip({ name, text, recording, onClick }: { name: string; text: string | null; recording: boolean; onClick: () => void }) {
  if (recording) {
    return (
      <Button size="xs" compact variant="secondary" aria-label={`Stop recording ${name}`} onClick={onClick}>
        Press a key… Esc cancels
      </Button>
    );
  }
  if (text === null) {
    return (
      <Button size="xs" compact variant="ghost" aria-label={`Add a key: ${name}`} title="Add a key" onClick={onClick} className="border border-dashed border-border">
        <Plus aria-hidden />
      </Button>
    );
  }
  return (
    <Button size="xs" compact variant="secondary" aria-label={`${text}, change ${name}`} onClick={onClick} className="font-mono">
      {text}
    </Button>
  );
}

/** What's wrong with a recorded key, and what the user can do: swap with the shortcut that has it, use it anyway, or cancel. */
function ProposalNotice({ km, p, onUse, onSwap, onRetry, onCancel }: {
  km: Keymap;
  p: Proposal;
  onUse: (key: string) => void;
  onSwap: (key: string, other: Target) => void;
  onRetry: () => void;
  onCancel: () => void;
}) {
  const title = proposalTitle(km, p);
  const error = p.issues.find((i) => i.kind === 'error');
  const conflict = conflicts(p.issues)[0];
  const warnings = p.issues.filter((i): i is Extract<KeyIssue, { kind: 'warning' }> => i.kind === 'warning');
  if (error) {
    return (
      <Alert tone="error" title={title} action={<Actions><Button size="xs" variant="secondary" onClick={onRetry}>Try another</Button><Button size="xs" variant="secondary" onClick={onCancel}>Cancel</Button></Actions>}>
        {error.message}
      </Alert>
    );
  }
  const swappable = conflict ? canSwap(km, p.target, conflict.with) : false;
  return (
    <Alert
      tone="warning"
      title={title}
      action={
        <Actions>
          {conflict
            ? <Button size="xs" variant="secondary" disabled={!swappable} onClick={() => onSwap(p.key, conflict.with)}>Swap</Button>
            : <Button size="xs" variant="secondary" onClick={() => onUse(p.key)}>Use anyway</Button>}
          <Button size="xs" variant="secondary" onClick={onCancel}>Cancel</Button>
        </Actions>
      }
    >
      {conflict && <p>{swappable ? `Swap, and that one takes this one's key, or cancel.` : `That one can't take this one's key, so give it another first.`}</p>}
      {warnings.map((w) => <p key={w.message}>{w.message}</p>)}
    </Alert>
  );
}

function Actions({ children }: { children: React.ReactNode }) {
  return <span className="flex flex-wrap gap-1.5">{children}</span>;
}
