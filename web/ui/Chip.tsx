import type { HTMLAttributes, ReactNode, Ref } from 'react';
import { X } from 'lucide-react';
import { Button as AriaButton } from 'react-aria-components';
import { useKeepFocus } from '@ui/lib/focusLost';
import { cn } from '@ui/lib/utils';
import { IconButton } from './IconButton';
import { Tooltip } from './Tooltip';

const base =
  'inline-flex h-5 max-w-full min-w-0 shrink-0 items-center gap-1 rounded-md bg-muted px-1.5 font-mono text-meta text-foreground [&>svg]:size-3 [&>svg]:shrink-0 [&>svg]:text-muted-foreground';

const interactive = 'outline-none hover:bg-accent hover:text-link focus-visible:ring-2 focus-visible:ring-ring';

const removable =
  'inline-flex max-w-full min-w-0 shrink-0 items-center gap-1 rounded-sm bg-accent py-0.5 pr-0.5 pl-1.5 text-xs text-foreground [&>svg]:size-3 [&>svg]:shrink-0 [&>svg]:text-muted-foreground';

/**
 * A neutral mono label for keys, branches and labels. With `onRemove` it is a removable chip instead (a link to a
 * project or ticket, an active filter): plain text on the soft fill, with an × button named `removeLabel`; its
 * children may hold a `Link`, and a string truncates; once it is gone, focus goes to the next removable chip's ×, else
 * the one before, else the control beside it (the Filter or Add button). With `href` it is a link (http(s) links open in a new tab
 * with `rel=noreferrer` unless `external={false}`). With `onClick` it is a button (a ticket key that opens the ticket,
 * an attachment that opens a viewer); `pressable` makes it a button without an action of its own, the trigger of a
 * `MenuButton` or `Popover`. A link or button chip's hit area grows on touch screens. It forwards its ref and other
 * props (`data-slot`, a hover card's handlers) to the element.
 */
export function Chip({
  children,
  icon,
  href,
  external,
  title,
  className,
  'aria-label': ariaLabel,
  onRemove,
  removeLabel,
  onClick,
  pressable,
  ref,
  ...rest
}: Omit<HTMLAttributes<HTMLElement>, 'children' | 'title' | 'className' | 'aria-label' | 'onClick'> & {
  children: ReactNode;
  icon?: ReactNode;
  href?: string;
  external?: boolean;
  /** Makes it a button; not with `href` or `onRemove`. */
  onClick?: () => void;
  /** A button without an action of its own: a `MenuButton`'s or `Popover`'s trigger. */
  pressable?: boolean;
  title?: string;
  className?: string;
  'aria-label'?: string;
  ref?: Ref<HTMLElement>;
} & ({ onRemove?: undefined; removeLabel?: undefined } | {
  /** Makes it removable, with an × button; not with `href`. */
  onRemove: () => void;
  /** The × button's name: "Unlink PDT-42", "Clear the filter Stage: Review". */
  removeLabel: string;
})) {
  const keep = useKeepFocus();
  if (onRemove) {
    return (
      <span {...rest} ref={ref as Ref<HTMLSpanElement>} title={title} aria-label={ariaLabel} data-removable-chip className={cn(removable, className)}>
        {icon}
        {typeof children === 'string' ? <span className="min-w-0 truncate">{children}</span> : children}
        <IconButton
          label={removeLabel}
          size="xs"
          variant="ghost"
          onClick={(e) => {
            const chip = e.target.closest('[data-removable-chip]');
            keep(chip, chipInPlaceOf(chip));
            onRemove();
          }}
        >
          <X aria-hidden />
        </IconButton>
      </span>
    );
  }
  const content = (
    <>
      {icon}
      <span className="min-w-0 truncate">{children}</span>
    </>
  );
  if (href) {
    const ext = external ?? /^https?:\/\//.test(href);
    return (
      <a
        {...rest}
        ref={ref as Ref<HTMLAnchorElement>}
        href={href}
        title={title}
        aria-label={ariaLabel}
        target={ext ? '_blank' : undefined}
        rel={ext ? 'noreferrer' : undefined}
        className={cn(base, 'relative touch-hit', interactive, className)}
      >
        {content}
      </a>
    );
  }
  if (onClick || pressable) {
    // React Aria's Button drops the native title, so it shows as a Tooltip, as on Button.
    const button = (
      <AriaButton
        {...(rest as object)}
        ref={ref as Ref<HTMLButtonElement>}
        onPress={onClick}
        aria-label={ariaLabel}
        className={cn(base, 'relative touch-hit cursor-default', interactive, className)}
      >
        {content}
      </AriaButton>
    );
    return title ? <Tooltip content={title}>{button}</Tooltip> : button;
  }
  return (
    <span {...rest} ref={ref as Ref<HTMLSpanElement>} title={title} aria-label={ariaLabel} className={cn(base, className)}>
      {content}
    </span>
  );
}

/**
 * Where focus goes once a removable chip is gone: the × of the next removable chip beside it, else of the one before,
 * else the next control that takes focus (an Add button), else the one before (a Filter button).
 */
function chipInPlaceOf(chip: Element | null): () => HTMLElement | null | undefined {
  const row = chip?.parentElement;
  const at = row && chip ? [...row.children].indexOf(chip) : 0;
  return () => {
    const items = row?.isConnected ? [...row.children] : [];
    const near = [...items.slice(at), ...items.slice(0, at).reverse()];
    const x = near.find((el) => el.matches('[data-removable-chip]'));
    if (x) return [...x.querySelectorAll<HTMLElement>('button')].at(-1);
    for (const el of near) {
      const f = el.matches('button, a[href]') ? el as HTMLElement : el.querySelector<HTMLElement>('button, a[href]');
      if (f) return f;
    }
    return null;
  };
}
