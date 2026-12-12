import { useContext, useState } from 'react';
import { parseNodeId } from '../../document/model';
import { DocsContext } from './context';
import { Markdown } from './markdown';
import { RefChip, useRefs } from './refs';
import './docs.css';

function isDevice(id: string): boolean {
  try {
    return parseNodeId(id).kind === 'Device';
  } catch {
    return false;
  }
}

/** "Docs 3": the device panel's Docs tab label, counting its own docs, its model's and the docs that mention it. */
export function DocsTabLabel({ ownerId, model }: { ownerId: string; model?: string | null }) {
  const api = useContext(DocsContext);
  const n = api ? api.of(ownerId, model).length + api.mentions(ownerId).length : 0;
  return <>Docs{n > 0 ? <span className="vault-count"> {n}</span> : null}</>;
}

/** A device's own page, drawn in its Docs tab with the facts read now (#59). Without one, "Start this device's page". */
function DevicePageBlock({ deviceId }: { deviceId: string }) {
  const api = useContext(DocsContext)!;
  const refs = useRefs(api);
  const [refusal, setRefusal] = useState<string | null>(null);
  const page = api.devicePage(deviceId);
  if (page) {
    return (
      <div className="docs-device-page" data-testid="device-page">
        <div className="docs-device-page__head">
          <span className="docs-device-page__title">{page.title} · device page</span>
          <button type="button" className="btn-small" onClick={() => api.open({ kind: 'doc', id: page.id })}>
            {api.canEdit ? 'Edit' : 'Open'}
          </button>
        </div>
        <Markdown source={page.body} refs={refs} />
      </div>
    );
  }
  if (!api.canEdit) return <p className="drawing-editor__empty-next">No device page yet.</p>;
  const start = () => {
    const r = api.startDevicePage(deviceId);
    if ('refused' in r) setRefusal(r.refused);
    else api.open({ kind: 'doc', id: r.id });
  };
  return (
    <div className="docs-device-page docs-device-page--none">
      <button type="button" className="btn-main" onClick={start} data-testid="start-device-page">
        Start this device's page
      </button>
      <p className="docs-note">
        Fathom writes the first draft from the design: live facts that stay current, with headings for what it does and what to do if it
        goes down. Logins show by name, never a password.
      </p>
      {refusal != null ? <p className="docs-problem">{refusal}</p> : null}
    </div>
  );
}

/** The Docs list on a thing: a device's own page first, its other docs, then its model's, "+ Add doc", and the docs
 * that link to it under "Mentioned in". */
export function DocsSection({ ownerId, model }: { ownerId: string; model?: string | null }) {
  const api = useContext(DocsContext);
  if (!api) return null;
  const device = isDevice(ownerId);
  const page = device ? api.devicePage(ownerId) : null;
  const docs = api.of(ownerId, model).filter((d) => d.id !== page?.id);
  const mentions = api.mentions(ownerId);
  return (
    <div className="drawing-editor__field docs-section" data-testid="docs-section">
      {device ? <DevicePageBlock deviceId={ownerId} /> : null}
      <div className="drawing-editor__field-label">{device ? 'Other docs' : 'Docs'}</div>
      {docs.length === 0 ? (
        <div className="drawing-editor__field-value drawing-editor__empty-next">{api.canEdit ? 'No docs yet. Add a manual, a runbook or a how-to.' : 'No docs yet.'}</div>
      ) : null}
      <ul className="docs-section__list">
        {docs.map((d) => (
          <li key={d.id}>
            <button type="button" className="docs-link" onClick={() => api.open({ kind: 'doc', id: d.id })}>
              {d.title}
            </button>
            {d.onModel ? <span className="docs-section__tag"> on the model</span> : null}
          </li>
        ))}
      </ul>
      {api.canEdit ? (
        <button type="button" className="btn-quiet docs-section__add" onClick={() => api.open({ kind: 'new', ownerId, model })}>
          + Add a doc
        </button>
      ) : null}
      {mentions.length > 0 ? (
        <div className="docs-mentions" data-testid="docs-mentioned-in">
          <div className="drawing-editor__field-label">Mentioned in</div>
          <div className="docs-mentions__chips">
            {mentions.map((m) => (
              <RefChip key={m.id} api={api} id={m.id} />
            ))}
          </div>
        </div>
      ) : null}
    </div>
  );
}
