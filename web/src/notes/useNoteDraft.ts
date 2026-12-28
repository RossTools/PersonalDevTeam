import { useRef, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { api } from '../api/client';
import type { PmNote } from '../api/gen/PmNote';
import { useDraftAutosave, type DraftText } from '../common/useDraftAutosave';
import { titleFor, type Whose } from './model';
import { useNote } from './useNotes';
import { pmKeys } from '../pm/queries';

/** What a note not created yet is created with (read when its first save runs). */
export interface NewNoteOptions {
  kind: Whose;
  /** A project id; null: host-wide. */
  project: string | null;
  pinned: boolean;
  /** Called once the first save has created it, with its id. */
  onCreated: (id: string) => void;
}

/**
 * A note's title and body as edited here, saved as typed (useDraftAutosave, PDT-143). A note that doesn't exist yet
 * (`initialId` null) is created by its first save, and only once something is written.
 */
export function useNoteDraft(initialId: string | null, newNote: NewNoteOptions) {
  const qc = useQueryClient();
  const [noteId, setNoteId] = useState(initialId);
  const one = useNote(noteId);
  const server = one.data;
  const idRef = useRef(initialId);
  // The id a save just created, told to the page once the save is back.
  const created = useRef<string | null>(null);

  const save = async ({ title, body }: DraftText): Promise<DraftText> => {
    const id = idRef.current;
    let n: PmNote;
    if (id) {
      n = await api.patchPmNote(id, { title: titleFor(title, body), body });
    } else {
      n = await api.createPmNote({
        title: titleFor(title, body),
        body,
        ...(newNote.kind === 'user' ? { kind: 'user' as const } : {}),
        ...(newNote.pinned ? { pinned: true } : {}),
        ...(newNote.project ? { project: newNote.project } : {}),
      });
      idRef.current = n.id;
      created.current = n.id;
    }
    // A poll already on its way has the copy from before the save: it would land after this and put that text back.
    await qc.cancelQueries({ queryKey: pmKeys.note(n.id) });
    qc.setQueryData(pmKeys.note(n.id), n);
    // Only the lists show it otherwise: the note's own query has it now, and the PM's conversations didn't change.
    void qc.invalidateQueries({ queryKey: pmKeys.notesLists });
    return { title: n.title, body: n.body };
  };

  const draft = useDraftAutosave({
    load: server ? { title: server.title, body: server.body } : undefined,
    blank: initialId === null,
    save,
    // Nothing is created for a note left empty.
    isEmpty: (t) => idRef.current === null && !t.title.trim() && !t.body.trim(),
    what: 'note',
    onSaved: () => {
      const id = created.current;
      if (!id) return;
      created.current = null;
      setNoteId(id);
      newNote.onCreated(id);
    },
  });

  return {
    /** The note's id; null until a new note's first save. */
    noteId,
    /** The server's copy: undefined while loading (or not created), null once it is gone. */
    server,
    loadError: one.isError ? one.error : null,
    ...draft,
  };
}
