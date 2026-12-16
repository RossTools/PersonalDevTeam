// What test-setup.ts promises every test file.
import { expect, it, vi } from 'vitest';

const frame = () =>
  Promise.race([new Promise((r) => requestAnimationFrame(() => r('frame'))), new Promise((r) => setTimeout(() => r('none'), 500))]);

it('still runs animation frames after a test faked setTimeout while one was asked for', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
  requestAnimationFrame(() => {});
  vi.useRealTimers();
  expect(await frame()).toBe('frame');
});
