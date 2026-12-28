// @vitest-environment node
// Guard rails for the design system: colours come from tokens.css, sizes and
// layers from the theme, confirmations from useConfirm, and features build on '@ui' rather than the libraries under it.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const web = dirname(dirname(fileURLToPath(new URL('./lint.test.ts', import.meta.url))));

function files(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === 'gen' || name === 'node_modules' ? [] : files(path);
    return /\.(tsx?|css)$/.test(name) && !/\.test\.tsx?$/.test(name) ? [path] : [];
  });
}

const sources = [...files(join(web, 'src')), ...files(join(web, 'ui'))]
  // Forward slashes on every OS, so the path checks below work on Windows too.
  .map((path) => ({ path: relative(web, path).split(sep).join('/'), text: readFileSync(path, 'utf8') }))
  .filter(({ path }) => path !== 'ui/tokens.css' && path !== 'ui/shadcn.css' && path !== 'src/lint.test.ts');

function offenders(pattern: RegExp, only: (path: string) => boolean = () => true) {
  return sources
    .filter(({ path }) => only(path))
    .flatMap(({ path, text }) =>
      text.split('\n').flatMap((line, i) => (pattern.test(line) ? [`${path}:${i + 1}: ${line.trim()}`] : [])),
    );
}

/**
 * JSX opening tags (`<Name …>`), each on one line however many lines it spans in the file, so a rule sees all of a
 * tag's props. The tag ends at the first `>` outside quotes and braces (an arrow's `=>` in a prop is inside braces).
 */
function jsxTags(text: string): { line: number; tag: string }[] {
  const found: { line: number; tag: string }[] = [];
  for (const m of text.matchAll(/<[A-Za-z][\w.]*/g)) {
    let depth = 0;
    let quote: string | null = null;
    let end = -1;
    for (let i = m.index + m[0].length; i < text.length && i < m.index + 4000; i++) {
      const c = text[i];
      if (quote) {
        if (c === quote) quote = null;
      } else if (depth === 0 && (c === '"' || c === "'")) {
        quote = c;
      } else if (c === '{') {
        depth++;
      } else if (c === '}') {
        depth--;
      } else if (c === '>' && depth === 0) {
        end = i;
        break;
      }
    }
    if (end < 0) continue;
    const line = text.slice(0, m.index).split('\n').length;
    found.push({ line, tag: text.slice(m.index, end + 1).replace(/\s*\n\s*/g, ' ') });
  }
  return found;
}

/** Like `offenders`, but tests each whole JSX opening tag (props on several lines too) rather than each line. */
function tagOffenders(pattern: RegExp, only: (path: string) => boolean = () => true) {
  return sources
    .filter(({ path }) => only(path) && path.endsWith('.tsx'))
    .flatMap(({ path, text }) => jsxTags(text).flatMap(({ line, tag }) => (pattern.test(tag) ? [`${path}:${line}: ${tag}`] : [])));
}

/**
 * Files still waiting to move onto the rule: a rule's offenders outside them must be none, and each file listed must
 * still offend, so the list shrinks as callers move.
 */
function expectOnly(found: string[], allowed: string[]) {
  const file = (line: string) => line.slice(0, line.indexOf(':'));
  expect(found.filter((line) => !allowed.includes(file(line)))).toEqual([]);
  expect(allowed.filter((path) => !found.some((line) => file(line) === path))).toEqual([]);
}

const outsideUi = (p: string) => !p.startsWith('ui/');

