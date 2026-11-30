// Whether the main pointer is coarse (a finger): no hover, no HTML drag and drop, 44px targets. One home for the check.

import { useEffect, useState } from 'react';

const COARSE = '(pointer: coarse)';

/** Whether the pointer is coarse right now. For a handler; in render, read `useCoarsePointer()` (it follows changes). */
export function isCoarsePointer(): boolean {
  return typeof window !== 'undefined' && !!window.matchMedia?.(COARSE)?.matches;
}

/** Whether the pointer is coarse, kept current when it changes (a tablet's keyboard and trackpad attached). */
export function useCoarsePointer(): boolean {
  const [coarse, setCoarse] = useState(isCoarsePointer);
  useEffect(() => {
    const mq = window.matchMedia?.(COARSE);
    if (!mq) return;
    const on = () => setCoarse(mq.matches);
    on();
    mq.addEventListener?.('change', on);
    return () => mq.removeEventListener?.('change', on);
  }, []);
  return coarse;
}
