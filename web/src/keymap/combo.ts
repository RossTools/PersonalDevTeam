// Key combinations as the keymap writes them ("Ctrl+Shift+P", "Meta+K", "Ctrl+]"), read from a key press and shown
// in labels. A combination is its modifiers in a fixed order (Ctrl, Alt, Shift, Meta), then one key: a capital letter,
// a digit, the unshifted punctuation mark on a US layout ("]" for Shift+]), or a named key ("Tab", "Space", "F5").

const MODIFIERS = ['Ctrl', 'Alt', 'Shift', 'Meta'] as const;
type Modifier = (typeof MODIFIERS)[number];

/** Keys that only modify another. */
export const MODIFIER_KEYS = new Set(['Control', 'Shift', 'Alt', 'Meta', 'AltGraph', 'CapsLock', 'Fn', 'OS']);

/** What Shift types over each US punctuation and digit key, back to the key itself. */
const SHIFTED: Record<string, string> = {
  '}': ']', '{': '[', '>': '.', '<': ',', '?': '/', ':': ';', '"': "'", '~': '`', '_': '-', '+': '=', '|': '\\',
  '!': '1', '@': '2', '#': '3', '$': '4', '%': '5', '^': '6', '&': '7', '*': '8', '(': '9', ')': '0',
};
const PUNCTUATION = new Set([']', '[', '.', ',', '/', ';', "'", '`', '-', '=', '\\']);
const NAMED = new Set([
  'Tab', 'Enter', 'Space', 'Backspace', 'Delete', 'Insert', 'Home', 'End', 'PageUp', 'PageDown',
  'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Escape',
  ...Array.from({ length: 12 }, (_, i) => `F${i + 1}`),
]);
/** The physical keys, for a layout whose letters aren't Latin (Cyrillic) or whose punctuation sits elsewhere. */
const CODES: Record<string, string> = {
  BracketRight: ']', BracketLeft: '[', Period: '.', Comma: ',', Slash: '/', Semicolon: ';', Quote: "'",
  Backquote: '`', Minus: '-', Equal: '=', Backslash: '\\', Space: 'Space', Tab: 'Tab', Enter: 'Enter',
};

function keyOfCode(code: string): string | null {
  const letter = /^Key([A-Z])$/.exec(code);
  if (letter) return letter[1];
  const digit = /^Digit([0-9])$/.exec(code);
  if (digit) return digit[1];
  return CODES[code] ?? (NAMED.has(code) ? code : null);
}

/** The key as typed: a Latin letter or a US mark wins over where it sits (Dvorak); null for anything else. */
function keyOfTyped(key: string): string | null {
  if (/^[a-z]$/i.test(key)) return key.toUpperCase();
  if (/^[0-9]$/.test(key)) return key;
  if (key === ' ') return 'Space';
  if (SHIFTED[key]) return SHIFTED[key];
  if (PUNCTUATION.has(key) || NAMED.has(key)) return key;
  return null;
}

function withModifiers(e: KeyboardEvent, key: string): string {
  const on: Record<Modifier, boolean> = { Ctrl: e.ctrlKey, Alt: e.altKey, Shift: e.shiftKey, Meta: e.metaKey };
  return [...MODIFIERS.filter((m) => on[m]), key].join('+');
}

/**
 * The combinations a key press may be, best first: as typed, then by its physical key when the typed key isn't a
 * Latin letter (a Cyrillic letter on P is P). Empty for a modifier on its own.
 */
export function combosOf(e: KeyboardEvent): string[] {
  if (MODIFIER_KEYS.has(e.key)) return [];
  const typed = keyOfTyped(e.key);
  const physical = keyOfCode(e.code);
  const out: string[] = [];
  if (typed) out.push(withModifiers(e, typed));
  if (physical && physical !== typed && !/^[A-Z]$/.test(typed ?? '')) out.push(withModifiers(e, physical));
  return out;
}

/** The combination a key press is, for recording: as typed, else the physical key. */
export function comboOf(e: KeyboardEvent): string | null {
  return combosOf(e)[0] ?? null;
}

/** A combination's modifiers and key ("Ctrl++" is Ctrl and +). */
export function parseCombo(combo: string): { mods: Set<Modifier>; key: string } {
  const plus = combo.endsWith('++') || combo === '+';
  const parts = (plus ? combo.slice(0, -1) : combo).split('+');
  const key = plus ? '+' : parts.pop() ?? '';
  return { mods: new Set(parts.filter((p): p is Modifier => (MODIFIERS as readonly string[]).includes(p))), key };
}

/**
 * Whether `combo` is one a press can be (`combosOf`): modifiers in order, then a capital letter, a digit, an unshifted
 * mark or a named key. pdt-core's `keymap` refuses the rest too.
 */
export function isCombo(combo: string): boolean {
  const parts = combo.split('+');
  const key = parts.pop() ?? '';
  let last = -1;
  for (const p of parts) {
    const i = (MODIFIERS as readonly string[]).indexOf(p);
    if (i <= last) return false;
    last = i;
  }
  return /^[A-Z0-9]$/.test(key) || PUNCTUATION.has(key) || key === 'Space' || NAMED.has(key);
}

/** Whether `key` is one a chord can answer to (`chordKeyOf`): one character as typed, or a named key. */
export function isChordKey(key: string): boolean {
  return ([...key].length === 1 && /^[^\s\p{Cc}]$/u.test(key)) || key === 'Space' || NAMED.has(key);
}

/** Whether a combination holds Ctrl, Alt or Meta (Shift alone still types). */
export function hasCommandModifier(combo: string): boolean {
  const { mods } = parseCombo(combo);
  return mods.has('Ctrl') || mods.has('Alt') || mods.has('Meta');
}

const KEY_NAMES: Record<string, string> = { ArrowUp: '↑', ArrowDown: '↓', ArrowLeft: '←', ArrowRight: '→', Escape: 'Esc' };

/** How a combination reads in a label: "Ctrl+Shift+P"; on a Mac, Meta is ⌘ and Alt ⌥ ("⌘K", "⌥⌘P"). */
export function formatCombo(combo: string, mac: boolean): string {
  const { mods, key } = parseCombo(combo);
  const name = KEY_NAMES[key] ?? key;
  let out = '';
  for (const m of MODIFIERS) {
    if (!mods.has(m)) continue;
    if (mac && m === 'Meta') out += '⌘';
    else if (mac && m === 'Alt') out += '⌥';
    else out += `${m}+`;
  }
  return out + name;
}

/** How a chord's key (what follows the prefix, as typed: "c", "?") reads. */
export function formatChordKey(key: string): string {
  return key === ' ' ? 'Space' : KEY_NAMES[key] ?? key;
}

/** The key a chord answers to, from a press after the prefix (as typed, Shift included: "?" not "Shift+/"). */
export function chordKeyOf(e: KeyboardEvent): string | null {
  if (MODIFIER_KEYS.has(e.key)) return null;
  return e.key === ' ' ? 'Space' : e.key;
}
