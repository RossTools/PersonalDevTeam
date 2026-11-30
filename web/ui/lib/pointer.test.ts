import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { isCoarsePointer, useCoarsePointer } from './pointer';

/** A `(pointer: coarse)` query that can change, as when a tablet's keyboard and trackpad come off. */
function stubPointer(coarse: boolean) {
  const listeners = new Set<() => void>();
  const mq = {
    get matches() { return coarse; },
    addEventListener: (_: string, l: () => void) => listeners.add(l),
    removeEventListener: (_: string, l: () => void) => listeners.delete(l),
  };
  vi.stubGlobal('matchMedia', (query: string) => (query === '(pointer: coarse)' ? mq : { matches: false }));
  return (next: boolean) => {
    coarse = next;
    listeners.forEach((l) => l());
  };
}

describe('coarse pointer', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('reads the pointer now', () => {
    stubPointer(true);
    expect(isCoarsePointer()).toBe(true);
  });

  it('follows the pointer when it changes', () => {
    const set = stubPointer(false);
    const { result } = renderHook(() => useCoarsePointer());
    expect(result.current).toBe(false);
    act(() => set(true));
    expect(result.current).toBe(true);
    act(() => set(false));
    expect(result.current).toBe(false);
  });
});
