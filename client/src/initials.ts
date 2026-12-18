/**
 * The two letters that stand for a person: the bar's account square, the dots of who else is here, the pointers.
 *
 * **One source** (UI review r1, H7, 2026-12-11). The server draws everyone else's letters from their display name
 * (`crates/fathom-server/src/live.rs`, `initials_of`), and this is the same rule, letter for letter, so your own
 * square reads what others see for you. Home once drew from the address's local part and the canvas from the name,
 * and the same person wore OW on one screen and OF on the next.
 *
 * The name comes from `GET /credentials/name` (`ownName.ts`). An account's name starts as its address, so until the
 * name has arrived the address is read by the same rule and gives the same letters.
 */
export function initialsOf(displayName: string): string {
  // Split on anything that is not a letter or a digit, as Rust's `char::is_alphanumeric` does.
  const words = displayName.split(/[^\p{L}\p{N}]+/u).filter((word) => word.length > 0);
  if (words.length === 0) return '-';
  const letters = words.length === 1 ? [...words[0]].slice(0, 2).join('') : [...words[0]][0] + [...words[1]][0];
  return letters.toUpperCase();
}
