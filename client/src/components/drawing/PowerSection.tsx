// The device panel's Power section (MOD-7, sign-off r-model-gaps, approved 2026-12-09): what a device is powered by,
// followed along its power cables to the UPS ("Powered by UPS-1 → PDU-A outlet 3 · single-fed"), and for a UPS or a
// PDU, what it feeds. Every name selects that device on the canvas. Read off the design, never stored: recable a
// lead and the section says so at once. The Power lens fades the canvas the same way (`powerFade.tsx`).

import { useContext, useMemo } from 'react';

import { asString, edgesIn, fieldValue, findNode, type Document } from '../../document/model';
import { chainWords, feedWords, powerFeed, powerFeeds, powerRoleOf, type PowerHop } from '../../document/powerChain';
import { ThingName } from '../shell/ThingName';
import { RoutingContext } from './RoutingTab';

function nameOf(doc: Document, id: string): string {
  const n = findNode(doc, id);
  return (n != null ? asString(fieldValue(n.fields, 'Device.hostname')) : undefined) ?? 'unnamed';
}

function Chain({ chain }: { chain: readonly PowerHop[] }) {
  if (chain.length === 0) return <span className="power-section__none">{chainWords(chain)}</span>;
  const top = [...chain].reverse();
  return (
    <>
      {top.map((hop, i) => (
        <span key={hop.deviceId}>
          {i > 0 ? ' → ' : null}
          <ThingName ids={[hop.deviceId]}>{hop.name}</ThingName>
          {i === top.length - 1 ? ` ${/^\d+$/.test(hop.outlet) ? `outlet ${hop.outlet}` : hop.outlet}` : null}
        </span>
      ))}
    </>
  );
}

/** `id` is the device, or a chassis of it (a floor UPS's fixture panel knows only its chassis). */
export function PowerSection({ id }: { id: string }) {
  const api = useContext(RoutingContext);
  const doc = api?.doc;
  const read = useMemo(() => {
    if (doc == null || id === '') return null;
    const deviceId = id.startsWith('chassis:') ? edgesIn(doc, id, 'HasChassis')[0]?.from : id;
    if (deviceId == null) return null;
    const role = powerRoleOf(doc, deviceId);
    return { role, feed: powerFeed(doc, deviceId), feeds: role != null ? powerFeeds(doc, deviceId) : null };
  }, [doc, id]);
  if (doc == null || read == null) return null;
  const { role, feed, feeds } = read;
  if (feed.state === 'none' && role == null) return null;
  const summary = feedWords(feed, (id) => nameOf(doc, id));
  return (
    <section className="dev-panel__sec power-section" aria-label="Power" data-testid="device-power">
      <div className="dev-panel__h">Power</div>
      {role !== 'ups' ? (
        <>
          <div className={`power-section__summary${feed.state === 'single-fed' || feed.state === 'unfed' ? ' power-section__summary--caution' : ''}`}>{summary}</div>
          {feed.inlets.map((inlet) => (
            <div key={inlet.portId} className="drawing-editor__field">
              <div className="drawing-editor__field-label">{inlet.label}</div>
              <div className="drawing-editor__field-value">
                <Chain chain={inlet.chain} />
              </div>
            </div>
          ))}
        </>
      ) : null}
      {feeds != null ? (
        <div className="power-section__feeds">
          <div className="drawing-editor__field-label">
            {feeds.devices.length === 0
              ? `This ${role === 'ups' ? 'UPS' : 'PDU'} feeds nothing drawn yet`
              : `Feeds ${feeds.devices.length} ${feeds.devices.length === 1 ? 'device' : 'devices'}`}
          </div>
          <ul className="power-section__list">
            {feeds.devices.map((d) => (
              <li key={d.deviceId}>
                <ThingName ids={[d.deviceId]}>{d.name}</ThingName>
                <span className="power-section__via">
                  {d.via.length > 0 ? ` through ${d.via.join(', ')}` : ''}
                  {` · outlet ${d.outlet}`}
                </span>
              </li>
            ))}
          </ul>
          {feeds.devices.length > 0 ? <p className="power-section__hint">The Power lens greys everything this {role === 'ups' ? 'UPS' : 'PDU'} does not feed.</p> : null}
        </div>
      ) : null}
    </section>
  );
}
