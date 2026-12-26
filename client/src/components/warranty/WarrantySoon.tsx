import { soonWords } from './words';
import './warranty.css';

/** Said beside a date that has passed or is close; nothing otherwise. */
export function WarrantySoon({ end }: { end: string | null | undefined }) {
  const words = end ? soonWords(end) : '';
  return words === '' ? null : <span className="warranty-soon">{words}</span>;
}
