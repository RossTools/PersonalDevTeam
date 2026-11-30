import { act, renderHook, waitFor } from '@testing-library/react';
import { QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createQueryClient } from '../common/queryClient';
import { getKeymap, NO_CHANGES, setOverrides } from './keymap';
import { keymapKeys, useKeymapSync, useSaveKeymap } from './queries';

afterEach(() => {
  setOverrides(NO_CHANGES);
  vi.unstubAllGlobals();
});

const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { 'content-type': 'application/json' } });

describe('useSaveKeymap', () => {
  it("keeps the new keys while a poll that left before the save comes back with the old ones", async () => {
    const saved = { prefix: null, keys: { 'tab.close': 'Ctrl+Shift+Q' } };
    let answerPoll: (r: Response) => void = () => {};
    let gets = 0;
    vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit) => {
      if (init?.method === 'PUT') return Promise.resolve(json(saved));
      gets += 1;
      // The first load answers at once; the next (a poll) hangs until the save is under way.
      return gets === 1 ? Promise.resolve(json(NO_CHANGES)) : new Promise<Response>((r) => { answerPoll = r; });
    }));
    const qc = createQueryClient({ defaultOptions: { queries: { retry: false } } });
    const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
    const { result } = renderHook(() => ({ sync: useKeymapSync(), save: useSaveKeymap() }), { wrapper });
    await waitFor(() => expect(gets).toBe(1));
    void qc.refetchQueries({ queryKey: keymapKeys.overrides });
    await waitFor(() => expect(gets).toBe(2));
    await act(async () => { await result.current.save.mutateAsync(saved); });
    await act(async () => { answerPoll(json(NO_CHANGES)); await Promise.resolve(); });
    expect(getKeymap().keys.get('tab.close')).toBe('Ctrl+Shift+Q');
    expect(qc.getQueryData(keymapKeys.overrides)).toEqual(saved);
  });
});
