/** The message to show for a failure: an ApiError's (or any Error's) message, else a generic one. */
export function errorMessage(err: unknown): string {
  if (err instanceof Error && err.message) return err.message;
  if (typeof err === 'string' && err) return err;
  return 'Something went wrong';
}
