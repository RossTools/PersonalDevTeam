// Astro drops the line break between text and an inline element on the next line, so "Start with\n<a>What PDT is</a>"
// renders as "Start withWhat PDT is". Prose that runs onto a link or other inline element keeps it on the same line
// or ends the line with {' '}.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const INLINE = /^\s*<(a|b|strong|em|i|code|kbd|span)[\s>]/;

function astroFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? astroFiles(join(dir, e.name)) : e.name.endsWith('.astro') ? [join(dir, e.name)] : [],
  );
}

test('no line of prose runs into an inline element on the next line', () => {
  const found = [];
  const src = fileURLToPath(new URL('.', import.meta.url));
  for (const file of astroFiles(src)) {
    const lines = readFileSync(file, 'utf8').split('\n');
    lines.forEach((line, i) => {
      if (i > 0 && INLINE.test(line) && /[\w,.;:?!)]$/.test(lines[i - 1])) found.push(`${relative(src, file)}:${i + 1}`);
    });
  }
  assert.deepEqual(found, []);
});
