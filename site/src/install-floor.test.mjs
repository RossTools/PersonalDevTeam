import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { installFloor, SCRIPTS, withFloor } from './install-floor.mjs';

const source = (name) => readFileSync(new URL(`../public/${name}`, import.meta.url), 'utf8');

test('each script has its empty floor once, and the build sets it', () => {
  assert.match(withFloor('install.sh', source('install.sh'), '1.2.3'), /\n\tmin_version="1\.2\.3"\n\tmin_version="\$\{PDT_INSTALL_MIN_VERSION:-\$min_version\}"\n/);
  assert.match(withFloor('install.ps1', source('install.ps1'), '1.2.3'), /\n {4}\$minVersion = '1\.2\.3'\n/);
  for (const name of Object.keys(SCRIPTS)) assert.equal(withFloor(name, source(name), '987.654.321').split('987.654.321').length, 2);
});

test('a floor that is not X.Y.Z, or a script without its line, is an error', () => {
  assert.throws(() => withFloor('install.sh', source('install.sh'), '1.2.3-nightly.1'), /not X\.Y\.Z/);
  assert.throws(() => withFloor('install.sh', '#!/bin/sh\n', '1.2.3'), /has 0 lines/);
});

/** Runs the integration's build hook on a built site holding the two scripts; returns them and what it logged. */
function build(t, floor) {
  const dir = mkdtempSync(join(tmpdir(), 'pdt-install-floor-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  for (const name of Object.keys(SCRIPTS)) writeFileSync(join(dir, name), source(name));
  const logged = [];
  const logger = { info: (m) => logged.push(m), warn: (m) => logged.push(`warn: ${m}`) };
  installFloor(floor).hooks['astro:build:done']({ dir: pathToFileURL(`${dir}/`), logger });
  const out = Object.fromEntries(Object.keys(SCRIPTS).map((n) => [n, readFileSync(join(dir, n), 'utf8')]));
  return { out, logged };
}

test('the build writes the floor into both published scripts', (t) => {
  const { out, logged } = build(t, 'v0.10.2');
  assert.match(out['install.sh'], /\tmin_version="0\.10\.2"\n/);
  assert.match(out['install.ps1'], / {4}\$minVersion = '0\.10\.2'\n/);
  assert.deepEqual(logged, ['the install scripts take no release older than 0.10.2']);
});

test('without a floor the scripts go out as they are, with a warning', (t) => {
  const { out, logged } = build(t, '');
  for (const name of Object.keys(SCRIPTS)) assert.equal(out[name], source(name));
  assert.match(logged[0], /^warn: no PDT_INSTALL_FLOOR/);
});
