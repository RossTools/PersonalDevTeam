import { useCallback, useLayoutEffect, useRef } from 'react';

/**
 * The latest `f`, behind a function that never changes: for a callback prop read from an effect or a listener, so the
 * effect needn't rerun when the caller passes a new closure. Undefined while `f` is.
 */
export function useLatest<A extends unknown[], R>(f: (...args: A) => R): (...args: A) => R;
export function useLatest<A extends unknown[], R>(f: ((...args: A) => R) | undefined): ((...args: A) => R) | undefined;
export function useLatest<A extends unknown[], R>(f: ((...args: A) => R) | undefined) {
  const ref = useRef(f);
  useLayoutEffect(() => {
    ref.current = f;
  });
  const stable = useCallback((...args: A) => ref.current!(...args), []);
  return f ? stable : undefined;
}
