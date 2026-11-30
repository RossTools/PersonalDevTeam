import { request } from './core';
import type { KeymapOverrides } from './gen/KeymapOverrides';

/** The user's keyboard shortcuts (Settings › Keyboard shortcuts): what they changed from PDT's defaults. */
export const keymapApi = {
  keymap: () => request<KeymapOverrides>('/api/keymap'),
  saveKeymap: (o: KeymapOverrides) => request<KeymapOverrides>('/api/keymap', { method: 'PUT', body: JSON.stringify(o) }),
};
