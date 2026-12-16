import { useCallback } from 'react';
import { useStoredState } from '@ui';
import type { ChangedFile } from '../api/gen/ChangedFile';

/** Per browser: the version of each file marked Viewed, per worktree. A file that changes since is unviewed. */
const key = (worktreeId: string) => `pdt.review.viewed.${worktreeId}`;

const NONE: Record<string, string> = {};

function parseMarks(raw: string): Record<string, string> | undefined {
  const v: unknown = JSON.parse(raw);
  return v && typeof v === 'object' ? (v as Record<string, string>) : undefined;
}

export function useViewed(worktreeId: string) {
  const [marks, setMarks] = useStoredState(key(worktreeId), parseMarks, NONE, JSON.stringify);
  const isViewed = useCallback((f: ChangedFile) => marks[f.path] === f.version, [marks]);
  const setViewed = useCallback(
    (f: ChangedFile, on: boolean) => {
      setMarks((m) => {
        const next = { ...m };
        if (on) next[f.path] = f.version;
        else delete next[f.path];
        return next;
      });
    },
    [setMarks],
  );
  return { isViewed, setViewed };
}
