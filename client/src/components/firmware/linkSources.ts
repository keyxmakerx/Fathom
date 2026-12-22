// The addresses a one-time link may be fetched from. A link with no list works from anywhere, so
// the server refuses one; Fathom's page always sends the list, prefilled from the devices'
// management addresses and editable, because a device may fetch from another interface.

/** The widest a list entry may be, as the server enforces it: IPv4 /16, IPv6 /48. */
const NARROWEST_V4 = 16;
const NARROWEST_V6 = 48;
export const MAX_SOURCES = 64;

export type Sources = { list: string[] } | { problem: string };

/** What a device's management address says as an address: "10.0.0.5/24" is "10.0.0.5". */
export function bareAddress(text: string): string {
  const head = (text.trim().split('/')[0] ?? '').trim();
  return /^[0-9a-fA-F:.]+$/.test(head) && (head.includes('.') || head.includes(':')) ? head : '';
}

/** The distinct addresses of these devices, in the order given. */
export function addressesOf(managementAddresses: readonly string[]): string[] {
  return [...new Set(managementAddresses.map(bareAddress).filter((a) => a !== ''))];
}

/** One entry, as the server would read it; null when it is plainly not an address or range. */
function entryProblem(entry: string): string | null {
  const m = /^([0-9a-fA-F:.]+)(?:\/(\d{1,3}))?$/.exec(entry);
  if (!m) return `"${entry}" is not an address or a range such as 10.0.0.5 or 10.1.0.0/24.`;
  const addr = m[1]!;
  const v6 = addr.includes(':');
  const v4 = !v6 && /^\d{1,3}(\.\d{1,3}){3}$/.test(addr) && addr.split('.').every((o) => Number(o) <= 255);
  if (!v6 && !v4) return `"${entry}" is not an address or a range such as 10.0.0.5 or 10.1.0.0/24.`;
  if (v6 && addr.toLowerCase().startsWith('::ffff:')) return `"${entry}" is an IPv4 address written as IPv6. Write the IPv4 address.`;
  if (m[2] !== undefined) {
    const prefix = Number(m[2]);
    if (prefix > (v6 ? 128 : 32)) return `"${entry}" has too long a prefix.`;
    if (prefix < (v6 ? NARROWEST_V6 : NARROWEST_V4)) {
      return `"${entry}" is too wide to be a limit. Use /${v6 ? NARROWEST_V6 : NARROWEST_V4} or narrower.`;
    }
  }
  return null;
}

/** Reads what a person typed: addresses and ranges separated by commas, spaces or new lines. */
export function parseSources(text: string): Sources {
  const entries = [...new Set(text.split(/[\s,]+/).filter((e) => e !== ''))];
  if (entries.length === 0) return { problem: 'Add the addresses the devices will fetch from. A link with no list would work from anywhere.' };
  if (entries.length > MAX_SOURCES) return { problem: `At most ${MAX_SOURCES} addresses or ranges.` };
  for (const e of entries) {
    const problem = entryProblem(e);
    if (problem !== null) return { problem };
  }
  return { list: entries };
}

/** What a person typed into the address list, and the plan it was typed on. */
export interface TypedSources {
  readonly planId: string;
  readonly text: string;
}

/**
 * The list a plan's link is limited to: what was typed on *this* plan, else the plan's own devices.
 * A list typed on another plan is never carried over (audit of #546, finding A).
 */
export function sourcesFor(typed: TypedSources | null, planId: string, fromDevices: string): string {
  return typed !== null && typed.planId === planId ? typed.text : fromDevices;
}

/**
 * Asks that may be answered late: only the newest ask, for the plan still shown, may be kept.
 * `ask()` starts one; its `accept(planId)` says whether the answer may be used (audit of #546, finding B).
 */
export function newestAsk(): { ask(planId: string | null): { accept(shownPlanId: string | null): boolean } } {
  let latest = 0;
  return {
    ask(planId) {
      const mine = ++latest;
      return { accept: (shown) => mine === latest && planId !== null && planId === shown };
    },
  };
}

/**
 * The SCP/SFTP passwords a plan may show: only while its maintenance is under way. Done, call-off or
 * anything else that leaves 'doing' takes them off the page, though the person never pressed "I have copied it".
 */
export function grantsWhileDoing<T>(stage: string, grants: Readonly<Record<string, T>>): Readonly<Record<string, T>> {
  return stage === 'doing' ? grants : {};
}
