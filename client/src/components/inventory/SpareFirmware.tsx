// INV-4 (#377): the firmware a spare carries, on its On hand row. Behind its model's chosen version reads in the
// caution colour, as the firmware pages do; a model with no chosen version shows the version alone, or nothing.
import type { Document } from '../../document/model';
import { spareFirmwareWords } from '../../document/firmware';
import type { StockItemView } from '../../document/stock';

export function SpareFirmware({ doc, item }: { doc: Document; item: StockItemView }) {
  const fw = spareFirmwareWords(doc, item);
  if (fw === null) return null;
  return (
    <span className={`stock__fw stock__fw--${fw.state}`} data-testid="spare-firmware">
      {fw.words}
    </span>
  );
}
