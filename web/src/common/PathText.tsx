import { Copy } from 'lucide-react';
import { IconButton } from '@ui';
import { cn } from '@ui/lib/utils';
import { copyToClipboard } from './clipboard';

/** The home folder written `~`: `/Users/me/work` → `~/work`, `/home/me/x`, `C:\Users\me\x` → `~\x`. */
export function tildePath(path: string): string {
  const m = /^(?:\/Users\/[^/]+|\/home\/[^/]+|[A-Za-z]:\\Users\\[^\\]+)(?=[/\\]|$)/.exec(path);
  return m ? `~${path.slice(m[0].length)}` : path;
}

/** `path` split before its last part (either separator: Windows paths are native): `['~/work', '/app']`. */
export function splitPath(path: string): [head: string, tail: string] {
  const cut = Math.max(path.lastIndexOf('/', path.length - 2), path.lastIndexOf('\\', path.length - 2));
  return cut > 0 ? [path.slice(0, cut), path.slice(cut)] : ['', path];
}

/**
 * A path on one line in mono, the home folder as `~`, cut in the middle when it doesn't fit: the folders shrink and
 * the last part stays (it is what tells one folder from the next). The full path is in the tooltip; `copy` adds a
 * Copy button for a path that is the row's value.
 */
export function PathText({ path, copy, className }: { path: string; copy?: boolean; className?: string }) {
  const [head, tail] = splitPath(tildePath(path));
  return (
    <span className={cn('flex min-w-0 items-center gap-1 font-mono', className)}>
      <span className="flex min-w-0" title={path}>
        {head && <span className="truncate">{head}</span>}
        <span className="max-w-full shrink-0 truncate">{tail}</span>
      </span>
      {copy && (
        <IconButton size="sm" label="Copy the path" onClick={() => void copyToClipboard(path, 'Path copied')}>
          <Copy aria-hidden />
        </IconButton>
      )}
    </span>
  );
}
