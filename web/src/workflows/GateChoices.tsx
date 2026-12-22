// A waiting gate's choices on its run's page (PDT-962): its Inbox item's, answered the Inbox's way. Each choice shows its
// title; one that acts outside PDT, goes against the recommendation or always asks (Hand to a Coder) waits for a second
// press; and the answer is held for Undo before it goes out.
import { useState } from 'react';
import { Callout, Skeleton } from '@ui';
import type { InboxItem } from '../api/gen/InboxItem';
import { ActionButton } from '../inbox/ItemLayout';
import { useItemView } from '../inbox/itemView';
import { useAnswer } from '../inbox/useAnswer';
import { useInbox } from '../inbox/useInbox';

export function GateChoices({ stepId, question }: { stepId: string; question: string }) {
  const inbox = useInbox();
  // Snoozed in the Inbox, it can still be answered here.
  const item = [...(inbox.data?.items ?? []), ...(inbox.data?.snoozed ?? [])].find((i) => i.kind === 'gate' && i.stepId === stepId);
  // Held for Undo, the item is out of the Inbox's list: say so until it goes out (or comes back on Undo).
  const [answered, setAnswered] = useState(false);
  return (
    <Callout tone="warning" aria-label="Waiting for an answer" title={question}>
      {item ? <Choices key={item.id} item={item} onAnswered={setAnswered} />
        : answered ? <p className="mt-1 text-sm text-muted-foreground">Answered: it goes out once Undo’s few seconds pass.</p>
        : inbox.isPending ? <Skeleton lines={1} className="mt-1" />
        : <p className="mt-1 text-sm text-muted-foreground">Answer it in the Inbox.</p>}
    </Callout>
  );
}

function Choices({ item, onAnswered }: { item: InboxItem; onAnswered: (answered: boolean) => void }) {
  const { busy, answer, dismiss } = useAnswer(item, () => onAnswered(true), { onUndo: () => onAnswered(false) });
  const { spec } = useItemView({ item, busy, answer, dismiss, onApproved: () => {}, onUndo: () => onAnswered(false) });
  return (
    <div className="mt-1 flex flex-col gap-1">
      <div role="group" aria-label="Your choice" className="flex flex-wrap gap-2">
        {spec.actions.filter((a) => !a.dismisses).map((a) => <ActionButton key={a.id} a={{ ...a, kbd: undefined }} enter={false} />)}
      </div>
      {spec.hint && <p aria-live="polite" className="text-meta text-muted-foreground">{spec.hint}</p>}
    </div>
  );
}
