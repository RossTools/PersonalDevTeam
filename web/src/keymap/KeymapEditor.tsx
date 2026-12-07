// Settings › Keyboard shortcuts' body (PDT-805): the prefix and every shortcut by group, a search, and for each a
// Record button that takes the next key pressed (Esc cancels). A key another shortcut has asks to swap or cancel; one
// the terminal, an agent CLI or the browser needs asks to use it anyway. Each can be turned off or reset, and the
// whole list reset. A reset whose default another shortcut has asks to swap or cancel too, and a key two shortcuts
// share (a new default, or a change from another platform) is flagged on both rows. Given the changes and told of new
// ones, so the gallery shows it without a host.
import { useEffect, useRef, useState } from 'react';
import { Search } from 'lucide-react';
import { Alert, Badge, Button, Dialog, DialogActions, EmptyState, Input, Kbd, MenuButton, Section, SectionItem, SectionList } from '@ui';
import type { KeymapOverrides } from '../api/gen/KeymapOverrides';
import { chordKeyOf, comboOf, MODIFIER_KEYS } from './combo';
import { canSwap, checkKey, cleaned, defaultKey, isChanged, keyText, resolve, setRecording, swapped, withDefault, withKey, type Keymap, type KeyIssue } from './keymap';
import { isMac } from './platform';
import { DEFAULT_PREFIX, SHORTCUTS, SHORTCUT_GROUPS, type Shortcut } from './shortcuts';

type Target = Shortcut | 'prefix';

const idOf = (t: Target) => (t === 'prefix' ? 'prefix' : t.id);

const HOW: Record<Shortcut['kind'], string> = {
  chord: 'After the prefix',
  direct: 'Anywhere',
  inbox: 'In the Inbox',
};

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

  const targetOf = (id: string): Target | undefined => (id === 'prefix' ? 'prefix' : SHORTCUTS.find((s) => s.id === id));

  const propose = (t: Target, key: string) => {
    setRecordingId(null);
    const now = t === 'prefix' ? km.prefix : km.keys.get(t.id);
    if (key === now) return;
    const issues = checkKey(km, t, key, otherKm);
    if (issues.length === 0) {
      setProposal(null);
      onChange(withKey(overrides, t, key, mac));
    } else {
      setProposal({ target: t, key, issues });
    }
  };

  // The listener reads the latest keymap through a ref (the changes may arrive while recording).
  const latest = useRef(propose);
  latest.current = propose;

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
    if (key !== null && issues.length > 0) setProposal({ target: t, key, issues });
    else onChange(withDefault(overrides, t));
  };

  const record = (t: Target) => {
    setProposal(null);
    setRecordingId((r) => (r === idOf(t) ? null : idOf(t)));
  };

  const q = query.trim().toLowerCase();
  const matches = (s: Shortcut) =>
    !q || [s.label, s.group, HOW[s.kind], keyText(km, s) ?? 'off'].some((x) => x.toLowerCase().includes(q));
  const groups = SHORTCUT_GROUPS.map((g) => ({ group: g, shortcuts: SHORTCUTS.filter((s) => s.group === g && matches(s)) }))
    .filter((g) => g.shortcuts.length > 0);
  const prefixShown = !q || ['prefix', formatPrefix(km).toLowerCase()].some((x) => x.includes(q));
  const anyChanged = overrides.prefix != null || Object.keys(overrides.keys).length > 0;

  const row = (t: Target, label: string, description: string) => (
    <ShortcutRow
      key={idOf(t)}
      km={km}
      target={t}
      label={label}
      description={description}
      changed={isChanged(overrides, t)}
      sharedWith={othersWithKey(km, t)}
      recording={recording === idOf(t)}
      proposal={proposal && idOf(proposal.target) === idOf(t) ? proposal : null}
      onRecord={() => record(t)}
      onOff={t === 'prefix' ? undefined : () => { setProposal(null); onChange(withKey(overrides, t, null, mac)); }}
      onReset={() => reset(t)}
      onUse={(key) => { setProposal(null); onChange(withKey(overrides, t, key, mac)); }}
      onSwap={(key, other) => {
        const next = swapped(overrides, km, t, key, other);
        setProposal(null);
        if (next) onChange(next);
      }}
      onCancel={() => setProposal(null)}
    />
  );

  return (
    <>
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
            {row('prefix', 'Prefix', 'Needs Ctrl, Alt or ⌘')}
          </SectionList>
        </Section>
      )}
      {groups.map(({ group, shortcuts }) => (
        <Section key={group} label={group}>
          <SectionList aria-label={group}>
            {shortcuts.map((s) => row(s, s.label, HOW[s.kind]))}
          </SectionList>
        </Section>
      ))}
      {!prefixShown && groups.length === 0 && <EmptyState size="inline">No shortcuts match “{query.trim()}”.</EmptyState>}
      {resetting && (
        <Dialog
          onClose={() => setResetting(false)}
          title="Reset every shortcut?"
          description="Every shortcut and the prefix go back to PDT's keys, and shortcuts you turned off come back on."
          footer={<DialogActions onCancel={() => setResetting(false)} action="Reset all" onAction={() => { setResetting(false); setProposal(null); onChange({ prefix: null, keys: {} }); }} />}
        />
      )}
    </>
  );
}

