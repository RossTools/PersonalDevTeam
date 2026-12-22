import type { ReactNode } from 'react';
import { Button, EmptyState } from '@ui';

/**
 * A pane with nothing to show, built one way (PDT-678, PDT-952): the detail pane of a list view (Notes, Documents,
 * Workflows, Personas, Files, an empty Inbox) before anything is picked, a page whose item is gone, a conversation
 * not started. The view's icon, one line, and an outline New button when there is one to press (or another `action`,
 * such as Back).
 */
export function EmptyPane({ icon, children, newLabel, onNew, action }: {
  icon?: ReactNode;
  children: ReactNode;
  /** The button's text ("New note"); without `onNew` there is no button. */
  newLabel?: string;
  onNew?: () => void;
  /** Shown instead of New. */
  action?: ReactNode;
}) {
  return (
    <EmptyState icon={icon} className="mt-16 border-0" action={onNew ? <Button size="sm" onClick={onNew}>{newLabel}</Button> : action}>
      {children}
    </EmptyState>
  );
}
