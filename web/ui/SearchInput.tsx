import { useEffect, useRef, type ReactNode, type RefObject } from 'react';
import { Search, X } from 'lucide-react';
import type { GroupProps } from 'react-aria-components';
import { cn } from './lib/utils';
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from './primitives/input-group';
import { Kbd as KbdPrimitive } from './primitives/kbd';

/** True when a key press belongs to whatever has focus (a text field, an editor, a terminal), not to page shortcuts. */
function typingInto(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target.closest('input, textarea, select, [role="textbox"], .xterm')) return true;
  return false;
}

/**
 * Focuses `ref` when `/` is pressed outside a text field or terminal (no modifiers). Idempotent; off when `enabled`
 * is false (e.g. while the view is hidden).
 */
function useSlashToFocus(ref: RefObject<HTMLInputElement | null>, enabled: boolean) {
  useEffect(() => {
    if (!enabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
      if (typingInto(e.target)) return;
      const input = ref.current;
      if (!input) return;
      e.preventDefault();
      input.focus();
      input.select();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [ref, enabled]);
}

export interface SearchInputProps {
  value: string;
  onChange: (value: string) => void;
  /** Placeholder and accessible name ("Search notes"). */
  label: string;
  /** The input, for the parent to focus it. */
  inputRef?: RefObject<HTMLInputElement | null>;
  /** `/` anywhere outside a text field focuses it, and a `/` hint shows while it is empty (default false). */
  slashToFocus?: boolean;
  /** sm 24px, md 28px (default); 44px on touch screens. */
  size?: 'sm' | 'md';
  /** Controls at its end, after Clear: toggles such as Match case. */
  trailing?: ReactNode;
  /** A `search` landmark of its own (default true); off inside a landmark that already is one (`FilterBar`). */
  landmark?: boolean;
  className?: string;
}

/**
 * A search box: a magnifier, the field, and a Clear button while there is text. Escape clears it, or leaves it when
 * it is already empty. `trailing` holds controls of its own at the end.
 */
export function SearchInput({
  value,
  onChange,
  label,
  inputRef,
  slashToFocus = false,
  size = 'md',
  trailing,
  landmark = true,
  className,
}: SearchInputProps) {
  const own = useRef<HTMLInputElement>(null);
  const ref = inputRef ?? own;
  useSlashToFocus(ref, slashToFocus);
  return (
    <InputGroup
      data-slot="search-input"
      // React Aria's Group types its role as group, region or presentation, and passes any role through.
      role={landmark ? ('search' as GroupProps['role']) : undefined}
      aria-label={landmark ? label : undefined}
      className={cn(size === 'sm' && 'h-control-sm', className)}
    >
      <InputGroupAddon>
        <Search aria-hidden />
      </InputGroupAddon>
      <InputGroupInput
        ref={ref}
        type="search"
        value={value}
        aria-label={label}
        aria-keyshortcuts={slashToFocus ? '/' : undefined}
        placeholder={label}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== 'Escape') return;
          e.preventDefault();
          if (value) {
            // Clearing is all this Escape does: a dialog or pane around it stays open.
            e.stopPropagation();
            onChange('');
          } else {
            e.currentTarget.blur();
          }
        }}
        className={cn('[&::-webkit-search-cancel-button]:appearance-none', size === 'sm' && 'text-xs')}
      />
      <InputGroupAddon align="inline-end" className="gap-0.5">
        {value ? (
          <InputGroupButton size="icon-xs" aria-label="Clear search" className="relative touch-hit" onPress={() => { onChange(''); ref.current?.focus(); }}>
            <X aria-hidden />
          </InputGroupButton>
        ) : (
          slashToFocus && <KbdPrimitive aria-hidden className="pointer-coarse:hidden">/</KbdPrimitive>
        )}
        {trailing}
      </InputGroupAddon>
    </InputGroup>
  );
}
