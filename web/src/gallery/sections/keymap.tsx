import { useState } from 'react';
import { Page } from '@ui/Page';
import type { KeymapOverrides } from '../../api/gen/KeymapOverrides';
import { KeymapEditor } from '../../keymap/KeymapEditor';

/** Settings › Keyboard shortcuts, with a few changes made: click a key to record, a conflict (x on Rename), a terminal key (Ctrl+C). */
function KeymapDemo() {
  const [o, setO] = useState<KeymapOverrides>({ prefix: null, keys: { 'tab.close': 'Ctrl+Shift+Q', 'notes.chord': null } });
  return (
    <Page title="Keyboard shortcuts" description="Change any key, turn a shortcut off, or put it back.">
      <KeymapEditor overrides={o} onChange={setO} />
    </Page>
  );
}

export const section = { title: 'Keyboard shortcuts', order: 62, render: () => <KeymapDemo /> };
