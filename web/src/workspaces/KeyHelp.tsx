import { Fragment } from 'react';
import { Button, Kbd, Dialog, SectionLabel } from '@ui';
import { formatCombo } from '../keymap/combo';
import { keyHelp, useKeymap } from '../keymap/keymap';
import { routePath } from '../shell/route';
import { navigate } from '../shell/router';

/**
 * The keyboard shortcuts, by group, with the user's keys (Settings › Keyboard shortcuts), a way there to change them,
 * and Report a bug when `onReportBug` is given.
 */
export function KeyHelp({ onClose, onReportBug }: { onClose: () => void; onReportBug?: () => void }) {
  const km = useKeymap();
  const prefix = formatCombo(km.prefix, km.mac);
  const change = () => {
    onClose();
    navigate(routePath({ view: 'settings', page: { kind: 'keyboard-shortcuts' } }));
  };
  return (
    <Dialog
      onClose={onClose}
      title="Keyboard shortcuts"
      description={<>Press <Kbd>{prefix}</Kbd> then one key, or a one-step key. Press <Kbd>{prefix}</Kbd> twice to send it to the terminal.</>}
      size="md"
      footer={
        <>
          {onReportBug && <Button variant="secondary" onClick={onReportBug}>Report a bug…</Button>}
          <Button variant="secondary" onClick={change}>Change shortcuts…</Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        {keyHelp(km).map(({ group, rows }) => (
          <section key={group} aria-label={group} className="flex flex-col gap-1">
            <SectionLabel>{group}</SectionLabel>
            <dl className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-1 text-sm">
              {rows.map(({ label, keys }) => (
                <div key={label} className="contents">
                  <dt className="text-muted-foreground">{label}</dt>
                  <dd className="flex flex-wrap justify-end gap-1">
                    {keys.map((k, i) => (
                      <Fragment key={k}>
                        {i > 0 && <span aria-hidden className="text-muted-foreground">·</span>}
                        <Kbd>{k}</Kbd>
                      </Fragment>
                    ))}
                  </dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </div>
    </Dialog>
  );
}
