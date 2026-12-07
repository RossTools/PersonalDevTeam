// Claims on the site's own pages (landing, Features, Privacy) about features main has but the newest stable release
// may not. Those pages deploy from main, while the published user docs and the Download buttons are the release's
// (site/README.md "Which docs the site publishes"), so a claim shows only once the published docs describe it: when
// `path` (under docs/) exists and, if given, contains `text`. The deploy puts docs/user back to the release first, so
// the claim appears with the release that ships it; local builds and CI see main's docs and show it.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

export const CLAIMS = {
  watchDocuments: { path: 'user/using-pdt/documents.md', text: '## Watch a document' },
  agentsChangeDocuments: { path: 'user/using-pdt/documents.md', text: '**Agents change documents without asking**' },
  remoteProjects: { path: 'user/your-machine/remote-projects.md' },
};

/** The text of a file under docs/, or null. The site builds from site/, as the docs collection reads `../docs`. */
export function readDoc(path) {
  try {
    return readFileSync(resolve('../docs', path), 'utf8');
  } catch {
    return null;
  }
}

/** Whether the published docs describe the claim named `name` (a key of CLAIMS). */
export function shipped(name, read = readDoc) {
  const claim = CLAIMS[name];
  if (!claim) throw new Error(`unknown claim ${name}`);
  const text = read(claim.path);
  return text !== null && (!claim.text || text.includes(claim.text));
}
