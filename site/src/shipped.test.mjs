// Claims on the site's own pages wait for the published docs (the newest release's) to describe them.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { CLAIMS, shipped } from './shipped.mjs';

const checkout = (path) => {
  try {
    return readFileSync(new URL(`../../docs/${path}`, import.meta.url), 'utf8');
  } catch {
    return null;
  }
};

test("every claim is in the checkout's docs, so it shows once a release ships them", () => {
  // A claim whose page or text main's docs no longer have would never show again: change its CLAIMS entry with the docs.
  for (const name of Object.keys(CLAIMS)) assert.ok(shipped(name, checkout), name);
});

test('a claim waits while the published docs lack its page or text', () => {
  const claims = {
    watchDocuments: { path: 'user/using-pdt/documents.md', text: '## Watch a document' },
    remoteProjects: { path: 'user/your-machine/remote-projects.md' },
  };
  const docs = { 'user/using-pdt/documents.md': '# Documents\n\n## Comment\n' };
  const read = (path) => docs[path] ?? null;
  assert.ok(!shipped('watchDocuments', read, claims));
  assert.ok(!shipped('remoteProjects', read, claims));
  docs['user/using-pdt/documents.md'] += '\n## Watch a document\n';
  docs['user/your-machine/remote-projects.md'] = '# Remote projects\n';
  assert.ok(shipped('watchDocuments', read, claims));
  assert.ok(shipped('remoteProjects', read, claims));
  assert.throws(() => shipped('nope', read, claims), /unknown claim/);
});
