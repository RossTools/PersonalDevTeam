import { useQueryClient } from '@tanstack/react-query';
import { useId, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { Alert, Button, Field, Input } from '@ui';
import { api } from '../api/client';
import type { RemoteProjectView } from '../api/gen/RemoteProjectView';
import { useFormAction } from '../common/useAction';
import { useHostSettings } from '../host/queries';
import { invalidateProjects, projectKeys } from './queries';
import { RemoteAccessOff } from './RemoteAccessOff';

/**
 * Add project → Join a remote: joins a project another instance owns, with the owner's address and the pairing code
 * it shows (its Project Settings → Remote instances → Add instance). The owner reaches this instance through remote
 * access, so while it is off the form gives way to a link to turn it on (`onLeave` runs before going there).
 * On a page, its submit button goes under it.
 */
export function JoinRemoteProjectForm(props: JoinProps) {
  const { body, submit } = useJoinRemoteProjectForm(props);
  return (
    <div className="flex flex-col gap-3">
      {body}
      {submit && <Button variant="primary" type="submit" form={submit.form} disabled={submit.disabled} pending={submit.pending}>{submit.action}</Button>}
    </div>
  );
}

interface JoinProps {
  onJoined?: (v: RemoteProjectView) => void;
  onLeave?: () => void;
  autoFocus?: boolean;
}

/**
 * The join form and its submit button apart, for Add project's dialog to put the button in its footer. While remote
 * access is off there is no button (`null`).
 */
export function useJoinRemoteProjectForm({ onJoined, onLeave, autoFocus = false }: JoinProps): { body: ReactNode; submit: FormSubmit | null } {
  const qc = useQueryClient();
  const formId = useId();
  const errorRef = useRef<HTMLDivElement>(null);
  const host = useHostSettings();
  const [owner, setOwner] = useState('');
  const [code, setCode] = useState('');
  const join = useFormAction(async () => {
    const v = await api.joinRemoteProject({ ownerAddress: owner, code });
    setOwner('');
    setCode('');
    void qc.invalidateQueries({ queryKey: projectKeys.remote });
    // Joining adds a local project: the sidebar and project switcher list it (PDT-947).
    void invalidateProjects(qc);
    onJoined?.(v);
    return v;
  });
  const remote = host.data?.remote;
  if (remote && !remote.active) return { body: <RemoteAccessOff onLeave={onLeave} />, submit: null };
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!(await join.run())) requestAnimationFrame(() => errorRef.current?.focus());
  };
  return {
    body: <form id={formId} onSubmit={(e) => void submit(e)} aria-label="Join a remote project" className="flex flex-col gap-3">
      <Field label="Owner's address" hint="The other instance's tailnet name, e.g. studio.example.ts.net.">
        <Input required mono autoFocus={autoFocus} placeholder="studio.example.ts.net" value={owner} onChange={(e) => setOwner(e.target.value)} />
      </Field>
      <Field label="Pairing code" hint="Shown on the owner under the project's settings → Remote instances → Add instance.">
        <Input required mono className="uppercase placeholder:normal-case" maxLength={9} placeholder="ABCD-EFGH" value={code} onChange={(e) => setCode(e.target.value)} />
      </Field>
      {join.error && <div ref={errorRef} tabIndex={-1} className="outline-none"><Alert tone="error">{join.error}</Alert></div>}
    </form>,
    submit: { form: formId, action: join.pending ? 'Pairing…' : 'Join project', pending: join.pending, disabled: host.isPending },
  };
}

/** A form's submit button, for whatever lays the form out to place: the form's id, what it says, and its state. */
export interface FormSubmit {
  form: string;
  action: string;
  pending: boolean;
  disabled?: boolean;
}

