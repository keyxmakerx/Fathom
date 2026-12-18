import { useEffect, useState } from 'react';

/** True while the window matches a media query; false where there is no window or no matchMedia. */
export function matchesNow(query: string): boolean {
  return typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia(query).matches;
}

/** `matchesNow`, followed as the window changes (rotation, a resized desktop window). */
export function useMediaQuery(query: string): boolean {
  const [matches, setMatches] = useState(() => matchesNow(query));
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return undefined;
    const mq = window.matchMedia(query);
    const read = () => setMatches(mq.matches);
    read();
    mq.addEventListener('change', read);
    return () => mq.removeEventListener('change', read);
  }, [query]);
  return matches;
}

/** True when the person has asked the system for less motion. */
export function prefersReducedMotion(): boolean {
  return matchesNow('(prefers-reduced-motion: reduce)');
}
