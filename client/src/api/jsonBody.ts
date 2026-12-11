// The one reader for a JSON answer's body (`.context/conventions.md`, one copy of each rule).
// Each caller still checks the shape it expects; this only refuses a body that is not JSON.

/** `bytes` as JSON, or an error saying which answer (`what`) was not JSON. */
export function jsonBody(bytes: Uint8Array, what: string): unknown {
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error(`malformed ${what} response: body is not JSON`);
  }
}
