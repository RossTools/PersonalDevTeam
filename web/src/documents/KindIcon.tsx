import { FileSpreadsheet, FileText } from 'lucide-react';
import type { Document } from '../api/gen/Document';

// Its own file so the Documents list (on the first paint) doesn't pull in the linked-documents and beside panels.
export function KindIcon({ kind }: { kind: Document['kind'] }) {
  return kind === 'sheet'
    ? <FileSpreadsheet aria-label="Sheet" className="size-3.5 shrink-0 text-muted-foreground" />
    : <FileText aria-label="Doc" className="size-3.5 shrink-0 text-muted-foreground" />;
}
