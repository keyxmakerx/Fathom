// A design kept from every model (ADR-0109 decision 4; crates/fathom-server/src/design_ai_block.rs).
//
// - `GET /organisations/{o}/designs/{d}/ai-block` → `{ blocked, mayClear }`, anyone who can read the design.
// - `POST` the same path with `{ blocked }`: anyone who can draw may mark it; only a Steward clears it.
import { bool, jsonObject } from "./json";
import { body } from "./fieldDefinitions";
import { signedFetch } from "./signedFetch";

export interface AiBlock {
  blocked: boolean;
  /** Whether the person asking is a Steward, the only one who can let AI read the design again. */
  mayClear: boolean;
}

const path = (organisationId: string, designId: string): string =>
  `/organisations/${organisationId}/designs/${designId}/ai-block`;

export function parseAiBlock(bytes: Uint8Array): AiBlock {
  const what = "AI block";
  const rec = jsonObject(bytes, what);
  return { blocked: bool(rec, "blocked", what), mayClear: bool(rec, "mayClear", what) };
}

export async function fetchAiBlock(organisationId: string, designId: string): Promise<AiBlock> {
  return parseAiBlock(await signedFetch("GET", path(organisationId, designId)));
}

export async function setAiBlock(organisationId: string, designId: string, blocked: boolean): Promise<AiBlock> {
  return parseAiBlock(await signedFetch("POST", path(organisationId, designId), body({ blocked })));
}
