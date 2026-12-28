// MCP servers: the list Settings → MCP servers shows and its writes refresh.
import type { QueryClient } from '@tanstack/react-query';
import { workflowKeys } from '../workflows/queries';

export const mcpServersKey = ['mcp-servers'] as const;

/**
 * What a server write (save, Test, delete) marks stale: the list, and the workflow editor's node catalog, whose
 * `mcp:<server>/<tool>` nodes come from the tools a Test found.
 */
export const mcpWriteKeys = [mcpServersKey, workflowKeys.catalog];

export function invalidateMcpServers(qc: QueryClient) {
  for (const queryKey of mcpWriteKeys) void qc.invalidateQueries({ queryKey });
}
