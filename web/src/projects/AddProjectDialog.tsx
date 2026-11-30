import { Button, Dialog, DialogActions } from '@ui';
import type { Project } from '../api/gen/Project';
import { routePath } from '../shell/route';
import { navigate } from '../shell/router';
import { AddProjectForm, type AddProjectMode } from './AddProjectForm';

/**
 * The add-project form in a modal (from the Sessions sidebar's "Add project", the "+" next to PROJECTS in Settings and
 * Get started). Escape, Close, Cancel or the backdrop closes it. `mode`: the way of adding it opens on. The form's
 * submit button goes in the footer after Cancel, like every create dialog's.
 */
export function AddProjectDialog({ onClose, onAdded, mode }: { onClose: () => void; onAdded: (p: Project) => void; mode?: AddProjectMode }) {
  return (
    <AddProjectForm autoFocus initialMode={mode} onAdded={(p) => { onAdded(p); onClose(); }} onLeave={onClose}
      onJoined={() => { onClose(); navigate(routePath({ view: 'settings', page: { kind: 'remote-projects' } })); }}
      frame={(body, s) => (
        <Dialog
          onClose={onClose}
          title="Add project"
          footer={s
            ? <DialogActions onCancel={onClose} action={s.action} form={s.form} pending={s.pending} disabled={s.disabled} />
            : <Button variant="secondary" onClick={onClose}>Cancel</Button>}
        >
          {body}
        </Dialog>
      )} />
  );
}
