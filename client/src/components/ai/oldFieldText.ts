import { fieldValue, findEdge, findNode, parseEdgeId, parseNodeId, type Document } from '../../document/model';
import { valueText } from './ideaChangeRows';

/** The key a field has in the document: the AI names it plain (`management_address`), the document keeps it under
 * its kind (`Device.management_address`). */
function wireKey(kind: string | null, field: string): string[] {
  return kind === null ? [field] : [`${kind}.${field}`, field];
}

function kindOf(id: string, edge: boolean): string | null {
  try {
    return edge ? parseEdgeId(id).kind : parseNodeId(id).kind;
  } catch {
    return null;
  }
}

/** What `field` of `element` holds in the design now, as text: '' when unset, null when the thing is not there. */
export function oldFieldText(doc: Document, element: string, field: string): string | null {
  const node = findNode(doc, element);
  const edge = node ? undefined : findEdge(doc, element);
  const held = node ?? edge;
  if (!held) return null;
  for (const key of wireKey(kindOf(element, edge !== undefined), field)) {
    const v = fieldValue(held.fields, key);
    if (v !== undefined) return valueText(v);
  }
  return '';
}
