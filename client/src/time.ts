/** How long ago, in the words a person reads. The one copy (`.context/conventions.md`, one copy of each rule). */

const DAY_MS = 86_400_000;

/** "never", "just now", "5 min ago", "3 hours ago", "4 days ago": since `unix`, in seconds. */
export function ago(unix: number | null, now = Date.now() / 1000): string {
  if (unix === null) return 'never';
  const s = Math.max(0, now - unix);
  if (s < 90) return 'just now';
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400 * 2) return `${Math.round(s / 3600)} hours ago`;
  return `${Math.round(s / 86400)} days ago`;
}

/** "today", "yesterday", "3 days ago", "2 months ago", "4 years ago": since `ms`, in milliseconds,
 * to the day. For things that change rarely, such as when a password was last changed. */
export function daysAgo(ms: number, nowMs = Date.now()): string {
  const days = Math.floor((nowMs - ms) / DAY_MS);
  if (days < 1) return 'today';
  if (days === 1) return 'yesterday';
  if (days < 60) return `${days} days ago`;
  if (days < 730) return `${Math.floor(days / 30)} months ago`;
  return `${Math.floor(days / 365)} years ago`;
}
