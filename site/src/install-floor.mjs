// The install scripts' floor: the oldest release their newest one may be (public/install.sh `min_version`,
// public/install.ps1 `$minVersion`). pages.yml looks up the newest published stable release (by version, not the one
// GitHub marks latest) and passes it as PDT_INSTALL_FLOOR; the build writes it into the copies it publishes, so a
// release marked latest that is older than what was current at the deploy is refused. A published release, not the
// newest tag: a tag comes before its release is built, and a failed release leaves one behind. release.yml redeploys
// the site when it publishes a release, which moves the floor up. Without PDT_INSTALL_FLOOR (a local build, CI's) the
// scripts go out without a floor.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

/** Each script, and its floor's line as the repository has it (empty). */
export const SCRIPTS = {
  'install.sh': { empty: '\tmin_version=""\n', set: (v) => `\tmin_version="${v}"\n` },
  'install.ps1': { empty: "    $minVersion = ''\n", set: (v) => `    $minVersion = '${v}'\n` },
};

/** `text` (the script `name`) with its floor set to `version` (X.Y.Z). Throws when its floor's line isn't there once. */
export function withFloor(name, text, version) {
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error(`install floor: ${version} is not X.Y.Z`);
  const { empty, set } = SCRIPTS[name];
  const parts = text.split(empty);
  if (parts.length !== 2) throw new Error(`install floor: ${name} has ${parts.length - 1} lines ${JSON.stringify(empty)}, not one`);
  return parts.join(set(version));
}

/** The Astro integration: sets the floor in the built site's scripts to `floor` (vX.Y.Z or X.Y.Z; empty: none). */
export function installFloor(floor = process.env.PDT_INSTALL_FLOOR ?? '') {
  return {
    name: 'install-floor',
    hooks: {
      'astro:build:done': ({ dir, logger }) => {
        if (!floor) {
          logger.warn('no PDT_INSTALL_FLOOR: the install scripts have no version floor');
          return;
        }
        const version = floor.replace(/^v/, '');
        for (const name of Object.keys(SCRIPTS)) {
          const path = fileURLToPath(new URL(name, dir));
          writeFileSync(path, withFloor(name, readFileSync(path, 'utf8'), version));
        }
        logger.info(`the install scripts take no release older than ${version}`);
      },
    },
  };
}
