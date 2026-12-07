import { test } from 'node:test';
import assert from 'node:assert/strict';
import { rewriteLink } from './remark-docs-links.mjs';
import { MOVED, USER_SECTIONS, docId, isPublished, presentSections } from './docs-pages.mjs';

const REPO = 'https://github.com/RossTools/PersonalDevTeam/blob/main';

test('links between published docs go to their pages', () => {
  assert.equal(rewriteLink('testing.md', 'dev/architecture.md'), '/docs/dev/testing/');
  assert.equal(rewriteLink('invariants.md#agents', 'dev/architecture.md'), '/docs/dev/invariants/#agents');
  assert.equal(rewriteLink('../SDLC.md', 'dev/architecture.md'), '/docs/sdlc/');
  assert.equal(rewriteLink('dev/architecture.md', 'SDLC.md'), '/docs/dev/architecture/');
});

test('the user docs are the main docs, without user/ in their paths', () => {
  assert.equal(rewriteLink('install.md', 'user/getting-started/first-run.md'), '/docs/getting-started/install/');
  assert.equal(rewriteLink('../automation/the-pm.md#ask', 'user/getting-started/next-steps.md'), '/docs/automation/the-pm/#ask');
  assert.equal(rewriteLink('README.md', 'user/getting-started/install.md'), `${REPO}/docs/user/getting-started/README.md`);
  assert.equal(rewriteLink('../README.md', 'user/getting-started/install.md'), `${REPO}/docs/user/README.md`);
});

test('the base path is kept', () => {
  assert.equal(rewriteLink('testing.md', 'dev/architecture.md', '/pdt'), '/pdt/docs/dev/testing/');
});

test('links to unpublished files go to GitHub', () => {
  assert.equal(rewriteLink('run-config.md', 'SDLC.md'), `${REPO}/docs/run-config.md`);
  assert.equal(rewriteLink('prompts/set-up-project.md', 'SDLC.md'), `${REPO}/docs/prompts/set-up-project.md`);
  assert.equal(rewriteLink('../../AGENTS.md#rules', 'dev/architecture.md'), `${REPO}/AGENTS.md#rules`);
});

test('absolute links and anchors are left alone', () => {
  for (const href of ['https://example.com/a.md', '#notifications', '/api/guides/agents', 'mailto:x@y.z']) {
    assert.equal(rewriteLink(href, 'dev/architecture.md'), href);
  }
});

test('which docs are published', () => {
  assert.ok(isPublished('SDLC.md'));
  assert.ok(isPublished('dev/architecture.md'));
  assert.ok(!isPublished('reference/tickets.md'));
  assert.ok(!isPublished('run-config.md'));
  assert.ok(!isPublished('prompts/coder.md'));
  assert.ok(isPublished('user/getting-started/install.md'));
  assert.ok(!isPublished('user/README.md'));
  assert.equal(docId('SDLC.md'), 'docs/sdlc');
  assert.equal(docId('user/getting-started/install.md'), 'docs/getting-started/install');
  assert.equal(docId('user/troubleshooting/troubleshooting.md'), 'docs/troubleshooting');
  assert.equal(MOVED['/docs/contributing/contributing/'], '/docs/contributing/');
});

test('the sidebar leaves out pages the published docs lack', () => {
  const all = presentSections(() => true);
  assert.deepEqual(
    all.map((s) => s.pages),
    USER_SECTIONS.map((s) => s.pages),
  );
  assert.ok(all.every((s) => typeof s.summary === 'string'));
  assert.match(all.find((s) => s.dir === 'your-machine').summary, /remote projects/);
  const sections = presentSections((p) => p !== 'user/your-machine/remote-projects.md' && !p.startsWith('user/troubleshooting/'));
  const machine = sections.find((s) => s.dir === 'your-machine');
  assert.ok(!machine.pages.includes('remote-projects'));
  assert.doesNotMatch(machine.summary, /remote projects/);
  assert.match(machine.summary, /^Updates, remote access from a phone or another computer, GitHub,/);
  assert.ok(machine.pages.includes('settings'));
  assert.ok(!sections.some((s) => s.dir === 'troubleshooting'));
  assert.deepEqual(sections.find((s) => s.dir === 'contributing').more, USER_SECTIONS.at(-1).more);
});
