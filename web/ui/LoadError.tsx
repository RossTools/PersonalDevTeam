import { Alert } from './Alert';
import { Button } from './Button';
import { errorMessage } from './lib/errorMessage';

/**
 * "<What> could not be loaded: <why>", as an error Alert, with a Retry button when `onRetry` is given. Renders nothing
 * without an error, so it can sit unconditionally above what a query fills in.
 */
export function LoadError({ what, error, onRetry, className }: {
  /** What failed to load, as the start of a sentence: "Secrets", "The run". */
  what: string;
  error: unknown;
  onRetry?: () => void;
  className?: string;
}) {
  if (!error) return null;
  return (
    <Alert tone="error" className={className} action={onRetry && <Button size="sm" onClick={onRetry}>Retry</Button>}>
      {what} could not be loaded: {errorMessage(error)}
    </Alert>
  );
}
