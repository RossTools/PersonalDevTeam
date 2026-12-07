import { useEffect, useRef, type ReactNode } from 'react';
import { toast as sonner } from 'sonner';
import { Toaster as ToasterPrimitive } from './primitives/sonner';

/**
 * Render once (in AppShell). Toasts float above everything (`--pdt-z-toast`) and never move the layout. On a desktop
 * they sit high enough to clear the bars fixed at the bottom of a view (an Inbox item's action bar, a conversation's
 * composer), so a toast never covers Deny or Send; phones keep Sonner's own offset.
 */
export function Toaster() {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = box.current!;
    // Whether focus is in the toasts, from where it is: a focused Undo or × that closes its toast leaves the page,
    // and WebKit fires no blur for that, so it is looked at again whenever focus moves or a toast comes or goes.
    focusedIn = () => el.contains(document.activeElement);
    const refocus = () => hold('focus', focusedIn());
    const seen = () => hold('hidden', document.hidden);
    const toasts = new MutationObserver(refocus);
    toasts.observe(el, { childList: true, subtree: true });
    document.addEventListener('focusin', refocus);
    document.addEventListener('focusout', refocus);
    document.addEventListener('visibilitychange', seen);
    return () => {
      toasts.disconnect();
      document.removeEventListener('focusin', refocus);
      document.removeEventListener('focusout', refocus);
      document.removeEventListener('visibilitychange', seen);
      focusedIn = () => false;
      // Gone with what was over it or in it.
      hold('hover', false);
      hold('focus', false);
    };
  }, []);
  return (
    <div
      ref={box}
      className="contents"
      onPointerEnter={() => hold('hover', true)}
      onPointerLeave={() => hold('hover', false)}
    >
      <ToasterPrimitive position="bottom-right" closeButton offset={{ bottom: '8rem', right: '1.5rem' }} />
    </div>
  );
}

/**
 * A toast with an action (an Undo that replaced a confirm) stays at least this long, so a keyboard or screen-reader
 * user can get to its button (WCAG 2.2.1).
 */
const ACTION_MIN = 10_000;

// Toasts with an action run on these timers instead of Sonner's, which pauses on hover but not while focus is in a
// toast: all of them pause while the pointer is over the toasts, focus is in them or the page is hidden.
type Timer = { left: number; since: number | null; handle?: ReturnType<typeof setTimeout> };
const timers = new Map<string | number, Timer>();
const holds = new Set<'hover' | 'focus' | 'hidden'>();
let focusedIn = () => false;

function run(id: string | number, t: Timer) {
  if (t.since !== null) return;
  t.since = Date.now();
  t.handle = setTimeout(() => { timers.delete(id); sonner.dismiss(id); }, t.left);
}

function stop(t: Timer) {
  if (t.since === null) return;
  clearTimeout(t.handle);
  t.left -= Date.now() - t.since;
  t.since = null;
}

function hold(why: 'hover' | 'focus' | 'hidden', on: boolean) {
  if (on) holds.add(why);
  else holds.delete(why);
  for (const [id, t] of timers) {
    if (holds.size > 0) stop(t);
    else run(id, t);
  }
}

function forget(id: string | number) {
  const t = timers.get(id);
  if (t) stop(t);
  timers.delete(id);
}

export interface ToastOptions {
  /** One button on the toast ("Retry", "Open settings"). */
  action?: { label: string; onClick: () => void };
  description?: ReactNode;
  /** Replaces the kind's icon (a question's "?"). */
  icon?: ReactNode;
  /** Milliseconds; errors stay longer by default, and one with an `action` at least 10 s. */
  duration?: number;
}

function opts(o: ToastOptions | undefined, defaultDuration?: number) {
  return {
    description: o?.description,
    icon: o?.icon,
    duration: o?.duration ?? defaultDuration,
    action: o?.action ? { label: o.action.label, onClick: () => o.action!.onClick() } : undefined,
  };
}

function show(kind: 'success' | 'error' | 'info', message: ReactNode, o: ToastOptions | undefined, defaultDuration?: number) {
  const base = opts(o, defaultDuration);
  if (!base.action || base.duration === Infinity) return sonner[kind](message, base);
  const id = sonner[kind](message, { ...base, duration: Infinity, onDismiss: (t) => forget(t.id) });
  forget(id);
  const t: Timer = { left: Math.max(base.duration ?? 0, ACTION_MIN), since: null };
  timers.set(id, t);
  hold('focus', focusedIn());
  if (holds.size === 0) run(id, t);
  return id;
}

/** Results and errors of background actions: `toast.error(e.message, { action: { label, onClick } })`. */
export const toast = {
  success: (message: ReactNode, o?: ToastOptions) => show('success', message, o),
  error: (message: ReactNode, o?: ToastOptions) => show('error', message, o, 8000),
  info: (message: ReactNode, o?: ToastOptions) => show('info', message, o),
  dismiss: (id?: string | number) => {
    if (id === undefined) [...timers.keys()].forEach(forget);
    else forget(id);
    return sonner.dismiss(id);
  },
};
