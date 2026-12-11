import type { IncomingMessage, ServerResponse } from 'node:http';
export function createMockHandler(opts?: { today?: string }): (
  req: IncomingMessage,
  res: ServerResponse,
  next: (err?: unknown) => void,
) => Promise<void>;
