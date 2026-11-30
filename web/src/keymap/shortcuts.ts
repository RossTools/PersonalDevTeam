// Every keyboard shortcut PDT has (PDT-805): its id, what it does, its group in Settings › Keyboard shortcuts and the
// help list, how it is pressed, and its default key on a Mac and elsewhere. The prefix handler (workspaces/keys.ts),
// the Inbox, the help list, the palette, the icon rail and menus all read their keys from here, through keymap.ts.
//
// How the defaults were chosen:
// - The prefix: Ctrl+] (unbound in zsh/readline, Claude Code and Codex; browsers leave it alone). A chord is the
//   prefix, then one key as typed ("c", "?").
// - One-step keys: Ctrl+Shift+ a key, on every platform, caught on the window in the capture phase so a focused
//   terminal never sees them. xterm sends Ctrl+Shift+letter as the same byte as Ctrl+letter, so taking it loses
//   nothing; the plain Ctrl+letter still reaches the program. Ctrl+Shift+C and V are left alone (copy and paste in
//   most terminals), and Ctrl+K stays unbound (kill-line). Chrome and Edge keep Ctrl+Shift+T, W, N and Q (and
//   Ctrl+Tab) for themselves in a tab, so the page never sees them: none of them is the only key for anything.
//   Ctrl+Shift+I and J (developer tools) and U (Linux Unicode input) are left alone. Letters follow the chords where
//   they can (x close, a needs you, m PM); P is VS Code's and Windows Terminal's palette; O opens a new tab (T is the
//   browser's); E is the Inbox (I is developer tools); D is the todos (T again); Ctrl+Shift+] and [ step through the
//   tabs, like the browser's ⌘⇧] on a Mac; Ctrl+Tab too, where the window lets it through.
// - On a Mac, ⌘K (the palette) and ⌘. (the right panel) too; elsewhere Ctrl+K is the terminal's kill-line.
// - The Inbox's own keys (j / k, o, e, u) work only while it shows an item and no field has the focus.

export type KeyAction =
  | { type: 'newTab' }
  | { type: 'tab'; index: number }
  | { type: 'next' }
  | { type: 'prev' }
  | { type: 'switcher' }
  | { type: 'close' }
  | { type: 'rename' }
  | { type: 'needsYou' }
  | { type: 'palette' }
  | { type: 'backlog' }
  | { type: 'board' }
  | { type: 'inbox' }
  | { type: 'pm' }
  | { type: 'notes' }
  | { type: 'todos' }
  | { type: 'bottomPanel' }
  | { type: 'help' };

export type ActionType = KeyAction['type'];

/** What the Inbox's own keys do. */
export type InboxKey = 'next' | 'prev' | 'open' | 'dismiss' | 'undo';

export type ShortcutGroup = 'Tabs' | 'Go to' | 'Panels' | 'Inbox' | 'Help';

/** The groups, in the order Settings and the help list show them. */
export const SHORTCUT_GROUPS: readonly ShortcutGroup[] = ['Tabs', 'Go to', 'Panels', 'Inbox', 'Help'];

/** How a shortcut is pressed: after the prefix (a chord), in one step anywhere, or in one step in the Inbox. */
type ShortcutKind = 'chord' | 'direct' | 'inbox';

export interface Shortcut {
  id: string;
  label: string;
  group: ShortcutGroup;
  kind: ShortcutKind;
  /** What it runs: a shell action, or one of the Inbox's. */
  action: KeyAction | { type: 'inboxKey'; key: InboxKey };
  /** The default key on a Mac, and elsewhere; null when it has none there (it starts off). */
  mac: string | null;
  other: string | null;
  /** Runs again while held (stepping through tabs). The rest run once per press: holding Ctrl+Shift+X mustn't close tab after tab. */
  repeats?: boolean;
}

/** The prefix's default. */
export const DEFAULT_PREFIX = 'Ctrl+]';

const chord = (id: string, label: string, group: ShortcutGroup, action: KeyAction, key: string): Shortcut =>
  ({ id: `${id}.chord`, label, group, kind: 'chord', action, mac: key, other: key });
const direct = (id: string, label: string, group: ShortcutGroup, action: KeyAction, key: string, repeats?: boolean): Shortcut =>
  ({ id, label, group, kind: 'direct', action, mac: key, other: key, ...(repeats ? { repeats } : {}) });
