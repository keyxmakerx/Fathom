/** A download with no server round trip, and the one copy of it (`.context/conventions.md`).
 * The link is put in the page, so every browser follows it, and the object URL is revoked ten
 * seconds later, not straight away: `click()` only starts the download, and a browser that has
 * not yet read the blob when its URL is revoked saves an empty file. */
export function downloadBytes(filename: string, data: Uint8Array | string, mime: string): void {
  const blob = new Blob([typeof data === 'string' ? data : new Uint8Array(data)], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.rel = 'noopener';
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}
