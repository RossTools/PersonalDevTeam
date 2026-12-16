import { useState } from 'react';
import { listRows } from '@ui/lib/focusLost';
import { List, ListHeading, ListRow, RelativeTime, Skeleton, Spinner, UnseenDot, WatchMark, useMenuAt } from '@ui';
import { ListColumnHeader } from '../common/ListColumnHeader';
import { PHONE_QUERY, useMediaQuery } from '../common/useMediaQuery';
import { useAllWatches } from '../common/Watch';
import { plural } from '../common/text';
import { InlineRename } from '../common/InlineRename';
import { firstPlainLine } from '../common/markdownText';
import { RowField } from '../common/RowField';
import { earlier, isUnread, openConversations, REASON_LABEL, resetting, shownConversation, usePm, usePmActions, useShownRef, useViaLabel, type PmSelection } from './usePm';
import { LoadError } from '../common/QueryStatus';

/** Ended conversations the list shows; the rest are under "All ended conversations". */
const RECENT_ENDED = 5;

/**
 * The PM view's list column (PDT-149): the open conversations (the most recently active first, an unread one in bold
 * with a dot and a working one with a spinner, PDT-205; each renamed, reset or closed from its menu), New conversation, then
 * the recently ended ones (their journal's first line). On a phone it is the PM's first screen. The notes have a view of their own (PDT-143).
 */
export function PmList({ selection, onSelect, onNew }: {
  selection: PmSelection;
  onSelect: (s: PmSelection) => void;
  onNew: () => void;
}) {
  const pm = usePm();
  const phone = useMediaQuery(PHONE_QUERY);
  const viaLabel = useViaLabel();
  const sessions = pm.data?.sessions ?? [];
  const open = openConversations(sessions);
  const ended = earlier(sessions);
  // The ended conversations the poll leaves out (only the newest are listed).
  const older = pm.data?.endedUnlisted ?? 0;
  const shown = shownConversation(sessions, pm.data?.current?.id, selection)?.session.id ?? null;
  const watches = useAllWatches().data;
  /** How many things each conversation watches. */
  const watching = (id: string) => watches?.filter((w) => w.sessionId === id).length ?? 0;
  const { openMenu, menu } = useMenuAt();
  const [renaming, setRenaming] = useState<string | null>(null);
  const onShow = useShownRef(shown);
  const { rename, close, reset } = usePmActions((id) => {
    if (id === shown) onSelect('current');
  }, (id, fresh) => {
    // The fresh conversation takes the old one's place on screen too, if it is still there (PDT-308).
    if (id === onShow.current) onSelect(fresh);
  });
  return (
    <div className="flex flex-col gap-0.5 pb-1">
      {/* A phone has New conversation under the top bar's ⋯. */}
      <ListColumnHeader title="Project manager" newLabel="New conversation" {...(phone ? {} : { onNew })} />
      {pm.isPending && <Skeleton lines={3} label="Loading the PM" />}
      <LoadError what="The PM" error={pm.error} />
      <List aria-label="PM conversations" onAction={(id) => onSelect(String(id))}>
        {open.map((info) => {
          const unread = isUnread(info, shown);
          return <ListRow
            key={info.session.id}
            id={info.session.id}
            textValue={info.title}
            title={renaming === info.session.id ? (
              <RowField>
                <InlineRename
                  label="Conversation name"
                  initial={info.title}
                  onCommit={(t) => { setRenaming(null); rename(info.session.id, t); }}
                  onCancel={() => setRenaming(null)}
                  returnFocus={() => listRows(document.querySelector('[aria-label="PM conversations"]')).find((r) => r.dataset.key === info.session.id)}
                />
              </RowField>
            ) : info.title}
            current={shown === info.session.id}
            bold={unread}
            trailing={unread ? <UnseenDot label="New reply" />
              : info.session.activity === 'working' ? <Spinner decorative className="size-3 text-muted-foreground" /> : undefined}
            secondary={<>
              {watching(info.session.id) > 0 && (
                <WatchMark title={`Watching ${plural(watching(info.session.id), 'thing')}`} className="mr-1 align-[-2px]" />
              )}
              {resetting(info) ? 'Resetting…' : info.rotation === 'journal' ? 'Writing its journal…'
                : info.session.activity === 'working' ? 'Working…' : <RelativeTime time={info.lastActivity} />}
              {viaLabel(info) && ` · ${viaLabel(info)}`}
            </>}
            onMenu={(at) => openMenu(at, `Conversation ${info.title}`, [
              { label: 'Rename', onSelect: () => setRenaming(info.session.id) },
              { label: 'Reset…', onSelect: () => reset(info), disabled: info.rotation !== 'none' },
              { label: 'Close…', onSelect: () => close(info), disabled: info.rotation !== 'none' },
            ])}
          />;
        })}
        {((open.length === 0 && !pm.isPending) || selection === 'new') && (
          <ListRow id="new" title="New conversation" current={selection === 'new' || (!shown && selection === 'current')}
            secondary="Ask something to start one" />
        )}
      </List>
      {ended.length > 0 && (
        <>
          <ListHeading as="h3">Ended</ListHeading>
          <List aria-label="Ended PM conversations" onAction={(id) => onSelect(String(id))}>
            {ended.slice(0, RECENT_ENDED).map((s) => (
              <ListRow
                key={s.session.id}
                id={s.session.id}
                title={s.title}
                current={shown === s.session.id}
                secondary={firstPlainLine(s.journal) || (s.reason ? `Ended: ${REASON_LABEL[s.reason]}` : 'Ended')}
              />
            ))}
            {(ended.length > RECENT_ENDED || older > 0) && (
              <ListRow id="earlier" title="All ended conversations" current={selection === 'earlier'} secondary={`${ended.length + older} in all`} />
            )}
          </List>
        </>
      )}
      {menu}
    </div>
  );
}
