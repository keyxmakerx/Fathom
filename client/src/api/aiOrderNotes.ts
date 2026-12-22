// An AI's few words on an order job its person holds (ADR-0086 decision 5; sign-off
// ai-drafts-2, order mode A: words first). The server keeps them sealed and shows each one only
// to the person the AI connection acts for (`crates/fathom-server/src/ai_order_notes.rs`). A note
// changes nothing on the order; the person reads it and dismisses it.

import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

export interface AiOrderNote {
  id: string;
  /** The job it is on, by the key its definition gives it. */
  job: string;
  text: string;
  createdAt: number;
  /** The label of the AI connection that left it. */
  from: string;
}

const path = (organisation: string, order: string) =>
  `/organisations/${encodeURIComponent(organisation)}/orders/${encodeURIComponent(order)}/ai-notes`;

function parse(bytes: Uint8Array): AiOrderNote[] {
  let raw: unknown;
  try {
    raw = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return [];
  }
  if (!Array.isArray(raw)) return [];
  const out: AiOrderNote[] = [];
  for (const r of raw) {
    if (typeof r !== 'object' || r === null) continue;
    const m = r as Record<string, unknown>;
    if (typeof m.id !== 'string' || typeof m.job !== 'string' || typeof m.text !== 'string') continue;
    out.push({
      id: m.id,
      job: m.job,
      text: m.text,
      createdAt: typeof m.created === 'number' ? m.created : 0,
      from: typeof m.from === 'string' ? m.from : '',
    });
  }
  return out;
}

/** The notes AI connections of the signed-in person have left on this order's jobs, oldest first. */
export async function fetchAiOrderNotes(organisation: string, order: string): Promise<AiOrderNote[]> {
  return parse(await signedFetch('GET', path(organisation, order)));
}

/** Dismiss one: what the AI wrote is not kept. */
export async function dismissAiOrderNote(organisation: string, order: string, id: string): Promise<void> {
  await signedFetch('POST', `${path(organisation, order)}/${encodeURIComponent(id)}/dismiss`, body({}));
}
