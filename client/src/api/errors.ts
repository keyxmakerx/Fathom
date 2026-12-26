// `crates/fathom-server/src/api.rs`'s `Refusal` keeps a fixed sentence per
// status and sends the real reason nowhere but its own log line -- "a
// refusal that explained itself would tell an attacker which of the checks
// they failed". This module carries that sentence to the screen verbatim
// and adds nothing: no interpretation, no invented cause, no distinction
// this client was not told about.

/** One item a design write may not add, and why (ADR-0111 7.3). */
export interface RefusedItem {
  node: string;
  why: string;
}

/** A refusal exactly as the server sent it: a status, its fixed sentence,
 * — for the rate limiter only — how long it says to wait, and for a design write the items it names. */
export class ApiRefusal extends Error {
  readonly status: number;
  readonly retryAfterSeconds: number | null;
  readonly refused: readonly RefusedItem[] | null;

  constructor(status: number, message: string, retryAfterSeconds: number | null, refused: readonly RefusedItem[] | null = null) {
    super(message);
    this.name = 'ApiRefusal';
    this.status = status;
    this.retryAfterSeconds = retryAfterSeconds;
    this.refused = refused;
  }
}

/** The one answer that is not a sentence: `{"message", "refused": [{node, why}]}`, on a 422. */
function namedItems(status: number, text: string): { message: string; refused: RefusedItem[] } | null {
  if (status !== 422 || !text.startsWith('{')) return null;
  try {
    const { message, refused } = JSON.parse(text) as { message?: unknown; refused?: unknown };
    if (typeof message !== 'string' || !Array.isArray(refused)) return null;
    const items = refused.filter((r): r is RefusedItem => typeof r?.node === 'string' && typeof r?.why === 'string');
    return items.length === refused.length && items.length > 0 ? { message, refused: items } : null;
  } catch {
    return null;
  }
}

export async function refusalFrom(response: Response): Promise<ApiRefusal> {
  const text = (await response.text()).trim();
  const retryAfterHeader = response.headers.get('retry-after');
  const parsedRetryAfter = retryAfterHeader ? Number.parseInt(retryAfterHeader, 10) : NaN;
  const retryAfter = Number.isFinite(parsedRetryAfter) ? parsedRetryAfter : null;
  const named = namedItems(response.status, text);
  if (named !== null) return new ApiRefusal(response.status, named.message, retryAfter, named.refused);
  return new ApiRefusal(response.status, text.length > 0 ? text : 'refused', retryAfter);
}

/** A refusal in words for the person: the server's sentence, and how long to wait when it said. */
export function describeRefusal(error: unknown): string {
  if (error instanceof ApiRefusal) {
    return error.retryAfterSeconds != null ? `${error.message} Try again in ${error.retryAfterSeconds}s.` : error.message;
  }
  return 'That did not complete. See the console for detail.';
}
