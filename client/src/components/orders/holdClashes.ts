// Two open orders holding the same device or port (ADR-0084 decision 18, r105). The server applies
// the one rule (`fathom_orders::engine::Ref::meets`) and says which holds meet; this file only reads
// its answer and words it. It warns and never blocks, as plan clashes do.

import { useEffect, useState } from 'react';

import { fetchOrderHolds, meetHolds, type OrderHold } from '../../api/orders';
import { orderNumber } from './orderModel';

/** Each of this order's holds with the other orders' holds the server says it meets. Only holds that meet something. */
export function sharedHolds(holds: readonly OrderHold[], orderId: string): { hold: OrderHold; others: OrderHold[] }[] {
  return holds
    .filter((h) => h.order === orderId && h.meets.length > 0)
    .map((hold) => ({ hold, others: hold.meets.map((i) => holds[i]).filter((o): o is OrderHold => o != null) }));
}

/** The other orders this order shares something with, each once, by number, and whether every shared thing is a port
 * (both sides name one) rather than a device held whole. */
export function sharedWith(holds: readonly OrderHold[], orderId: string): { others: OrderHold[]; ports: boolean } {
  const out = new Map<string, OrderHold>();
  let ports = true;
  for (const { hold, others } of sharedHolds(holds, orderId))
    for (const o of others) {
      if (hold.port == null || o.port == null) ports = false;
      if (!out.has(o.order)) out.set(o.order, o);
    }
  return { others: [...out.values()].sort((a, b) => a.number - b.number), ports };
}

/** "W-1043 · DIA Dedicated Internet Access: Pick the edge port", the plan panel's words for an order. */
export function heldByWords(h: OrderHold): string {
  return `${orderNumber(h.number, h.code)} ${h.name}: ${h.jobName}`;
}

/** The Work tab row's line: which other open orders hold the same port or device. */
export function sharedRowWords({ others, ports }: { others: readonly OrderHold[]; ports: boolean }): string | null {
  if (others.length === 0) return null;
  const names = others.map((o) => orderNumber(o.number, o.code));
  const list = names.length === 1 ? names[0] : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
  return `Holds the same ${ports ? 'port' : 'device'} as ${list}`;
}

/** What the open orders hold, asked again whenever `key` changes (an order moved). Empty until it answers or when it can't. */
export function useOrderHolds(organisationId: string, key: string): readonly OrderHold[] {
  const [holds, setHolds] = useState<readonly OrderHold[]>([]);
  useEffect(() => {
    let live = true;
    fetchOrderHolds(organisationId).then(
      (h) => live && setHolds(h),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [organisationId, key]);
  return holds;
}

type Asked = { design: string; device: string; port?: string | null };
type Meet = (asked: readonly Asked[]) => Promise<{ holds: OrderHold[]; meets: number[][] }>;

/** The most the server answers in one ask (`order_holds::MAX_ASKED`). */
export const MEET_CHUNK = 512;

/** Asks in chunks the server takes, and puts the answers back in order: for each thing asked, the holds it meets.
 * Any chunk that fails fails the whole ask, so a missing warning is never read as "nothing held". */
export async function meetInChunks(meet: Meet, asked: readonly Asked[]): Promise<OrderHold[][]> {
  const out: OrderHold[][] = [];
  for (let i = 0; i < asked.length; i += MEET_CHUNK) {
    const r = await meet(asked.slice(i, i + MEET_CHUNK));
    for (const m of r.meets) out.push(m.map((k) => r.holds[k]).filter((h): h is OrderHold => h != null));
  }
  return out;
}

/** For each device or port about to be picked, the open orders' holds it would meet (the server's rule), leaving out
 * `except`'s own. `holds` is null until it answers; `failed` says the check could not be made, so the page says so. */
export function useMeeting(organisationId: string, asked: readonly Asked[], except: string | null): { holds: OrderHold[][] | null; failed: boolean } {
  const [meeting, setMeeting] = useState<{ key: string; holds: OrderHold[][] | null; failed: boolean } | null>(null);
  const key = `${except ?? ''}#${asked.map((a) => `${a.design}/${a.device}/${a.port ?? ''}`).join('|')}`;
  useEffect(() => {
    if (asked.length === 0) return;
    let live = true;
    meetInChunks((part) => meetHolds(organisationId, part, except), asked).then(
      (holds) => live && setMeeting({ key, holds, failed: false }),
      () => live && setMeeting({ key, holds: null, failed: true }),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `key` is asked's and except's identity
  }, [organisationId, key]);
  return meeting?.key === key ? { holds: meeting.holds, failed: meeting.failed } : { holds: null, failed: false };
}

/** "held by W-1042 · DIA" for a picker's option, or empty. */
export function heldShort(holds: readonly OrderHold[] | undefined): string {
  if (!holds || holds.length === 0) return '';
  const names = [...new Set(holds.map((h) => orderNumber(h.number, h.code)))];
  return ` · held by ${names.join(', ')}`;
}
