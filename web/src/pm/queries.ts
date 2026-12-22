// The PM: its conversations and its notes, each one query shared by every screen that shows it.
import type { Whose } from '../notes/model';

export const pmKeys = {
  /** Every query of the PM's conversations. */
  pm: ['pm'] as const,
  /** The PM's conversations (`GET /api/pm`) with the `ended` newest ended ones. */
  list: (ended: number) => ['pm', 'list', ended] as const,
  /** One conversation with its whole journal. */
  one: (id: string | null) => ['pm', 'one', id] as const,
  /** Every query of notes: a write to one refreshes the lists and the note alike. */
  notes: ['pm-notes'] as const,
  /** Every list of notes (a saved note is put in its own query directly). */
  notesLists: ['pm-notes', 'list'] as const,
  notesList: (whose: Whose, q: string, limit: number) => ['pm-notes', 'list', whose, q, limit] as const,
  note: (id: string | null) => ['pm-notes', 'one', id] as const,
  /** The built-in PM checkpoint's settings (Settings → PM). */
  checkpoint: ['pm-checkpoint'] as const,
};
