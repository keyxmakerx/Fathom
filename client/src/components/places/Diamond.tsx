// A connection point's mark (ADR-0095 decision 8): a hollow diamond, drawn, never a character.

export function Diamond({ size = 12, title }: { size?: number; title?: string }) {
  const h = size / 2;
  return (
    <svg className="conn-diamond" width={size} height={size} viewBox={`0 0 ${size} ${size}`} role={title != null ? 'img' : undefined} aria-hidden={title == null ? true : undefined} aria-label={title}>
      <path d={`M${h} 1L${size - 1} ${h}L${h} ${size - 1}L1 ${h}Z`} fill="var(--page)" stroke="var(--ink)" strokeWidth={1.3} />
    </svg>
  );
}
