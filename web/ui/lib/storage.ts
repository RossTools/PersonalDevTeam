// Choices kept in this browser (localStorage). Storage can be blocked (a private window) or hold something unreadable:
// then a read gives the fallback and a write keeps the choice for this page only.
import { useCallback, useState } from 'react';
import { useLatest } from './latest';

/** The value stored under `key`, parsed; `fallback` when there is none, it is blocked, or `parse` throws or gives undefined. */
export function readStored<T>(key: string, parse: (raw: string) => T | undefined, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    if (raw === null) return fallback;
    return parse(raw) ?? fallback;
  } catch {
    return fallback;
  }
}

/** Stores `raw` under `key` (null removes it); blocked storage keeps nothing. */
export function writeStored(key: string, raw: string | null): void {
  try {
    if (raw === null) localStorage.removeItem(key);
    else localStorage.setItem(key, raw);
  } catch {
    // Storage blocked: the choice lasts for this page only.
  }
}

/**
 * `useState` kept in this browser under `key` (read with `readStored`, written with `serialize`, `String` by default;
 * null removes it). A new `key` reads its own value.
 */
export function useStoredState<T>(
  key: string,
  parse: (raw: string) => T | undefined,
  fallback: T,
  serialize: (value: T) => string | null = String,
): [T, (next: T | ((old: T) => T)) => void] {
  const [state, setState] = useState(() => ({ key, value: readStored(key, parse, fallback) }));
  let current = state;
  if (state.key !== key) {
    current = { key, value: readStored(key, parse, fallback) };
    setState(current);
  }
  const write = useLatest(serialize);
  const set = useCallback(
    (next: T | ((old: T) => T)) =>
      setState((s) => {
        const value = typeof next === 'function' ? (next as (old: T) => T)(s.value) : next;
        writeStored(s.key, write(value));
        return { key: s.key, value };
      }),
    [write],
  );
  return [current.value, set];
}
