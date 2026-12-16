// Markdown as plain text, for one-line previews (a list row's secondary line, a card's snippet, a default title).

/** One line of Markdown as plain text: no heading, list, quote or task marks, emphasis, code ticks or link targets. */
export function stripLine(line: string): string {
  return line
    .replace(/^\s*(?:#{1,6}\s+|>\s?)+/, '')
    .replace(/^\s*(?:[-*+]|\d+[.)])\s+/, '')
    .replace(/^\[[ xX]\]\s+/, '')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/(\*\*|__|~~|`)/g, '')
    .replace(/(^|[\s(])[*_](\S)/g, '$1$2')
    .replace(/(\S)[*_](?=$|[\s).,;:!?])/g, '$1')
    .trim();
}

/** Markdown as plain text, one entry per non-empty line (code fences and rules dropped). */
export function plainLines(markdown: string): string[] {
  return markdown
    .split('\n')
    .filter((l) => !/^\s*(```|~~~|-{3,}\s*$|\*{3,}\s*$)/.test(l))
    .map(stripLine)
    .filter(Boolean);
}

/** The first line with text, as plain text ('' when there is none). */
export const firstPlainLine = (markdown: string | null) => plainLines(markdown ?? '')[0] ?? '';

/** The last line with text, as plain text (null when there is none). */
export const lastPlainLine = (markdown: string) => plainLines(markdown).at(-1) ?? null;