const formatPrefix = (km: Keymap) => keyText(km, 'prefix') ?? DEFAULT_PREFIX;

/** Who else has `t`'s key in force (a new default, or a change made on another platform): only one of them runs. */
function othersWithKey(km: Keymap, t: Target): Conflict[] {
  const key = t === 'prefix' ? km.prefix : km.keys.get(t.id) ?? null;
  return key === null ? [] : conflicts(checkKey(km, t, key));
}

function ShortcutRow({ km, target, label, description, changed, sharedWith, recording, proposal, onRecord, onOff, onReset, onUse, onSwap, onCancel }: {
  km: Keymap;
  target: Target;
  label: string;
  description: string;
  changed: boolean;
  /** The others with the same key. */
  sharedWith: Conflict[];
  recording: boolean;
  proposal: Proposal | null;
  onRecord: () => void;
  /** Turns it off; the prefix has none. */
  onOff?: () => void;
  onReset: () => void;
  onUse: (key: string) => void;
  onSwap: (key: string, other: Target) => void;
  onCancel: () => void;
}) {
  const text = keyText(km, target);
  // Two rows may share a label (New tab after the prefix, and anywhere): their buttons say which.
  const name = target === 'prefix' ? label : `${label} (${description.toLowerCase()})`;
  const def = target === 'prefix' ? DEFAULT_PREFIX : defaultKey(target, km.mac);
  const defText = keyText(km, target, def);
  const entries = () => [
    ...(onOff ? [{ label: 'Turn off', onSelect: onOff, disabled: text === null }] : []),
    { label: 'Reset to default', detail: defText ?? 'off', onSelect: onReset, disabled: !changed },
  ];
  return (
    <SectionItem
      title={label}
      badges={changed ? <Badge>Changed</Badge> : null}
      actions={
        <>
          {recording
            ? <span aria-live="polite" className="text-xs text-muted-foreground">Press the new key… (Esc cancels)</span>
            : text !== null ? <Kbd>{text}</Kbd> : <Badge>Off</Badge>}
          <Button size="sm" variant="secondary" aria-label={recording ? `Stop recording ${name}` : `Record ${name}`} onClick={onRecord}>
            {recording ? 'Cancel' : 'Record'}
          </Button>
          <MenuButton label={`More for ${name}`} size="sm" entries={entries} />
        </>
      }
      meta={<span>{description}</span>}
    >
      {proposal
        ? <ProposalNotice km={km} p={proposal} onUse={onUse} onSwap={onSwap} onRetry={onRecord} onCancel={onCancel} />
        : sharedWith.length > 0 && text !== null && (
          <Alert tone="warning" title={`${text} is also ${sharedWith.map((c) => (c.with === 'prefix' ? 'the prefix' : `“${c.label}”`)).join(' and ')}`}>
            Only one of them runs. Record another key for one of them.
          </Alert>
        )}
    </SectionItem>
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
  const shown = keyText(km, p.target, p.key) ?? p.key;
  const error = p.issues.find((i) => i.kind === 'error');
  const conflict = conflicts(p.issues)[0];
  const warnings = p.issues.filter((i): i is Extract<KeyIssue, { kind: 'warning' }> => i.kind === 'warning');
  if (error) {
    return (
      <Alert tone="error" title={`${shown} can't be used`} action={<Actions><Button size="xs" variant="secondary" onClick={onRetry}>Try another</Button><Button size="xs" variant="secondary" onClick={onCancel}>Cancel</Button></Actions>}>
        {error.message}
      </Alert>
    );
  }
  const swappable = conflict ? canSwap(km, p.target, conflict.with) : false;
  return (
    <Alert
      tone="warning"
      title={conflict ? `${shown} is already ${conflict.with === 'prefix' ? 'the prefix' : `“${conflict.label}”`}` : `${shown} may be needed elsewhere`}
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
