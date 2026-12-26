// One `EditorChange` applied to a `Document`, with no React and no save: `useDesignSession`'s
// `handleEdit` calls it once per edit, and the Inventory table calls it in a loop for a bulk edit
// or a paste so the whole thing is one save.

import { setCondition, setMissing, setWarrantyEnd } from '../../document/stock';
import { setPortSpeed } from '../../document/portSpeed';
import type { CatalogueModel } from '../../api/catalogue';
import type { EditorChange } from '../drawing';
import {
  SURFACE_FORMS,
  addSketchPort,
  addSketchPortRange,
  createShelf,
  createSurface,
  duplicateDevice,
  isSurfaceForm,
  movePlacement,
  removeChassis,
  removeHolder,
  removeSketchPort,
  resizeShelf,
  arrangeShelf,
} from '../../document/commands';
import { connectOneEnd, connectPorts, connectToOutside, disconnect, setCableField, setCableNeedsFinishing } from '../../document/cables';
import { addCableRun, addCableTie, moveCableTie, removeCableRun, removeCableTie } from '../../document/cableRuns';
import { foldFrom, removeFree, setLabel, setLineLabel } from '../../document/freeform';
import { FieldValueError, setChassisField, setPortConnectionField, setPortConsoleBaud, setPortMac, setDeviceField, setPassiveNodeField, setRackField, setRackHeight, setSurfaceLabel } from '../../document/edit';
import { edgesIn, findNode, readDeviceFields, type Document } from '../../document/model';
import { copyName, hostnamesOf } from '../racks/pick';
import { pinOnCanvas } from '../racks/canvasSpots';
import { fitSupply, removeSupply, setSupplyField } from '../../document/supplies';
import { fitCard, moveOptic, removeCard, setCardField, setOptic } from '../../document/cards';
import { addTemplatePorts } from '../../document/plate';
import { closeRackGaps, copyRack } from '../../document/rackTidy';
import { swapModel } from '../../document/swapModel';
import { acceptProxmox } from '../reading/proxmoxReview';

/** Throws the same errors the document commands throw; `refusalFor` words them. `notice` is set
 * only by a duplicate whose copy landed unplaced. */
