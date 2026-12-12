// The face editor and the update banner, wired to the design (d62, ADR-0101). Every change goes
// through the place's own one-undo-step writer; the drawn models come from the organisation's
// catalogue on the server.
import { useCallback, useMemo, useRef, type ReactNode } from 'react';

import type { PortFace } from '../../../document/compat';
import {
  applyDrawingAll,
  boxesDrawnFrom,
  captureDrawing,
  editFace,
  markDrawnAs,
  planUpdate,
  sameFaces,
  setMarkText,
  type FaceEdit,
} from '../../../document/faceMarks';
import type { Document } from '../../../document/model';
import type { ChassisView } from '../../../document/view';
import { FaceEditor } from './FaceEditor';
import type { FacePanelModel, SaveMeta } from './FacePanel';
import { boxKindOf } from './faceItems';
import { ModelBanner } from './ModelBanner';
import { useDrawnModels } from './useDrawnModels';

type Write = <T>(make: (d: Document, opts: { actor: string } | undefined) => { doc: Document; out: T }) => T | undefined;

export interface FaceDrawing {
  renderFaceEditor: (device: ChassisView, done: () => void, paused: boolean) => ReactNode;
  renderModelBanner: (device: ChassisView) => ReactNode;
}

export function useFaceDrawing(args: { doc: Document | null; write: Write; organisationId: string | null; accountId: string | null; canDraw: boolean; onUndo: () => void; onRedo: () => void }): FaceDrawing {
  const { doc, write, organisationId, accountId, canDraw, onUndo, onRedo } = args;
  const models = useDrawnModels(organisationId);
  // A save resolves after the server answers: it writes through the newest writer, never a stale one.
  const latest = useRef({ doc, write });
  latest.current = { doc, write };

  const modelFor = useCallback(
    (device: ChassisView): FacePanelModel => {
      const ref = device.drawnModel ?? null;
      const versions = ref ? (models.models.get(ref.id) ?? []) : [];
      const mine = versions.find((v) => v.version === ref?.version);
      const newest = versions[versions.length - 1];
      // The box says it is drawn from a version only while its faces still are that version: a box
      // edited since, or pointed at a version it was never drawn from, does not borrow its vouch.
      const shape = { kind: boxKindOf(device), heightU: device.heightU };
      const matches = doc !== null && mine !== undefined && sameFaces(captureDrawing(doc, device.id, shape, { name: '' }), mine.drawing);
      const current = ref
        ? { id: ref.id, name: (mine ?? newest)?.drawing.name ?? 'this model', version: ref.version, latest: Math.max(ref.version, newest?.version ?? 0), signedBy: mine?.signedBy ?? null, matches, latestSigned: (newest?.signedBy ?? null) !== null }
        : null;
      return {
        available: organisationId !== null,
        loaded: models.loaded,
        error: models.error,
        current,
        signing: mine ? { drawing: mine.drawing, version: mine.version } : null,
        canSign: models.steward && mine !== undefined && mine.signedBy === null && mine.createdBy !== accountId,
        onSave: async (meta: SaveMeta, asNewVersion: boolean) => {
          const now = latest.current.doc;
          if (!now) throw new Error('The design is not open.');
          const drawing = captureDrawing(now, device.id, { kind: boxKindOf(device), heightU: device.heightU }, meta);
          const next = asNewVersion && current ? { model: current.id, base: current.latest } : undefined;
          const saved = await models.save(drawing, next);
          latest.current.write((d, o) => ({ doc: markDrawnAs(d, device.id, { id: saved.id, version: saved.version }, o), out: null }));
          return `Saved as ${drawing.name}, version ${saved.version}, in the organisation’s catalogue. Unvouched until a Steward signs it.`;
        },
        onSign: async () => {
          if (current) await models.sign(current.id, current.version);
        },
        choices: [...models.models.values()].map((vs) => vs[vs.length - 1]!).map((v) => ({ id: v.id, name: v.drawing.name, version: v.version, signed: v.signedBy !== null })),
        onUse: (modelId: string, removeGone?: boolean) => {
          const vs = models.models.get(modelId) ?? [];
          const v = vs[vs.length - 1];
          const now = latest.current.doc;
          if (!v || !now) return null;
          const removed = planUpdate(now, device.id, v.drawing).removed;
          if (removed.length > 0 && removeGone === undefined) return removed.map((r) => r.label);
          latest.current.write((d, o) => ({ doc: applyDrawingAll(d, [device.id], v.drawing, { id: v.id, version: v.version }, removeGone, o), out: null }));
          return null;
        },
      };
    },
    [doc, models, organisationId, accountId],
  );

  const renderFaceEditor = useCallback(
    (device: ChassisView, done: () => void, paused: boolean) => (
      <FaceEditor
        chassis={device}
        onEdit={(face: PortFace, change: FaceEdit) => write((d, o) => ({ doc: editFace(d, device.id, { kind: boxKindOf(device), heightU: device.heightU }, face, change, o), out: true })) === true}
        onSetText={(markId, words) => void write((d, o) => ({ doc: setMarkText(d, device.id, markId, words, o), out: null }))}
        onUndo={onUndo}
        onRedo={onRedo}
        onDone={done}
        model={modelFor(device)}
        paused={paused}
      />
    ),
    [write, onUndo, onRedo, modelFor],
  );

  const renderModelBanner = useCallback(
    (device: ChassisView) => {
      const ref = device.drawnModel;
      if (!doc || !ref || !canDraw || device.model !== '') return null;
      const versions = models.models.get(ref.id) ?? [];
      const newest = versions[versions.length - 1];
      if (!newest || newest.version <= ref.version) return null;
      const drawing = newest.drawing;
      const to = { id: ref.id, version: newest.version };
      const behind = boxesDrawnFrom(doc, ref.id).filter((b) => b.version < newest.version);
      const others = behind.filter((b) => b.id !== device.id).map((b) => b.id);
      const plan = planUpdate(doc, device.id, drawing);
      const removedAll = [device.id, ...others].flatMap((id) => (id === device.id ? plan.removed : planUpdate(doc, id, drawing).removed));
      return (
        <ModelBanner
          key={`${ref.id}.${newest.version}`}
          u={{
            host: device.hostname || 'This box',
            name: drawing.name,
            from: ref.version,
            to: newest.version,
            savedAt: newest.createdAt,
            signed: newest.signedBy !== null,
            others: others.length,
            plan,
            removedAll,
            onUpdate: (all, removeGone) => void write((d, o) => ({ doc: applyDrawingAll(d, all ? [device.id, ...others] : [device.id], drawing, to, removeGone, o), out: null })),
          }}
        />
      );
    },
    [doc, canDraw, models.models, write],
  );

  return useMemo(() => ({ renderFaceEditor, renderModelBanner }), [renderFaceEditor, renderModelBanner]);
}