describe('design system rules', () => {
  it('defines colours only in tokens.css', () => {
    // Hex and rgb()/hsl() literals, and black/white utilities. CodeViewer and the terminal theme read tokens through
    // var(--pdt-*), which is fine.
    expect(
      offenders(
        /#[0-9a-fA-F]{3,8}\b(?![\w-])|\b(rgba?|hsla?)\(|(?<![\w-])(bg|text|border|divide|ring|ring-offset|outline|fill|stroke|shadow|from|via|to|caret|accent|decoration|placeholder)-(black|white)\b/,
      ),
    ).toEqual([]);
    // Tailwind's own palette (`bg-red-500`, `text-zinc-400`) bypasses the tokens and their dark-mode values.
    const palette = 'red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose|slate|gray|zinc|neutral|stone';
    expect(offenders(new RegExp(`(?<![\\w-])[a-z-]+-(${palette})-\\d{2,3}\\b`))).toEqual([]);
  });

  it('colours accent text with text-link: text-primary is the fill colour, too light for text in dark mode', () => {
    expect(offenders(/(?<![\w-])text-primary(?![\w-])/)).toEqual([]);
  });

  it('uses theme sizes and layers, not arbitrary ones', () => {
    // Any arbitrary type size (`text-[13px]`, `text-[0.8rem]/5`) and layer.
    expect(offenders(/\btext-\[[\d.]|\bz-\[/)).toEqual([]);
    // App layers come from --pdt-z-*; a small z-10 inside a primitive only stacks that component's own parts.
    expect(offenders(/(?<![\w-])z-\d+\b/, (p) => !p.startsWith('ui/primitives/'))).toEqual([]);
  });

  it('keeps to the type scale: text-heading and text-title, never text-lg or larger', () => {
    expect(offenders(/(?<![\w-])text-(lg|[2-9]?xl)(?![\w-])/, (p) => !p.startsWith('ui/primitives/'))).toEqual([]);
  });

  it('shadows with shadow-popover, shadow-dialog or shadow-card, not Tailwind\'s scale', () => {
    expect(offenders(/(?<![\w-])shadow-(2xs|xs|sm|md|lg|xl|2xl|inner)(?![\w-])/)).toEqual([]);
  });

  it('sizes touch controls with control-touch and control-lg, not h-11 or h-12', () => {
    // h-12 that isn't a control (a thumbnail, a bar, a textarea's starting height) waits here for a better name.
    expectOnly(offenders(/(?<![\w-])(min-|max-)?(h|size)-1[12](?![\w-])/), [
      'src/host/BugReportDialog.tsx',
      'src/plugins/parts.tsx',
      'src/sessions/EndedBar.tsx',
      'src/tickets/TicketsView.tsx',
      'ui/ImageThumb.tsx',
    ]);
  });

  it('grows a small button or link on touch screens, with touch-hit or a pointer-coarse size', () => {
    // A button or link sized 12-20px on the same line as its tag (a chevron, an icon toggle) is too small to tap.
    const small = /<(AriaButton|button|a)\b(?!.*\b(touch-hit|pointer-coarse:)).*(?<![\w:\]-])(size|h|w)-[345](?![\w.-])/;
    expect(offenders(small)).toEqual([]);
    // The same across a tag whose props span several lines.
    expect(tagOffenders(small)).toEqual([]);
  });

  it('fills hover with bg-accent, the soft hover fill', () => {
    expectOnly(offenders(/(?<![\w-])hover:bg-(muted|surface-2)(?![\w-])/, outsideUi), [
      'src/notes/NotePage.tsx',
      'src/todos/TodoRow.tsx',
      'src/workspaces/WorkspaceBar.tsx',
    ]);
  });

  it('labels a group with SectionLabel, not a hand-made uppercase tracked label', () => {
    const tracked = /(?<![\w-])uppercase(?![\w-]).*(?<![\w-])tracking-|(?<![\w-])tracking-.*(?<![\w-])uppercase(?![\w-])/;
    expect(offenders(tracked, outsideUi)).toEqual([]);
  });

  it('confirms with useConfirm, never window.confirm', () => {
    expect(offenders(/\bwindow\.confirm\(|\bconfirm\(\s*['"`]/)).toEqual([]);
  });

  it("merges classes with web/ui/lib/utils' cn, which knows our theme names", () => {
    expect(offenders(/from ['"]cn['"]/)).toEqual([]);
  });

  it('turns movement off under motion-reduce', () => {
    // Animations, transforms and layout transitions: the same class string also says `motion-reduce:`. Colour and
    // opacity transitions don't move anything; index.css's reduced-motion rule shortens them too.
    const moves = /(?<![\w-])(animate-(in|out|spin|pulse|pulse-slow|bounce|ping)|transition-transform|transition-\[[^\]]+\]|transition)(?=[\s'"`])/;
    expect(
      offenders(moves, (p) => p.endsWith('.tsx')).filter((line) => !line.includes('motion-reduce:')),
    ).toEqual([]);
  });

  it('builds overlays from @ui, never a hand-rolled role="dialog", menu, listbox or tooltip', () => {
    // @ui's Dialog, Sheet, Popover, Menu, Select and Tooltip move focus in, trap or restore it and close on Escape. A
    // CSS selector naming the role (`[role="dialog"]`) is fine.
    expect(offenders(/(?<![[\w-])role=\{?['"`](alertdialog|dialog|menu|listbox|tooltip)['"`]/, outsideUi)).toEqual([]);
  });

  it('builds tabs from Tabs and folds with Disclosure, never <details>', () => {
    // Editor-style tabs that are dragged, renamed or closed are the one hand-built tab list (web/ui/README.md).
    expectOnly(offenders(/(?<![[\w-])role=\{?['"`](tab|tablist|tabpanel)['"`]/, outsideUi), [
      'src/documents/BesidePanel.tsx',
      'src/workspaces/WorkspaceBar.tsx',
    ]);
    expect(offenders(/<details[\s>]/, outsideUi)).toEqual([]);
  });

  it('folds with Disclosure, never a Button that says Show or Hide', () => {
    // A fold's trigger says aria-expanded and controls its panel; a hand-made one says neither.
    expect(offenders(/<Button\b.*\?\s*['"`](Hide|Show)\b/, outsideUi)).toEqual([]);
  });

  it("lists a card's items as SectionList rows, never hand-built wrapping rows", () => {
    // A SectionItem is an <li> of a counted list, at the other lists' height, with a meta line and a ref for focus.
    expect(offenders(/<div\b[^>]*className="flex flex-wrap items-center gap-[\d.]+ py-1"/, outsideUi)).toEqual([]);
    expect(offenders(/className="[^"]*\bw-full pl-2 text-xs\b/, outsideUi)).toEqual([]);
  });

  it('dims only disabled controls, also in a lookup table of state classes', () => {
    // `merged: 'bg-primary opacity-60'`: a state shown by dimming. Hover reveals (`opacity-0 group-hover:opacity-100`)
    // aren't states.
    expect(offenders(/^\s*\w+: ['"`][^'"`]*(?<![\w:/-])opacity-[1-9]/)).toEqual([]);
  });

  it('links with Link, never a raw <a>', () => {
    // Markdown renders its own links (a document's, a file's); IssueLinks' row truncates the URL itself.
    expectOnly(offenders(/<a[\s>]/, outsideUi), ['src/common/Markdown.tsx', 'src/tickets/IssueLinks.tsx']);
  });

  it("downloads with @ui's download (ui/lib/download.ts), never a hand-made <a download>", () => {
    expectOnly(offenders(/\bcreateElement\(\s*['"]a['"]\s*\)/), ['ui/lib/download.ts']);
  });

  it("formats times and dates with ui/lib/time.ts, never the browser's own toLocale… or Intl.DateTimeFormat", () => {
    // A number's toLocaleString (a byte count) is fine. A todo's due day ("Mon 2 Nov") is a date without a time.
    expectOnly(offenders(/\btoLocale(Date|Time)String\(|\bDate\([^)]*\)\.toLocaleString\(|\bIntl\.DateTimeFormat\b/), [
      'src/todos/model.ts',
      'ui/lib/time.ts',
    ]);
  });

  it('ticks times in render: relativeTime() in a component is given useNow()', () => {
    // Without `now`, its text is fixed at the render, and data that stops changing (a quiet instance) never redraws it.
    expect(offenders(/\brelativeTime\([^,()]*\)/, (p) => outsideUi(p) && p.endsWith('.tsx'))).toEqual([]);
  });

  it("capitalizes with common/text.ts' capitalize", () => {
    expectOnly(offenders(/(\.charAt\(0\)|\[0\]|\.slice\(0,\s*1\))\.toUpperCase\(\)/), ['src/common/text.ts']);
  });

  it('sizes a Button or IconButton with its size and compact, not an h-5 or h-6 class', () => {
    expect(offenders(/<(Icon)?Button\b[^>]*\bclassName=[^>]*(?<![\w-])(h|size)-[56](?![\w-])/)).toEqual([]);
    // The same across a tag whose props span several lines (an icon's size inside it, `[&_svg]:size-6`, is fine).
    expect(tagOffenders(/^<(Icon)?Button\b.*\bclassName=.*(?<![\w-]|\]:)(h|size)-[56](?![\w-])/)).toEqual([]);
  });

  it('searches with SearchInput, not a Search icon placed over an Input, nor a plain Input named for searching', () => {
    expect(tagOffenders(/^<Search\b.*(?<![\w-])absolute(?![\w-])/, outsideUi)).toEqual([]);
    // SearchInput gives every search box the magnifier, Clear, Escape and `/`. An Input labelled or prompting
    // "Search …" or "Filter …" is one without them.
    expect(tagOffenders(/^<Input\b.*\b(aria-label|placeholder)=\{?['"`](Search|Filter)\b/, outsideUi)).toEqual([]);
  });

  it('shows an empty pane with EmptyPane, not a restyled page-sized EmptyState', () => {
    expect(tagOffenders(/^<EmptyState\b.*\bclassName=.*(?<![\w-])mt-16(?![\w-])/, (p) => outsideUi(p) && p !== 'src/common/EmptyPane.tsx')).toEqual([]);
  });

  it('shows keys with Kbd, not a raw <kbd>', () => {
    expect(offenders(/<kbd[\s>]/, outsideUi)).toEqual([]);
  });

  it('keeps compact Buttons to banners and toolbars, so touch screens get a 44px target everywhere else', () => {
    // A Button's `compact` prop, inline or on a line of its own in a multi-line tag.
    expectOnly(offenders(/<(Icon)?Button\b.*\scompact\b|^\s*compact\s*$/, outsideUi), [
      'src/documents/SheetEditor.tsx', // the Sheet tools toolbar
      'src/gallery/sections/tickets.tsx', // the bulk action bar
      'src/host/NewBuildBanner.tsx',
      'src/host/UpdateBanner.tsx',
      'src/keymap/KeymapEditor.tsx', // key chips, so a row of keys stays a row
      'src/tickets/Attempt.tsx', // the finish Banner
      'src/tickets/FilterFields.tsx', // the filter bar
      'src/tickets/TicketView.tsx', // the auto-start Banner
      'src/tickets/TicketsView.tsx', // the filter bar and the bulk action bar
    ]);
  });

  it('ticks the chosen menu entry with `checked`, not a ✓ typed into its label', () => {
    expect(offenders(/\blabel:[^,]*✓/, outsideUi)).toEqual([]);
  });

  it('builds controls from @ui, not a raw <button>', () => {
    // A list of things to open is a List of ListRows, a menu in a popover a MenuList, a choice of a few a
    // SegmentedControl, and anything that navigates a Link. A hidden submit button is fine. These files still
    // hand-style theirs and wait to move.
    expectOnly(offenders(/<button\b(?![^>]*\bhidden\b)/, outsideUi), [
      'src/common/AttachmentViews.tsx',
      'src/common/PlacePicker.tsx',
      'src/documents/BesidePanel.tsx',
      'src/documents/DocumentPage.tsx',
      'src/files/FileSearch.tsx',
      'src/gallery/sections/overlays.tsx',
      'src/host/StorageSettings.tsx',
      'src/terminal/TerminalView.tsx',
      'src/tickets/Board.tsx',
      'src/tickets/PhoneTicket.tsx',
      'src/todos/DuePicker.tsx',
      'src/todos/TodoRow.tsx',
      'src/workspaces/WorkspaceBar.tsx',
    ]);
  });

  it('names a <span> or <p> with aria-label only when it has a role: screen readers skip the label on a bare one', () => {
    // An icon-only marker is role="img"; a count or a caption says the rest in sr-only text.
    expect(tagOffenders(/^<(span|p)\b(?![^>]*\brole=)[^>]*\saria-label=/)).toEqual([]);
  });

  it('draws state and unread dots with StatusDot and UnseenDot, not a hand-made rounded-full dot', () => {
    // The stepper's current-stage mark sits inside its ring: a shape, not a dot of its own.
    expect(offenders(/<span\b[^>]*className="[^"]*\brounded-full\b/, (p) => outsideUi(p) && p !== 'src/common/StageStepper.tsx')
      .filter((line) => /(?<![\w-])size-(1\.5|2)(?![\w-])/.test(line))).toEqual([]);
  });

  it("shows a query's failure with QueryStatus or LoadError, not a bare error Alert or a hand-made alert line", () => {
    // In place of the content (an early return, a ternary) it is a load failure: "X could not be loaded: …", with
    // Retry. A form's or action's error beside its control stays an Alert. In place of the content: any element with
    // the raw message, after any wording.
    expect(offenders(/(\breturn\b|\.(error|isError)\s*\?).*(?<!\$)\{\w+\.error\.message\}/, outsideUi)).toEqual([]);
    // Load wording in an error Alert ("Could not load …", "… could not read it") or a full EmptyState (an inline
    // EmptyState is a list's failed line), and a raw error as an empty state.
    expect(offenders(/<Alert tone="error"[^>]*>.*\b(could ?n[o']t|can'?t|cannot) (be )?(load|read)/i, outsideUi)).toEqual([]);
    expect(offenders(/<EmptyState\b(?![^>]*size="inline").*\b(could ?n[o']t|can'?t|cannot) (be )?load/i, outsideUi)).toEqual([]);
    expect(offenders(/<EmptyState\b.*(?<!\$)\{\w+\.error\.message\}/, outsideUi)).toEqual([]);
    expect(offenders(/<p role="alert"/, outsideUi)).toEqual([]);
  });

  it('keeps React Aria, Base UI, React Flow and the primitives behind @ui', () => {
    expect(
      offenders(/from ['"](react-aria-components|react-aria|react-stately|@base-ui\/react[^'"]*|@xyflow\/react[^'"]*|@ui\/primitives[^'"]*)['"]/, (p) => !p.startsWith('ui/')),
    ).toEqual([]);
  });
});

describe('query rules', () => {
  it('keys queries from their area\'s key factory (`<area>/queries.ts`), never an array literal elsewhere', () => {
    // A literal key in a screen drifts from the area's (another key, other options, a write that misses it):
    // docs/dev/architecture.md "Web queries".
    expect(offenders(/\bqueryKey:\s*\[|QueryData\(\s*\[/, (p) => p.startsWith('src/') && !p.endsWith('/queries.ts'))).toEqual([]);
  });

  it('builds query keys in the key factories, not in a screen', () => {
    // A key built beside its query (`const KEY = ['stuck-agents']`) is the same drift as a literal one. These files
    // still keep their own and wait to move theirs into their area's queries.ts.
    const built = /\b(const|let) \w*([kK]ey|KEY)\w*\s*=\s*(\[\s*(['"]|\.\.\.\w*([kK]ey|KEY))|\([^)]*\)\s*=>\s*\[)/;
    expectOnly(offenders(built, (p) => p.startsWith('src/') && !p.endsWith('/queries.ts')), [
      'src/host/StartAtLogin.tsx',
      'src/plugins/AccountSignIn.tsx',
    ]);
  });
});

describe('shared helpers', () => {
  it('keeps choices in this browser with ui/lib/storage.ts, never localStorage by hand', () => {
    // readStored/writeStored/useStoredState read blocked storage and unreadable values as the fallback.
    expect(offenders(/\blocalStorage\.(getItem|setItem|removeItem)\b/, (p) => p !== 'ui/lib/storage.ts')).toEqual([]);
  });

  it('opens the file picker with useFilePicker, never a hand-made <input type="file">', () => {
    expect(offenders(/type=["']file["']/, (p) => p !== 'ui/lib/filePicker.tsx')).toEqual([]);
  });

  it('reads a callback prop from an effect through useLatest, never a ref assigned in render', () => {
    expect(offenders(/^\s*\w+\.current = on[A-Z]\w*;$/)).toEqual([]);
  });
});