export function applyEditorChange(
  doc: Document,
  change: EditorChange,
  catalogue: readonly CatalogueModel[],
  opts: { actor: string } | undefined,
): { doc: Document; notice?: string } {
  let next: Document;
  let notice: string | undefined;
  if (change.kind === 'all') {
    next = doc;
    for (const one of change.changes) next = applyEditorChange(next, one, catalogue, opts).doc;
    next = foldFrom(next, doc.batches.length);
  } else if (change.kind === 'proxmox-accept') {
    next = acceptProxmox(doc, change.deviceId, change.reading, new Set(change.keys), { ...opts, incomplete: change.incomplete });
  } else if (change.kind === 'cable-connect') {
    next = connectPorts(doc, change.fromPortId, change.toPortId, {}, opts);
  } else if (change.kind === 'device') {
    next = setDeviceField(doc, change.id, change.field, change.value, opts);
  } else if (change.kind === 'chassis') {
    next = setChassisField(doc, change.id, change.field, change.value, opts);
  } else if (change.kind === 'shelf') {
    next = setPassiveNodeField(doc, change.id, change.field, change.value, opts);
  } else if (change.kind === 'rack') {
    if (change.field === 'bay') {
      if (change.value === null) {
        next = setRackField(doc, change.id, 'bay', null, opts);
      } else {
        const parsed = Number(change.value);
        if (!Number.isInteger(parsed)) {
          throw new FieldValueError('Rack.bay', change.value, 'must be a whole number');
        }
        next = setRackField(doc, change.id, 'bay', parsed, opts);
      }
    } else if (change.field === 'label') {
      next = setRackField(doc, change.id, 'label', change.value, opts);
    } else {
      next = setRackField(doc, change.id, 'row', change.value, opts);
    }
  } else if (change.kind === 'rack-height') {
    next = setRackHeight(doc, change.id, change.heightU, opts);
  } else if (change.kind === 'supply') {
    next = setSupplyField(doc, change.id, change.field, change.value, opts);
  } else if (change.kind === 'supply-remove') {
    next = removeSupply(doc, change.id, opts);
  } else if (change.kind === 'supply-fit') {
    next = fitSupply(doc, change.chassisId, change.slot, {}, opts);
  } else if (change.kind === 'card-fit') {
    next = fitCard(doc, change.hostId, change.slot, { name: change.name, model: change.model, serial: change.serial, ports: change.ports }, opts);
  } else if (change.kind === 'card-remove') {
    next = removeCard(doc, change.id, opts);
  } else if (change.kind === 'card') {
    next = setCardField(doc, change.id, change.field, change.value, opts);
  } else if (change.kind === 'optic') {
    next = setOptic(doc, change.portId, change.optic, opts);
  } else if (change.kind === 'optic-move') {
    next = moveOptic(doc, change.fromPortId, change.toPortId, opts);
  } else if (change.kind === 'cable') {
    // UI-SPEC "Cables", the cable panel's own
    // fields. `value` is always the raw text a field holds
    // (`contract.ts`'s own doc on this `EditorChange` kind); `length_m`
    // is parsed here, the same "the caller parses before the write-
    // side function gets a chance to refuse it" reading `'rack'`'s
    // `bay` above already gives.
    if (change.field === 'length_m') {
      if (change.value === null) {
        next = setCableField(doc, change.id, 'length_m', null, opts);
      } else {
        const parsed = Number(change.value);
        if (!Number.isInteger(parsed) || parsed < 0) {
          throw new FieldValueError('Cable.length_m', change.value, 'must be a whole, non-negative number');
        }
        next = setCableField(doc, change.id, 'length_m', parsed, opts);
      }
    } else {
      next = setCableField(doc, change.id, change.field, change.value, opts);
    }
  } else if (change.kind === 'cable-disconnect') {
    next = disconnect(doc, change.id, opts);
  } else if (change.kind === 'cable-one-end') {
    next = connectOneEnd(doc, change.portId, {}, opts);
  } else if (change.kind === 'cable-link-site') {
    next = connectToOutside(doc, change.portId, { label: change.label, far: change.far }, opts);
  } else if (change.kind === 'cable-needs-finishing') {
    next = setCableNeedsFinishing(doc, change.id, change.on, opts);
  } else if (change.kind === 'holder-remove') {
    next = removeHolder(doc, change.id, opts);
  } else if (change.kind === 'surface') {
    next = setSurfaceLabel(doc, change.id, change.value, opts);
  } else if (change.kind === 'chassis-condition') {
    next = setCondition(doc, change.id, change.value, opts);
  } else if (change.kind === 'warranty') {
    next = setWarrantyEnd(doc, change.id, change.value, opts);
  } else if (change.kind === 'missing') {
    next = setMissing(doc, change.id, change.since, opts);
  } else if (change.kind === 'device-remove') {
    next = removeChassis(doc, change.chassisId, opts);
  } else if (change.kind === 'move-placement') {
    next = movePlacement(doc, change.itemId, change.placement, opts);
    // Taken out of its rack, shelf or wall (its spot is not known): it stays drawn, beside the racks.
    if (change.placement.kind === 'none') next = foldFrom(pinOnCanvas(next, [change.itemId], opts), doc.batches.length);
  } else if (change.kind === 'add-sketch-port') {
    next = addSketchPort(
      doc,
      change.chassisId,
      {
        label: change.label,
        connector: change.connector,
        service: change.service ?? undefined,
        face: change.face,
      },
      opts,
    );
  } else if (change.kind === 'remove-sketch-port') {
    next = removeSketchPort(doc, change.chassisId, change.portId, opts);
  } else if (change.kind === 'add-sketch-port-range') {
    next = addSketchPortRange(
      doc,
      change.chassisId,
      {
        labelPrefix: change.labelPrefix,
        first: change.first,
        last: change.last,
        connector: change.connector,
        service: change.service ?? undefined,
        face: change.face,
      },
      opts,
    );
  } else if (change.kind === 'duplicate-device') {
    // The copy is named the next in sequence after its source (sw-02 gives sw-03).
    const sourceDevice = edgesIn(doc, change.chassisId, 'HasChassis')[0];
    const sourceNode = sourceDevice ? findNode(doc, sourceDevice.from) : undefined;
    const sourceName = sourceNode ? readDeviceFields(sourceNode).hostname : undefined;
    const sourceRole = sourceNode?.fields['Device.role'];
    const hostname = sourceName
      ? copyName(hostnamesOf(doc), sourceName, sourceRole?.presence === 'set' && typeof sourceRole.value === 'string' ? sourceRole.value : null)
      : undefined;
    const result = duplicateDevice(doc, change.chassisId, { catalogue, ...opts, ...(hostname !== undefined ? { hostname } : {}), ...(change.intoRackId !== undefined ? { intoRackId: change.intoRackId } : {}) });
    next = result.doc;
    if (!result.placed) {
      notice = 'Duplicated — no free position in this rack, so the copy is unplaced.';
    }
  } else if (change.kind === 'create-shelf') {
    const model = change.model
      ? catalogue.find((m) => m.vendor === change.model!.vendor && m.model === change.model!.model)
      : undefined;
    next = createShelf(doc, change.rackId, { positionU: change.positionU, label: change.label, model, ...opts });
  } else if (change.kind === 'swap-model') {
    const model = catalogue.find((m) => m.vendor === change.model.vendor && m.model === change.model.model);
    if (!model) throw new RangeError(`${change.model.model} is not in the catalogue.`);
    next = swapModel(doc, change.chassisId, model, { catalogue, ...opts });
  } else if (change.kind === 'label') {
    next = setLabel(doc, change.id, { text: change.value }, opts);
  } else if (change.kind === 'area-size') {
    next = setLabel(doc, change.id, { w: change.w, h: change.h }, opts);
  } else if (change.kind === 'line') {
    next = setLineLabel(doc, change.id, change.value, opts);
  } else if (change.kind === 'free-remove') {
    next = removeFree(doc, [change.id], opts);
  } else if (change.kind === 'port') {
    next =
      change.field === 'console_baud'
        ? setPortConsoleBaud(doc, change.id, change.value, opts)
        : change.field === 'speed'
          ? setPortSpeed(doc, change.id, change.value, opts)
          : change.field === 'connection_point' || change.field === 'circuit' || change.field === 'carrier'
            ? setPortConnectionField(doc, change.id, change.field, change.value, opts)
            : setPortMac(doc, change.id, change.value, opts);
  } else if (change.kind === 'add-sketch-ports') {
    next = addTemplatePorts(
      doc,
      change.chassisId,
      change.labels.map((label) => ({ label, connector: change.connector, face: change.face, ...(change.service !== null ? { service: change.service } : {}) })),
      opts,
    );
  } else if (change.kind === 'rack-close-gaps') {
    const r = closeRackGaps(doc, change.rackId, opts);
    next = r.doc;
    notice = r.moved === 0 ? 'No gaps to close in this rack.' : `Closed the gaps: ${r.moved} moved up.`;
  } else if (change.kind === 'rack-copy') {
    const r = copyRack(doc, change.rackId, { catalogue, ...opts });
    next = r.doc;
    notice = `Copied to ${r.label}: ${r.devices} device${r.devices === 1 ? '' : 's'}, ${r.cables} cable${r.cables === 1 ? '' : 's'}.${r.skipped > 0 ? ` ${r.skipped} patch panel${r.skipped === 1 ? '' : 's'} or other passive${r.skipped === 1 ? ' was' : 's were'} left out.` : ''}`;
  } else if (change.kind === 'shelf-size') {
    next = resizeShelf(doc, change.id, { heightU: change.heightU, slots: change.slots }, { catalogue, ...opts });
  } else if (change.kind === 'shelf-arrange') {
    next = arrangeShelf(doc, change.id, change.positions, opts);
  } else if (change.kind === 'cable-run-add') {
    next = addCableRun(doc, change.hostId, { form: change.form, side: change.side, ...opts });
  } else if (change.kind === 'cable-run-remove') {
    next = removeCableRun(doc, change.id, opts);
  } else if (change.kind === 'cable-tie-add') {
    next = addCableTie(doc, change.runId, { at: change.at, cableIds: change.cableIds, ...opts });
  } else if (change.kind === 'cable-tie-move') {
    next = moveCableTie(doc, change.id, change.at, opts);
  } else if (change.kind === 'cable-tie-remove') {
    next = removeCableTie(doc, change.id, opts);
  } else {
    if (!isSurfaceForm(change.form)) {
      throw new FieldValueError('Surface.form', change.form, `is not one of: ${SURFACE_FORMS.join(', ')}`);
    }
    next = createSurface(doc, change.premisesId, { label: change.label, form: change.form, ...opts });
  }
  return { doc: next, notice };
}
