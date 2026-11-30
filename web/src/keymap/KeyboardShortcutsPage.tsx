// Settings › Keyboard shortcuts (PDT-805): the user's keys for every shortcut, saved on the host as they change.
import { Alert, Page } from '@ui';
import { QueryStatus } from '../common/QueryStatus';
import { KeymapEditor } from './KeymapEditor';
import { useKeymapOverrides, useSaveKeymap } from './queries';

export function KeyboardShortcutsPage() {
  const overrides = useKeymapOverrides();
  const save = useSaveKeymap();
  return (
    <Page
      crumb="Settings"
      title="Keyboard shortcuts"
      description="Change any key, turn a shortcut off, or put it back. Changes apply at once, in every browser that opens PDT."
    >
      <QueryStatus query={overrides} what="Keyboard shortcuts" skeleton="h-48">{(o) => (
        <KeymapEditor overrides={o} onChange={(next) => save.mutate(next)} />
      )}</QueryStatus>
      {save.error && <Alert tone="error">Couldn't save the change: {save.error.message}</Alert>}
    </Page>
  );
}
