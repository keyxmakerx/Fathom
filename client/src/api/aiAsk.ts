// A question about a design, answered by Fathom's own AI (ADR-0109 step 4;
// crates/fathom-server/src/design_api/ai_ask_routes.rs).
//
// - `GET /organisations/{o}/designs/{d}/ai/ask` → what would happen: whether AI is available here, who the
//   question would be sent to, and how many questions the person has left today.
// - `POST` the same path with `{ question }` → the answer, or why not, in words.
import { arrayOf, bool, jsonObject, str, optInt } from "./json";
import { body } from "./fieldDefinitions";
import { signedFetch } from "./signedFetch";

export interface AiAsk {
  ok: boolean;
  /** Why not, in words, when `ok` is false. */
  reason: string;
  /** The answer, as plain text. Never markup. */
  answer: string;
  /** "Anthropic at api.anthropic.com, model …": who a question is sent to. */
  sentTo: string;
  /** The tiers this question goes out at (`layout`, then `addresses`, `notes` where a Steward chose them); empty on a refusal. */
  tiers: string[];
  /** Questions this person has left today; 0 where the reply gave none (a refusal). */
  left: number;
}

const path = (organisationId: string, designId: string): string =>
  `/organisations/${organisationId}/designs/${designId}/ai/ask`;

export function parseAiAsk(bytes: Uint8Array): AiAsk {
  const what = "AI answer";
  const rec = jsonObject(bytes, what);
  return {
    ok: bool(rec, "ok", what),
    reason: str(rec, "reason", what),
    answer: str(rec, "answer", what),
    sentTo: str(rec, "sentTo", what),
    tiers: arrayOf(rec, "tiers", what).filter((t): t is string => typeof t === "string"),
    // A refusal carries neither `sentTo` nor `left`: it says nothing of the setup.
    left: optInt(rec, "left", what) ?? 0,
  };
}

export async function fetchAiAsk(organisationId: string, designId: string): Promise<AiAsk> {
  return parseAiAsk(await signedFetch("GET", path(organisationId, designId)));
}

/** `shown` is the tiers the sheet is showing: the server sends nothing if what it would send has changed since. */
export async function askAi(organisationId: string, designId: string, question: string, shown: string[]): Promise<AiAsk> {
  return parseAiAsk(await signedFetch("POST", path(organisationId, designId), body({ question, shown })));
}