/** A Mac's own second key (⌘K): off elsewhere until the user gives it one. */
const macKey = (id: string, label: string, group: ShortcutGroup, action: KeyAction, key: string): Shortcut =>
  ({ id, label, group, kind: 'direct', action, mac: key, other: null });
const inbox = (key: InboxKey, label: string, combo: string): Shortcut =>
  ({ id: `inbox.${key}`, label, group: 'Inbox', kind: 'inbox', action: { type: 'inboxKey', key }, mac: combo, other: combo });

/** Every shortcut. For labels an action's first key on, in this order, is its key: a Mac's ⌘ keys come first. */
export const SHORTCUTS: readonly Shortcut[] = [
  direct('tab.new', 'New tab', 'Tabs', { type: 'newTab' }, 'Ctrl+Shift+O'),
  chord('tab.new', 'New tab', 'Tabs', { type: 'newTab' }, 'c'),
  direct('tab.close', 'Close the tab (stops its session or run)', 'Tabs', { type: 'close' }, 'Ctrl+Shift+X'),
  chord('tab.close', 'Close the tab (stops its session or run)', 'Tabs', { type: 'close' }, 'x'),
  chord('tab.rename', 'Rename the tab', 'Tabs', { type: 'rename' }, 'r'),
  direct('tab.next', 'Next tab', 'Tabs', { type: 'next' }, 'Ctrl+Shift+]', true),
  direct('tab.next.alt', 'Next tab (second key)', 'Tabs', { type: 'next' }, 'Ctrl+Tab', true),
  chord('tab.next', 'Next tab', 'Tabs', { type: 'next' }, 'n'),
  direct('tab.prev', 'Previous tab', 'Tabs', { type: 'prev' }, 'Ctrl+Shift+[', true),
  direct('tab.prev.alt', 'Previous tab (second key)', 'Tabs', { type: 'prev' }, 'Ctrl+Shift+Tab', true),
  chord('tab.prev', 'Previous tab', 'Tabs', { type: 'prev' }, 'p'),
  ...Array.from({ length: 9 }, (_, i) => chord(`tab.go${i + 1}`, `Go to tab ${i + 1}`, 'Tabs', { type: 'tab', index: i }, String(i + 1))),
  direct('needs-you', 'Next session that needs you', 'Tabs', { type: 'needsYou' }, 'Ctrl+Shift+A'),
  chord('needs-you', 'Next session that needs you', 'Tabs', { type: 'needsYou' }, 'a'),
  chord('switcher', 'Switch workspace', 'Tabs', { type: 'switcher' }, 'w'),

  macKey('palette.mac', 'Command palette (second key)', 'Go to', { type: 'palette' }, 'Meta+K'),
  direct('palette', 'Command palette', 'Go to', { type: 'palette' }, 'Ctrl+Shift+P'),
  chord('palette', 'Command palette', 'Go to', { type: 'palette' }, 'k'),
  direct('inbox', 'Inbox', 'Go to', { type: 'inbox' }, 'Ctrl+Shift+E'),
  chord('inbox', 'Inbox', 'Go to', { type: 'inbox' }, 'i'),
  direct('pm', 'Project manager', 'Go to', { type: 'pm' }, 'Ctrl+Shift+M'),
  chord('pm', 'Project manager', 'Go to', { type: 'pm' }, 'm'),
  chord('backlog', 'Tickets (backlog)', 'Go to', { type: 'backlog' }, 'l'),
  chord('board', 'Tickets (board)', 'Go to', { type: 'board' }, 'b'),
  chord('notes', 'Notes', 'Go to', { type: 'notes' }, 'o'),

  macKey('todos.mac', 'Todo list (second key)', 'Panels', { type: 'todos' }, 'Meta+.'),
  direct('todos', 'Todo list', 'Panels', { type: 'todos' }, 'Ctrl+Shift+D'),
  chord('todos', 'Todo list', 'Panels', { type: 'todos' }, 't'),
  direct('bottom-panel', 'Bottom panel', 'Panels', { type: 'bottomPanel' }, 'Ctrl+`'),

  inbox('next', 'Next item', 'J'),
  inbox('prev', 'Previous item', 'K'),
  inbox('open', "Open the item's ticket", 'O'),
  inbox('dismiss', 'Dismiss the item', 'E'),
  inbox('undo', 'Undo the last answer', 'U'),

  chord('help', 'Show the keyboard shortcuts', 'Help', { type: 'help' }, '?'),
];
