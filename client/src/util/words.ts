/** "1 day", "4 days": a count and its word. `many` defaults to `${one}s`. */
export const plural = (n: number, one: string, many = `${one}s`): string => `${n} ${n === 1 ? one : many}`;
