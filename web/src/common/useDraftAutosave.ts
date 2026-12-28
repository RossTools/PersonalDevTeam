import { useCallback, useEffect, useRef, useState } from 'react';
import { toast, errorMessage, useLatest, type DraftState } from '@ui';

/** How long typing has to stop before a draft saves. */
export const AUTOSAVE_MS = 800;

/** A draft's text: a note's or a todo's title and body. */
export interface DraftText {
  title: string;
  body: string;
}

export interface DraftAutosaveOptions {
  /** The server's copy: undefined while it loads (or, for something not created yet, until its first save). */
  load: DraftText | undefined;
  /** Nothing to load: the draft starts empty and ready (a note not created yet). */
  blank?: boolean;
  /**
   * Saves `text`; `changes` are the fields that differ from what the server has. Answers with the server's copy of
   * it (which may differ: a title filled in, a body trimmed).
   */
  save: (text: DraftText, changes: Partial<DraftText>) => Promise<DraftText>;
  /** True when there is nothing to save to or nothing worth saving (a new note left empty): no save runs. */
  isEmpty?: (text: DraftText) => boolean;
  /** The fields to save; by default those that differ. A todo leaves out an empty title (it needs one). */
  changes?: (text: DraftText, saved: DraftText) => Partial<DraftText>;
  /** What the toast calls it when a save fails ("The note could not be saved"). */
  what: string;
  /** After a save, while the editor is still open. */
  onSaved?: () => void;
}

const changedFields = (t: DraftText, saved: DraftText): Partial<DraftText> => ({
  ...(t.title !== saved.title ? { title: t.title } : {}),
  ...(t.body !== saved.body ? { body: t.body } : {}),
});

/**
 * A title and body as edited here, saved by themselves (PDT-143, PDT-227): AUTOSAVE_MS after typing stops, on `flush`
 * (blur, Esc, Back) and when the editor goes away. The text comes from the server once; after that a polled copy only
 * replaces it when it changed elsewhere and nothing here is unsaved, so a poll never overwrites an edit. A save that
 * is asked for while one is on its way runs once that lands.
 */
export function useDraftAutosave({ load, blank = false, save: send, isEmpty, changes, what, onSaved }: DraftAutosaveOptions) {
  const [text, setText] = useState<DraftText>(() => load ?? { title: '', body: '' });
  const [ready, setReady] = useState(blank || load !== undefined);
  const [state, setState] = useState<DraftState>('saved');

  const textRef = useRef(text);
  textRef.current = text;
  // The text (as edited here) the server has; and the server's own copy of it (the title may have been filled in).
  const baseline = useRef<DraftText>(load ?? { title: '', body: '' });
  const sent = useRef<DraftText | null>(load ?? null);
  const readyRef = useRef(ready);
  const inFlight = useRef(false);
  const again = useRef(false);
  const stopped = useRef(false);
  const mounted = useRef(true);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  // Always defined, so the callbacks below (made once) call the caller's latest.
  const sendLatest = useLatest(send);
  const emptyLatest = useLatest((t: DraftText) => isEmpty?.(t) ?? false);
  const changesLatest = useLatest((t: DraftText, saved: DraftText) => (changes ?? changedFields)(t, saved));
  const savedLatest = useLatest(() => onSaved?.());
  const whatLatest = useLatest(() => what);

  const pending = () => changesLatest(textRef.current, baseline.current);
  const dirty = () => Object.keys(pending()).length > 0;

  // The server's copy: the first one fills the editor; later ones only when changed elsewhere and nothing is unsaved.
  const theirTitle = load?.title;
  const theirBody = load?.body;
  useEffect(() => {
    if (theirTitle === undefined || theirBody === undefined) return;
    const theirs = { title: theirTitle, body: theirBody };
    if (!readyRef.current) {
      readyRef.current = true;
      baseline.current = theirs;
      sent.current = theirs;
      setText(theirs);
      setReady(true);
      return;
    }
    if (inFlight.current || dirty()) return;
    if (sent.current && sent.current.title === theirs.title && sent.current.body === theirs.body) return;
    baseline.current = theirs;
    sent.current = theirs;
    setText(theirs);
  }, [theirTitle, theirBody]);

  const save = useCallback(async (): Promise<void> => {
    clearTimeout(timer.current);
    if (stopped.current) return;
    if (inFlight.current) {
      again.current = true;
      return;
    }
    if (!readyRef.current) return;
    const t = textRef.current;
    const patch = pending();
    if (Object.keys(patch).length === 0 || emptyLatest(t)) return;
    inFlight.current = true;
    if (mounted.current) setState('saving');
    try {
      const theirs = await sendLatest(t, patch);
      baseline.current = { ...baseline.current, ...patch };
      sent.current = theirs;
      if (mounted.current) {
        savedLatest();
        setState(dirty() ? 'pending' : 'saved');
      }
    } catch (e) {
      if (mounted.current) setState('error');
      toast.error(`The ${whatLatest()} could not be saved: ${errorMessage(e)}`);
    } finally {
      inFlight.current = false;
      if (again.current) {
        again.current = false;
        void save();
      }
    }
    // The refs carry everything that changes.
  }, []);

  // Typing stopped: save.
  useEffect(() => {
    if (!ready || !dirty()) return;
    timer.current = setTimeout(() => void save(), AUTOSAVE_MS);
    return () => clearTimeout(timer.current);
  }, [text, ready, save]);

  // Leaving (another note, Back, another view) saves what is unsaved.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (dirty()) void save();
    };
  }, [save]);

  const edit = useCallback((patch: Partial<DraftText>) => {
    setText((t) => ({ ...t, ...patch }));
    setState((s) => (s === 'saving' || s === 'error' ? s : 'pending'));
  }, []);

  /** Stops saving (it is being deleted). */
  const stop = useCallback(() => {
    stopped.current = true;
    clearTimeout(timer.current);
  }, []);

  return {
    ready,
    title: text.title,
    body: text.body,
    setTitle: (title: string) => edit({ title }),
    setBody: (body: string) => edit({ body }),
    state,
    flush: save,
    stop,
  };
}
