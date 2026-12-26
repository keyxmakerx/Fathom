// Only the last Print pressed opens a preview. A document that is read from the server first must not
// open over one pressed while it was on its way, or both would print.

let presses = 0;

/** Call as a Print button is pressed. The answer says whether it is still the latest one. */
export function pressPrint(): () => boolean {
  const mine = (presses += 1);
  return () => mine === presses;
}

/** Read what a document needs, then open it unless another Print was pressed meanwhile. */
export async function readThenPrint<T>(read: () => Promise<T>, open: (value: T) => void): Promise<void> {
  const latest = pressPrint();
  const value = await read();
  if (latest()) open(value);
}
