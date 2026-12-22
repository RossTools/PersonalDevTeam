// Whether the main pointer is coarse (a finger): no hover, no HTML drag and drop, 44px targets. One home for the check.

import { useMediaQuery } from './mediaQuery';

const COARSE = '(pointer: coarse)';

/** Whether the pointer is coarse right now. For a handler; in render, read `useCoarsePointer()` (it follows changes). */
export function isCoarsePointer(): boolean {
  return typeof window !== 'undefined' && !!window.matchMedia?.(COARSE)?.matches;
}

/** Whether the pointer is coarse, kept current when it changes (a tablet's keyboard and trackpad attached). */
export function useCoarsePointer(): boolean {
  return useMediaQuery(COARSE);
}
