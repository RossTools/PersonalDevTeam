import { describe, expect, it } from 'vitest';
import { firstPlainLine, lastPlainLine, plainLines, stripLine } from './markdownText';

describe('markdownText', () => {
  it('strips a line to plain text', () => {
    expect(stripLine('## **Bold** and _em_ with [a link](https://x.test) and ![pic](a.png)')).toBe('Bold and em with a link and pic');
    expect(stripLine('- [x] done `code`')).toBe('done code');
    expect(stripLine('> 1. quoted')).toBe('quoted');
  });

  it('keeps the lines with text, without fences or rules', () => {
    expect(plainLines('# Title\n\n```\ncode\n```\n---\n* item')).toEqual(['Title', 'code', 'item']);
  });

  it('gives the first and last lines', () => {
    expect(firstPlainLine('\n\n- **Shipped** [PDT-1](http://x)\nmore')).toBe('Shipped PDT-1');
    expect(firstPlainLine(null)).toBe('');
    expect(lastPlainLine('first\n- **last**\n\n')).toBe('last');
    expect(lastPlainLine('  \n ')).toBeNull();
  });
});
