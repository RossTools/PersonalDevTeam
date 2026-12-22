// What the catalog and a plugin's page share (PDT-228): the icon, the status, the switch, and turning a plugin on,
// which asks for a connection straight away when it needs one and has none.
import { useId, useState, type ReactNode } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { Badge, Switch } from '@ui';
import { cn } from '@ui/lib/utils';
import { api } from '../api/client';
import { ConnectionDialog } from '../connections/ConnectionDialog';
import { useConnectionKinds } from '../connections/kinds';
import { STATUS_LABEL, STATUS_TONE, enabledWith, offWith, stuckOn, type Plugin } from './model';
import { pluginsKey } from './queries';

/** A plugin's letters on its own colour (the brand's, from the plugin: not a theme colour). */
export function PluginIcon({ p, size = 'md' }: { p: Plugin; size?: 'xs' | 'sm' | 'md' | 'lg' }) {
  return (
    <span
      aria-hidden
      // The plugin's colour is data from its declaration, like an avatar's.
      style={{ backgroundColor: p.icon.color }}
      className={cn(
        'grid shrink-0 place-items-center font-bold text-primary-foreground',
        size === 'xs' ? 'size-4 rounded-sm text-2xs leading-none' : size === 'sm' ? 'size-6 rounded-md text-xs' : size === 'md' ? 'size-8 rounded-lg text-sm' : 'size-12 rounded-xl text-heading',
        // Not in this build: only the icon fades; the name and text keep their contrast and the badge says why.
        !p.built && 'opacity-50',
      )}
    >
      {p.icon.letters}
    </span>
  );
}

/** The status, but for On and Off: the plugin's switch (or "Built in") already says those (PDT-695). */
export function PluginStatusBadge({ p }: { p: Plugin }) {
  if (p.status === 'on' || p.status === 'off') return null;
  return <Badge tone={STATUS_TONE[p.status]} className={cn(p.status === 'not_built' && 'border border-dashed border-border bg-transparent')}>{STATUS_LABEL[p.status]}</Badge>;
}

/**
 * The switch, or "Built in" for one of PDT's own that is always on. One a project uses as its forge stays on, and says
 * why: in its tooltip and its description (`reasonId` when the reason is already on screen, an unseen copy otherwise).
 */
export function PluginSwitch({ p, pending, onChange, reasonId }: { p: Plugin; pending: boolean; onChange: (on: boolean) => void; reasonId?: string }) {
  const ownId = useId();
  if (p.core && !p.canTurnOff) return <span className="shrink-0 text-xs text-muted-foreground">Built in</span>;
  const stuck = stuckOn(p);
  return (
    // A card opens its page on click: the switch is not part of that. Its 28px track takes taps 8px past it on touch
    // screens (touch-hit: 44px wide), so a near miss toggles it rather than opening the page.
    <span className="flex shrink-0" title={stuck ?? undefined} onClick={(e) => e.stopPropagation()}>
      <Switch className="touch-hit" aria-label={`Use ${p.label}`} aria-describedby={stuck ? (reasonId ?? ownId) : undefined} checked={p.enabled} disabled={!p.built || pending || stuck !== null} onChange={onChange} />
      {stuck && !reasonId && <span id={ownId} className="sr-only">{stuck}</span>}
    </span>
  );
}

/** Asks for a plugin's first connection once its kinds (which follow what is on) include it. */
function AskConnection({ p, kind, onClose }: { p: Plugin; kind: string; onClose: () => void }) {
  const kinds = useConnectionKinds();
  const k = kinds.kindOf(kind);
  if (!k) return null;
  return (
    <ConnectionDialog
      kind={kind}
      onClose={onClose}
      cancelLabel="Later"
      description={`${p.label} is on. Add a connection so its steps and tools can use it. You can do this later from its page.`}
    />
  );
}

/**
 * Turning plugins on and off. Turning on one that needs a connection and has none ([`needs_setup`] once it is on)
 * opens the add-connection dialog; closing it leaves the plugin in Needs setup.
 */
export function usePluginSwitch(plugins: Plugin[]): { toggle: (p: Plugin, on: boolean) => void; pending: boolean; error: Error | null; dialog: ReactNode } {
  const qc = useQueryClient();
  const [asking, setAsking] = useState<{ p: Plugin; kind: string } | null>(null);
  const set = useMutation({
    meta: { errorShown: true },
    mutationFn: ({ enabled, off }: { enabled: string[]; off: string[]; id: string; on: boolean }) => api.setIntegrations(enabled, off),
    onSuccess: (next, { id, on }) => {
      qc.setQueryData(pluginsKey, next);
      // Connection kinds, the node catalog, project settings and the personas' tools all follow what is on.
      void qc.invalidateQueries({ predicate: (q) => q.queryKey[0] !== pluginsKey[0] });
      const p = next.find((x) => x.id === id);
      if (on && p?.status === 'needs_setup' && p.connectionKinds.length > 0) setAsking({ p, kind: p.connectionKinds[0].id });
    },
  });
  return {
    toggle: (p, on) => set.mutate({ enabled: enabledWith(plugins, p.id, on), off: offWith(plugins, p.id, on), id: p.id, on }),
    pending: set.isPending,
    error: set.error,
    dialog: asking && <AskConnection p={asking.p} kind={asking.kind} onClose={() => setAsking(null)} />,
  };
}
