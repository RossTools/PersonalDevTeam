import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { readStored, useStoredState, writeStored } from './storage';

afterEach(() => vi.restoreAllMocks());

const asPick = (v: string) => (v === 'b' ? v : undefined);

describe('stored choices', () => {
  it('reads the fallback when nothing, something unreadable or nothing at all can be read', () => {
    expect(readStored('k', asPick, 'a')).toBe('a');
    localStorage.setItem('k', 'zzz');
    expect(readStored('k', asPick, 'a')).toBe('a');
    localStorage.setItem('k', '{');
    expect(readStored('k', (v) => JSON.parse(v) as number, 1)).toBe(1);
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('blocked'); });
    expect(readStored('k', asPick, 'a')).toBe('a');
  });

  it('writes, removes on null, and keeps quiet when storage is blocked', () => {
    writeStored('k', 'b');
    expect(localStorage.getItem('k')).toBe('b');
    writeStored('k', null);
    expect(localStorage.getItem('k')).toBeNull();
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked'); });
    expect(() => writeStored('k', 'b')).not.toThrow();
  });

  it('keeps a state per key, written as it changes', () => {
    localStorage.setItem('one', 'b');
    const { result, rerender } = renderHook(({ k }) => useStoredState(k, asPick, 'a'), { initialProps: { k: 'one' } });
    expect(result.current[0]).toBe('b');
    rerender({ k: 'two' });
    expect(result.current[0]).toBe('a');
    act(() => result.current[1]((old) => (old === 'a' ? 'b' : 'a')));
    expect(result.current[0]).toBe('b');
    expect(localStorage.getItem('two')).toBe('b');
  });

  it('keeps the value for the page when storage is blocked', () => {
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked'); });
    const { result } = renderHook(() => useStoredState('k', asPick, 'a'));
    act(() => result.current[1]('b'));
    expect(result.current[0]).toBe('b');
  });
});
