// "Start this device's page" (#59, sign-off d59): the first draft Fathom writes for a device with no page. Live fact
// blocks (what it is, where, how to reach it, power, logins by name; then the ports in use) around two empty
// headings the person fills in. The blocks name the device by id, so the page follows it through a rename.

import { addDoc, devicePageOf, thingLabel, type DocView } from './docs';
import { factsText } from './docRefs';
import { parseNodeId, type Document } from './model';

export const WHAT_IT_DOES = 'What it does';
export const IF_IT_GOES_DOWN = 'If it goes down';

export function devicePageBody(deviceId: string): string {
  return [factsText(deviceId), '', `## ${WHAT_IT_DOES}`, '', '', factsText(deviceId, 'ports'), '', `## ${IF_IT_GOES_DOWN}`, '', ''].join('\n');
}

/** Writes the draft as one undoable change. Refused when the device already has a page or is not a device. */
export function startDevicePage(doc: Document, deviceId: string, opts?: { actor?: string; now?: number }): { doc: Document; id: string } {
  if (parseNodeId(deviceId).kind !== 'Device') throw new Error('Only a device has a device page.');
  const existing: DocView | null = devicePageOf(doc, deviceId);
  if (existing) throw new Error(`${thingLabel(doc, deviceId)} already has a page.`);
  const name = thingLabel(doc, deviceId);
  return addDoc(doc, { kind: 'thing', id: deviceId }, { title: name === 'Device' ? 'Device page' : name, body: devicePageBody(deviceId), how: 'typed', kind: 'device_page' }, opts);
}
