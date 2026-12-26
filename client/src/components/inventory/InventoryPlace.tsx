import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';

import { WorkFields } from '../work/WorkFields';
import { getSession } from '../../state/sessionState';
import { viewOfAll, type ClosetView } from '../../document/view';
import { guessModel } from '../../document/guessModel';
import { previewSwapIn } from '../../document/swapModel';
import { deriveNetworks, type NetworksDerived } from '../../document/networks-derive';
import { deriveIpam, type IpamDerived } from '../../document/ipam';
import { pastePrefixRows, pasteVlanRows } from '../../document/ipam-write';
import { type DesignSession } from '../design/useDesignSession';
import { useCorrections } from '../design/useCorrections';
import { WaitingPage, type CorrectionsApi } from './CableCorrections';
import { applyCorrection, whyNotApplicable } from './corrections';
import { EditorFor, type FieldsActions, type NotesActions, type Selection, type TagsActions } from '../drawing';
import { paletteFromCatalogue } from '../racks/palette';
import type { InventoryPrintable } from '../../print/inventoryTable';
import { Shell } from '../Shell';
import type { ShellProps } from '../shell/types';
import { usePaletteActions } from '../shell/paletteRegistry';
import { viewActions } from '../shell/viewActions';
import { DataTable } from './DataTable';
import { ItemPage } from './ItemPage';
import type { FieldFor, FieldType } from '../../api/fieldDefinitions';
import { ImportDialog } from '../import/ImportDialog';
import type { FieldDefView } from '../../document/fields';
import { ListToolbar, type KindFilter } from './ListToolbar';
import { isKind, kindNoun } from './kinds';
import { listIssues } from '../../document/issues';
import { isNodeOfKind, type Document } from '../../document/model';
import { restoreTo } from '../../document/restore';
import { SampleChip } from '../home/SampleChip';
import { withStartAgain } from '../shell/path';
import { sampleOfDesign } from '../home/firstSteps';
import { ToolRow } from './ToolRow';
import { EverywherePanel } from './EverywherePanel';
import { IssuesList } from '../troubleshoot/IssuesList';
import { modelRows } from '../../document/firmware';
import { FirmwareContext } from '../firmware/context';
import { FirmwareList, FIRMWARE_OFF_WORDS } from '../firmware/FirmwareList';
import { ImagePage } from '../firmware/ImagePage';
import { ModelPage } from '../firmware/ModelPage';
import { UploadForm } from '../firmware/UploadForm';
import { imageRows } from '../firmware/images';
import { modelKey, modelOfKey, modelTableRows } from '../firmware/rows';
import { nextSorts, setSort, sortRows } from './sorting';
import { ColumnMenu } from './ColumnMenu';
import { phoneColumns } from './fitColumns';
import { usePhone } from '../phone/usePhone';
import { useWindowWidth } from '../shell/Dock';
import { ListFoot } from './ListFoot';
import { PROGRESS_FROM, applyPlan, applyPlanChunked, bulkStillUndoable, dryRun, keepSelected, type BulkPlan } from './bulk';
import { undo as undoBatch } from '../../document/undo';
import { schemaFor, type QuerySchema } from './rowQuery';
import { RELATED_KINDS, buildRelateGraph, filterRelated, type RelateGraph } from './relate';
import { FullFilter } from './FullFilter';
import type { FilterLit } from './FilterOnCanvas';
import { readFilter, writeFilter } from './relateWords';
import { fieldState, joinUnits, quoteValue, setField, units } from './query';
import { useListState } from './useListState';
import { linkTarget } from './links';
import { listKey, loadMemory, saveMemory, type ListMemory } from './listView';
import { parseHash, placeLabel, type ListState } from './listState';
import { FindBox } from './FindBox';
import { buildSearchIndex, stockSearchRows, type Hit } from './search';
import { useWorkKinds } from './useWorkKinds';
import { WhereBar } from './WhereBar';
import { CountPage, CountsList } from '../verify/CountsPage';
import { ReceiveSheet } from '../receive/ReceiveSheet';
import { UnsortedPage } from '../receive/UnsortedPage';
import { useUnsorted } from '../receive/useUnsorted';
import { useOffers } from '../receive/useOffers';
import type { PlaceRequest } from '../purchases/placeRequest';
import { ReceiveOrder } from '../receive/receiveOrder';
import { useReceiving } from '../receive/useReceiving';
import type { VerifyApi } from '../verify/useVerify';
import type { CountScope } from '../verify/classify';
import { verifyScopeFromWhere } from '../verify/scope';
import { withVerified } from './lastVerified';
import { scanHash } from '../phone/scan';
import { buildPlaceIndex, hasWhere, inWhere, NO_WHERE, whereOptions } from './placeIndex';
import { FilterLine } from './FilterLine';
import { ListHead } from './ListHead';
import { SideList } from './SideList';
import { PINNED_VIEWS, addMine, loadMine, removeMine, renameMine, saveMine, updateMine, type SavedView } from './views';
import { useSharedViews } from './useSharedViews';
import type { ViewActions } from './ViewRow';
import { NetworksPanel } from './NetworksPanel';
import { AddPrefixForm, AddVlanForm, PrefixPage, VlanPage } from './IpamPages';
import { PasteDialog, type CustomPaste } from './PasteDialog';
import { PasteGateBoundary } from '../paste/PasteGateBoundary';
import {
  CAN_ADD,
  FACETS,
  KINDS,
  addThing,
  addressRows,
  allColumns,
  applyCellEdits,
  cableRows,
  defaultColumnKeys,
  deviceRows,
  portRows,
  partRows,
  prefixRows,
  rackRows,
  vlanKindRows,
  type CellEdit,
  type Column,
  type InvRow,
  type Kind,
} from './kinds';
import './inventory.css';
import { EmptyState } from '../ui/EmptyState';
import { SkeletonRows } from '../ui/Skeleton';
import { loadSheet, saveSheet } from './sheetPref';
import { StockPanel, StoreBinPage } from './StockPanel';
import { WarrantyCopyOffer } from '../warranty/WarrantyCopyOffer';
import { WriteOffDialog, type WriteOffTarget } from './WriteOffDialog';
import { TagsPanel } from './TagsPanel';
import { listTags } from '../../document/tags';
import { saveLook } from '../drawing/look';
import { PasswordsPage, useVaultCount } from '../vault/Screens';
import { VaultPlaceContext, useVault } from '../vault/useVault';
import { edgesIn } from '../../document/model';
import { referenceFor } from '../termix/loginRef';
import { LabelsPreview } from '../../print/LabelsPreview';
import { brotherCableRows, isLabelListKind, labelItems, storeLabel, type LabelItem } from '../../print/labels';
import { isStoreId, storeById } from '../../document/stock';
import { loadJsonPref, saveJsonPref } from '../../prefs';
import { TermixSend } from '../termix/TermixSend';
import { presenceCell, useTermixPresence } from '../termix/useTermixPresence';
import { useTermix } from '../termix/useTermix';
import { askPanel } from '../drawing/Editor';
import { DEVICE_WORDS, deviceMenuItems, type MenuActions, type MenuItem } from '../drawing/contextMenuItems';
import { deviceMenuActions } from '../drawing/deviceMenuActions';
import { duplicateDeviceChange, removeDeviceChange, takeOutChange } from '../drawing/editorChanges';
import { ChecksSurface } from '../checks/ChecksPanel';
import { totalCount } from '../checks/checksModel';
import { useAddressLinkFindings } from '../checks/addressLinks';
import { useIpPlanFindings } from '../checks/ipPlanChecks';
import { useSiteLinkFindings } from '../checks/siteLinkChecks';
import { useChecksController } from '../checks/useChecksController';
import { useDesignEngine, useMirrorFor, type DesignEngine } from '../design/useDesignEngine';
import { useDnsActions } from '../design/useDnsActions';
import { useHostnameActions } from '../design/useHostnameActions';
import { useWifiActions } from '../design/useWifiActions';
import { elementRow } from './elementRow';
import { SelectThing, SelectThingHint } from '../shell/ThingName';
import type { SideTab } from '../shell/sideSlot';

const EMPTY_VIEW: ClosetView = { premisesId: '', racks: [], cables: [], rows: [], surfaces: [], unplaced: [], free: [], lines: [], labels: [] };
const EMPTY_NETWORKS_DERIVED: NetworksDerived = { vlanRows: [], subnetRows: [], dockerNetworkRows: [], dockerUnattachedContainers: [] };
const EMPTY_IPAM: IpamDerived = { prefixes: [], vlans: [] };
/** Kinds read off the network derivation. */
const NETWORK_KINDS: ReadonlySet<Kind> = new Set<Kind>(['networks', 'addresses', 'prefixes', 'vlans']);
/** r31-bar A: the lists the Sheet shows as tabs along the bottom, one spreadsheet each. */
const SHEET_KINDS: ReadonlySet<Kind> = new Set<Kind>(['devices', 'ports', 'parts', 'racks', 'cables', 'models', 'prefixes', 'vlans', 'addresses']);

export interface InventoryPlaceProps extends Omit<ShellProps, 'editor' | 'rail' | 'children'> {
  session: DesignSession;
  /** The design's one engine and mirror (`useDesignEngine`, held in DesignPlace), for Checks. Absent in tests: the
   * place makes its own. */
  engine?: DesignEngine;
  /** "Show on canvas": switches the place to the canvas with `selection` chosen; `then` names a device menu
   * item (`DEVICE_WORDS`) the canvas runs once it is there (sign-off r58: Inventory's menu hands off). */
  onShowOnRack: (selection: Selection, then?: string) => void;
  /** What is selected, by element id, for presence (ADR-0063 §12). */
  onSelectedChange?: (id: string | null) => void;
  /** An Inventory issue page's "Show on canvas": the Canvas place with that issue open. */
  onShowIssue?: (issueId: string) => void;
  /** A Maintenance row (#375): the Canvas place with that plan open in its panel. */
  onOpenPlan?: (planId: string) => void;
  /** The full filter's "Show on canvas" (d48): the Canvas place with the results lit and the rest faded. */
  onShowFilter?: (lit: FilterLit) => void;
  /** The table as shown (columns, filtered and sorted rows), for the print pack; `null` when no table is shown. */
  onPrintableChange?: (printable: InventoryPrintable | null) => void;
  notesActions: NotesActions;
  tagsActions: TagsActions;
  fieldsActions: FieldsActions;
  /** The organisation's field definitions (ADR-0062). */
  fieldDefs: readonly FieldDefView[];
  /** Makes an organisation-wide field (the importer's new columns). */
  createField: (kind: FieldFor, name: string, type: FieldType) => Promise<{ refused: string } | void>;
  /** Runs pasted text through the redaction gate (CLAUDE.md rule 4). */
  redact: (text: string) => Promise<string>;
  accountId: string | null;
  /** The organisation the design is in, for the corrections store. */
  organisationId: string;
  /** Units chosen on a slip to put into this design (ADR-0111): Unsorted opens holding them. */
  placeRequest?: PlaceRequest | null;
  onPlaceRequestDone?: () => void;
  onOpenPurchase?: (purchase: string) => void;
  /** Ids an open AI idea names, marked in the list (ADR-0072 decision 7). */
  aiTargets?: ReadonlySet<string>;
  /** The design as its first save made it, for the Sample chip's reset. */
  loadFirstSave?: () => Promise<Document>;
  /** Verify (ADR-0094): the counts store and the sheet's controls, held in DesignPlace. Absent in tests: no Verify. */
  verify?: VerifyApi;
}

/** Lets the page paint before the next step of a long job. */
const nextPaint = (): Promise<void> =>
  new Promise((resolve) => {
    if (typeof requestAnimationFrame === 'function') requestAnimationFrame(() => setTimeout(resolve, 0));
    else setTimeout(resolve, 0);
  });

function kindLabelOf(kind: Kind): string {
  return KINDS.find((k) => k.key === kind)?.label ?? kind;
}

function kindWord(kind: Kind): string {
  return KINDS.find((k) => k.key === kind)?.label.toLowerCase() ?? 'this list';
}

function columnPrefsKey(kind: Kind): string {
  return `fathom.inventory.columns.${kind}`;
}

function loadColumnPrefs(kind: Kind): string[] | null {
  return loadJsonPref(columnPrefsKey(kind), (raw) => (Array.isArray(raw) && raw.every((x) => typeof x === 'string') ? (raw as string[]) : null), null);
}

function saveColumnPrefs(kind: Kind, keys: string[]): void {
  saveJsonPref(columnPrefsKey(kind), keys);
}

const ON_HAND_KEY = 'fathom.inventory.onHand';

function readSession(key: string): string | null {
  try {
    return window.sessionStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeSession(key: string, value: string | null): void {
  try {
    if (value == null) window.sessionStorage.removeItem(key);
    else window.sessionStorage.setItem(key, value);
  } catch {
    // Storage blocked: the switch simply is not remembered.
  }
}

/**
 * Inventory (ADR-0062): kinds down the left, a table in the middle, the selected thing's page
 * beside it. Every edit goes through the same document commands the canvas editor uses.
 */
export function InventoryPlace(props: InventoryPlaceProps) {
  const { session, onShowOnRack, onShowIssue, onOpenPlan, onShowFilter, onSelectedChange, onPrintableChange, notesActions, tagsActions, fieldsActions, fieldDefs, createField, redact, accountId, organisationId, lens, aiTargets, loadFirstSave, engine, verify, placeRequest, onPlaceRequestDone, onOpenPurchase, ...shellProps } = props;
  const { doc, catalogue, loadError, saveRefusal, canDraw, handleEdit, applyDocChange, reloadDesign } = session;

  const { ls, go, back: stepBack, backLabel, moves } = useListState();
  // r31-bar A: the Sheet face, kept in this browser (`sheetPref.ts`).
  const [sheetPref, setSheet] = useState(loadSheet);
  // A phone draws the columns that fit its width; the table never scrolls sideways there (ADR-0075).
  const phone = usePhone();
  // Sign-off ui-r1-narrow: a phone has one tab bar, its own. Find is always the Inventory face there, with the
  // kinds in the picker at its top; the Sheet's own tabs along the foot were a second bar above the phone's.
  // The choice is kept for the desk.
  const sheet = sheetPref && !phone;
  // ADR-0076: Parts shows what is fitted, or what is on hand (spares, on order, away for repair).
  // Kept for the session, like the rest of the list, so leaving for the canvas and coming back keeps it.
  const [onHand, setOnHandState] = useState(() => readSession(ON_HAND_KEY) === '1');
  const setOnHand = (on: boolean) => {
    setOnHandState(on);
    writeSession(ON_HAND_KEY, on ? '1' : null);
  };
  const kind: Kind = isKind(ls.kind) ? ls.kind : 'devices';
  const openKey = ls.open || null;
  const q = ls.q;
  const sorts = ls.sorts;
  const [checked, setChecked] = useState<ReadonlySet<string>>(new Set());
  const [lastChecked, setLastChecked] = useState<string | null>(null);
  /** Where the list was scrolled to, so Back returns there. */
  const scrollTop = useRef(0);
  /** The row last opened, marked when the list comes back. */
  const [lastOpened, setLastOpened] = useState<string | null>(null);
  // Back, Forward, a reload and Back-after-Find put the list's scroll and ticks back from the
  // session's memory of that list (listView.ts). The first render counts as a move.
  const [seenMoves, setSeenMoves] = useState(-1);
  if (seenMoves !== moves) {
    setSeenMoves(moves);
    const m = loadMemory(window.sessionStorage, listKey(ls));
    scrollTop.current = m?.top ?? 0;
    setChecked(new Set(m?.checked ?? []));
    setLastOpened(m?.lastOpened ?? null);
  }
  const [prefs, setPrefs] = useState<string[] | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // The filter line stays folded until Filter is pressed or a filter is set (r30-small).
  const [filterShown, setFilterShown] = useState(false);
  // Filter ⤢ (d48): the full-screen relational filter over the list, opened on this line; null when closed.
  const [fullFilter, setFullFilter] = useState<string | null>(null);
  const [labels, setLabels] = useState<{ items: LabelItem[]; note?: string; cables?: boolean; brotherRows?: string[][] } | null>(null);
  const [pasteText, setPasteText] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  // The design as it was when the importer opened, and as it is now (the dialog's callback is old by
  // the time a long import finishes). An import is applied only to the design it was made against.
  const importBase = useRef<typeof doc>(null);
  const liveDoc = useRef(doc);
  liveDoc.current = doc;
  const [addingRaw, setAdding] = useState<'prefix' | 'vlan' | 'waiting' | 'upload' | null>(null);
  // Opening a page (a link, Back, a pasted address) puts away the form or list that was shown in its place.
  const adding = openKey ? null : addingRaw;
  const [mine, setMine] = useState<SavedView[]>(loadMine);

  const corrections = useCorrections(organisationId, session.designId);
  const shared = useSharedViews(organisationId, session.designId);
  // A refused share, rename or remove is said where the list's other notices are.
  useEffect(() => {
    if (shared.error) setNotice(shared.error);
  }, [shared.error]);
  const unsorted = useUnsorted(organisationId, verify ? (session.designId ?? undefined) : undefined);
  const offers = useOffers(organisationId, verify ? (session.designId ?? undefined) : undefined);
  const firmware = useContext(FirmwareContext);

  const view = useMemo<ClosetView>(() => (doc ? viewOfAll(doc, catalogue) : EMPTY_VIEW), [doc, catalogue]);
  const placeIdx = useMemo(() => buildPlaceIndex(doc, view), [doc, view]);

  // Networks, addresses, prefixes and VLANs share one derivation, computed only when one of them
  // is shown, and a debounced one for the rail counts.
  const networksDerived = useMemo(() => {
    if (!doc || !NETWORK_KINDS.has(kind)) return EMPTY_NETWORKS_DERIVED;
    try {
      return deriveNetworks(doc);
    } catch {
      return EMPTY_NETWORKS_DERIVED;
    }
  }, [doc, kind]);
  const ipam = useMemo(() => {
    if (!doc || (kind !== 'prefixes' && kind !== 'vlans')) return EMPTY_IPAM;
    try {
      return deriveIpam(doc, networksDerived);
    } catch {
      return EMPTY_IPAM;
    }
  }, [doc, kind, networksDerived]);
  const [background, setBackground] = useState<{ networks: number; addresses: number; prefixes: InvRow[]; vlans: InvRow[]; prefixData: IpamDerived['prefixes'] } | null>(null);
  useEffect(() => {
    if (!doc) return undefined;
    const timer = window.setTimeout(() => {
      try {
        const d = deriveNetworks(doc);
        const derived = deriveIpam(doc, d);
        setBackground({
          networks: d.vlanRows.length + d.subnetRows.length + d.dockerNetworkRows.length,
          addresses: addressRows(doc, d.subnetRows, (id) => id, d.vlanRows).length,
          prefixes: prefixRows(derived.prefixes),
          vlans: vlanKindRows(derived.vlans),
          prefixData: derived.prefixes,
        });
      } catch {
        setBackground({ networks: 0, addresses: 0, prefixes: [], vlans: [], prefixData: [] });
      }
    }, 250);
    return () => window.clearTimeout(timer);
  }, [doc]);

  const rowsByKind = useMemo(() => {
    if (!doc) return { devices: [], racks: [], cables: [], ports: [] } as Record<string, InvRow[]>;
    return {
      devices: deviceRows(doc, view, fieldDefs, placeIdx),
      racks: rackRows(doc, view, fieldDefs, placeIdx),
      cables: cableRows(doc, view, placeIdx, fieldDefs),
      ports: portRows(doc, view, placeIdx, fieldDefs),
      parts: partRows(doc, view, placeIdx),
    } as Record<string, InvRow[]>;
  }, [doc, view, placeIdx, fieldDefs]);

  // ADR-0091 as built: Checks on Inventory and Sheet, from the design's one engine. The panel stays folded until the
  // person opens it (it would cover the list); a name in it opens that item's page.
  const ownEngine = useDesignEngine();
  const designEngine = engine ?? ownEngine;
  const { mirrorNow, withMirror } = useMirrorFor(designEngine, doc);
  const wifi = useWifiActions({ doc, canDraw, accountId, applyDocChange, withMirror, organisationId });
  const hostnames = useHostnameActions({ doc, canDraw, accountId, applyDocChange, withMirror });
  const dns = useDnsActions({ doc, canDraw, accountId, applyDocChange, withMirror });
  const cableName = useCallback((id: string) => rowsByKind.cables?.find((r) => r.ids.cableId === id)?.title, [rowsByKind]);
  const workKinds = useWorkKinds({ doc, placeIdx, kind, withMirror, onOpenPlan, nameOf: cableName });
  const { docs: docsList, maintenance: plansList } = workKinds;
  const linkFindings = useSiteLinkFindings(doc, organisationId, session.designId);
  const planChecks = useIpPlanFindings(doc, organisationId, session.designId);
  const addressFindings = useAddressLinkFindings(doc, canDraw ? applyDocChange : undefined, accountId ?? undefined);
  const extraFindings = useMemo(() => [...linkFindings, ...planChecks.findings, ...addressFindings], [linkFindings, planChecks.findings, addressFindings]);
  const planAside = useMemo(
    () =>
      planChecks.ignored > 0
        ? { text: `${planChecks.ignored} IP plan ${planChecks.ignored === 1 ? 'finding' : 'findings'} ignored in this browser`, action: { label: 'Show again', run: async () => planChecks.unignore() } }
        : null,
    [planChecks],
  );
  const checks = useChecksController({
    doc,
    boot: designEngine.ensureMirror,
    mirrorNow,
    loadCostMs: designEngine.loadCostMs,
    extra: extraFindings,
    aside: planAside,
    foldedUntilChosen: true,
  });

  // Where: counts, lists and search all follow it (listState.where).
  const where = ls.where;
  const whereOn = hasWhere(where);
  const whereOpts = useMemo(() => whereOptions(placeIdx.racks.values(), where), [placeIdx, where]);
  // Last verified (ADR-0094 decision 7) is laid over the lists, not the search index: Find reads `rowsByKind`.
  const verifiedAt = verify?.store.verified ?? null;
  const scoped = useMemo(() => {
    let rowsHere = rowsByKind;
    if (whereOn) {
      const out: Record<string, InvRow[]> = {};
      for (const k of Object.keys(rowsByKind)) out[k] = rowsByKind[k]!.filter((r) => inWhere(r.places, where));
      rowsHere = out;
    }
    return withVerified(rowsHere, verifiedAt);
  }, [rowsByKind, where, whereOn, verifiedAt]);

  const termix = useTermix();
  const presence = useTermixPresence(termix.url, kind === 'devices');
  const docRows = useMemo<InvRow[]>(() => {
    if (!doc) return [];
    if (kind === 'addresses') {
      const labelOf = (id: string) => rowsByKind.devices?.find((r) => r.deviceNodeId === id)?.title ?? id;
      return addressRows(doc, networksDerived.subnetRows, labelOf, networksDerived.vlanRows);
    }
    if (kind === 'prefixes') return prefixRows(ipam.prefixes).filter((r) => inWhere(r.places, where));
    if (kind === 'vlans') return vlanKindRows(ipam.vlans).filter((r) => inWhere(r.places, where));
    if (kind === 'models') return modelTableRows(modelRows(doc));
    if (kind === 'docs') return docsList.filter((r) => inWhere(r.places, where));
    if (kind === 'maintenance') return plansList.filter((r) => inWhere(r.places, where));
    return scoped[kind] ?? [];
  }, [doc, kind, rowsByKind, scoped, networksDerived, ipam, where, docsList, plansList]);
  // In Termix (ADR-0080 decision 11): Termix's view laid over the rows, never written to the design.
  const baseRows = useMemo<InvRow[]>(
    () => (kind === 'devices' && termix.url ? docRows.map((r) => ({ ...r, cells: { ...r.cells, termix: presenceCell(presence.hosts, r.cells.mgmt ?? '') } })) : docRows),
    [docRows, kind, termix.url, presence.hosts],
  );

  const kindLabel = KINDS.find((k) => k.key === kind)!.label;
  // A page opens from the whole design, not the Where-narrowed list: a link can lead outside Where.
  const openRow = openKey ? ((rowsByKind[kind] ?? baseRows).find((r) => r.key === openKey) ?? baseRows.find((r) => r.key === openKey) ?? null) : null;

  // Writes what the list on screen remembers (scroll, ticks, the row opened) before it is left.
  const checkedRef = useRef(checked);
  checkedRef.current = checked;
  const lastOpenedRef = useRef(lastOpened);
  lastOpenedRef.current = lastOpened;
  const rememberList = (extra?: Partial<ListMemory>) =>
    saveMemory(window.sessionStorage, listKey(ls), { top: scrollTop.current, checked: [...checkedRef.current], lastOpened: lastOpenedRef.current, ...extra });
  const scrollSave = useRef<number | null>(null);
  // Leaving Inventory (for the canvas, say) mid-scroll still writes where the list was.
  const rememberRef = useRef(rememberList);
  rememberRef.current = rememberList;
  useEffect(
    () => () => {
      if (scrollSave.current === null) return;
      window.clearTimeout(scrollSave.current);
      rememberRef.current();
    },
    [],
  );
  const here = listKey(ls);
  useEffect(() => {
    if (!openKey && !adding) rememberList();
  }, [checked, lastOpened, here]); // eslint-disable-line react-hooks/exhaustive-deps -- remember on a tick or a move, not on every render.
  /** A move to another page or list: a new history entry whose Back goes to where this was. */
  const push = (patch: Partial<ListState>, extra?: Partial<ListMemory>) => {
    if (!openKey) rememberList(extra);
    if (extra?.lastOpened !== undefined) setLastOpened(extra.lastOpened);
    go(patch, 'push', hereLabel);
  };

  const scopedCount = (rows: readonly InvRow[] | undefined): number | null => (rows ? rows.filter((r) => inWhere(r.places, where)).length : null);

  const modelCount = useMemo(() => (doc ? modelRows(doc).length : 0), [doc]);
  const firmwareCount = useMemo(() => (doc ? imageRows({ doc, images: firmware?.server.images ?? [] }).length : 0), [doc, firmware?.server.images]);
  const vaultPlace = useContext(VaultPlaceContext);
  const vaultCount = useVaultCount(vaultPlace?.organisation ?? '');
  // A vault login marked on a ticked device goes to Termix by reference (ADR-0080 decision 3).
  const vaultForTermix = useVault(vaultPlace?.organisation ?? '');
  const termixReference = (chassisId: string): string | null => {
    const deviceId = doc ? edgesIn(doc, chassisId, 'HasChassis')[0]?.from : undefined;
    if (!vaultPlace || !deviceId || vaultForTermix.load.status !== 'ready') return null;
    return referenceFor(vaultForTermix.load.value.outside, vaultPlace.design, deviceId)?.reference ?? null;
  };
  const counts: Record<Kind, number | null> = {
    devices: scoped.devices?.length ?? 0,
    racks: scoped.racks?.length ?? 0,
    cables: scoped.cables?.length ?? 0,
    ports: scoped.ports?.length ?? 0,
    parts: scoped.parts?.length ?? 0,
    networks: kind === 'networks' ? networksDerived.vlanRows.length + networksDerived.subnetRows.length + networksDerived.dockerNetworkRows.length : (background?.networks ?? null),
    prefixes: kind === 'prefixes' ? baseRows.length : scopedCount(background?.prefixes),
    vlans: kind === 'vlans' ? baseRows.length : scopedCount(background?.vlans),
    addresses: kind === 'addresses' ? baseRows.length : (background?.addresses ?? null),
    issues: doc ? listIssues(doc).length : 0,
    docs: scopedCount(docsList),
    maintenance: scopedCount(plansList),
    tags: doc ? listTags(doc, { includeEmpty: true }).length : 0,
    counts: verify ? verify.store.list.filter((c) => c.state === 'finished').length : 0,
    unsorted: verify ? unsorted.list.filter((e) => e.state === 'waiting').length + offers.list.length : 0,
    models: modelCount,
    firmware: firmwareCount,
    passwords: vaultCount,
    everywhere: null,
  };

  // Find anything reads the whole design, Where applied afterwards so it can say what it hid.
  const [findArmed, setFindArmed] = useState(false);
  const [findSlot, setFindSlot] = useState<HTMLDivElement | null>(null);
  const searchIndex = useMemo(
    () =>
      findArmed || ls.find
        ? buildSearchIndex({ devices: rowsByKind.devices ?? [], ports: rowsByKind.ports ?? [], racks: rowsByKind.racks ?? [], cables: rowsByKind.cables ?? [], idx: placeIdx, prefixes: background?.prefixData, vlans: background?.vlans, stock: doc ? stockSearchRows(doc) : [] })
        : null,
    [findArmed, ls.find, rowsByKind, placeIdx, background, doc],
  );
  // The stock item find asked for: On hand opens it.
  const [stockFocus, setStockFocus] = useState<string | undefined>(undefined);
  // An address naming one spare (the Work tab's warranties) opens it in On hand, as find does.
  const spareAsked = kind === 'parts' && openKey?.startsWith('stock-item:') ? openKey : null;
  useEffect(() => {
    if (spareAsked === null) return;
    setStockFocus(spareAsked);
    setOnHand(true);
    go({ open: '' }, 'replace');
    // Only a new ask; `go` and the setter are not what it waits for.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [spareAsked]);
  const openHit = (h: Hit) => {
    setPrefs(null);
    setNotice(null);
    setAdding(null);
    if (h.row.key.startsWith('stock-item:')) {
      setStockFocus(h.row.key);
      setOnHand(true);
      push({ kind: 'parts', q: '', sorts: [], view: '', open: '', tab: '', find: '' });
      return;
    }
    push({ kind: h.kind, q: '', sorts: [], view: '', open: h.row.key, tab: '', find: '' });
  };

  const verifyOn = verify !== undefined;
  const columnsAll = useMemo(
    () => allColumns(kind, fieldDefs).filter((c) => (c.key !== 'termix' || termix.url !== null) && (c.key !== 'verified' || verifyOn)),
    [kind, fieldDefs, termix.url, verifyOn],
  );
  const columns = useMemo<Column[]>(() => {
    const keys = prefs ?? loadColumnPrefs(kind) ?? defaultColumnKeys(kind, lens);
    const byKey = new Map(columnsAll.map((c) => [c.key, c]));
    const picked = keys.map((k) => byKey.get(k)).filter((c): c is Column => c !== undefined);
    return picked.length > 0 ? picked : columnsAll.slice(0, 4);
  }, [columnsAll, prefs, kind, lens]);

  // Sign-off ui-r1-narrow: on a phone, the name and where it is; the rest is on the row's page.
  const windowWidth = useWindowWidth();
  const shownColumns = useMemo(() => (phone ? phoneColumns(columns, windowWidth) : columns), [phone, columns, windowWidth]);

  const schema = useMemo(() => schemaFor(kindWord(kind), columnsAll, FACETS[kind] ?? []), [kind, columnsAll]);
  // The relational words (d48) need the design's devices and drawn cables; built once per design, and only when asked.
  const relateGraph = useMemo(() => {
    let g: RelateGraph | null = null;
    return () => (g ??= doc ? buildRelateGraph({ view, idx: placeIdx, devices: rowsByKind.devices ?? [], networks: () => deriveNetworks(doc) }) : null);
  }, [doc, view, placeIdx, rowsByKind]);
  const filtered = useMemo(() => filterRelated(baseRows, schema, q, kind, relateGraph, placeIdx), [baseRows, schema, q, kind, relateGraph, placeIdx]);
  const rows = useMemo(() => sortRows(filtered.rows, sorts), [filtered, sorts]);

  // r14 A1: the device list narrows by role in one click; the pick is a `role:` term in the line.
  const roleFilter = useMemo<KindFilter | undefined>(() => {
    if (kind !== 'devices') return undefined;
    const counts = new Map<string, number>();
    for (const r of baseRows) {
      const role = r.cells.role ?? '';
      if (role !== '') counts.set(role, (counts.get(role) ?? 0) + 1);
    }
    const picked = fieldState(q, 'role').values;
    const options = [...counts]
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .slice(0, 4)
      .map(([value, count]) => ({ value, count, label: roleWord(value) }));
    return {
      label: 'Show devices by role',
      options,
      current: picked.length === 1 ? picked[0]!.toLowerCase() : null,
      onPick: (value) => go({ q: setField(q, 'role', { values: value ? [value] : [], min: '', max: '', has: '' }) }),
    };
  }, [kind, baseRows, q]); // eslint-disable-line react-hooks/exhaustive-deps -- `go` is a fresh closure each render.

  const allViews = useMemo(() => [...PINNED_VIEWS, ...mine, ...shared.views], [mine, shared.views]);
  const currentView = ls.view ? allViews.find((v) => v.id === ls.view && v.kind === kind) : undefined;
  /** The place being left, as the next entry's Back label: the open item's name, else the saved view, else the kind. */
  const hereLabel = openKey ? placeLabel({ openTitle: openRow?.title, kindLabel }) : placeLabel({ viewName: currentView?.name, kindLabel });
  const kindSchemas = useMemo(() => {
    const out: Partial<Record<Kind, QuerySchema>> = {};
    for (const k of ['devices', 'ports', 'racks', 'cables'] as const) out[k] = schemaFor(kindWord(k), allColumns(k, fieldDefs), FACETS[k] ?? []);
    return out;
  }, [fieldDefs]);
  const viewCounts = useMemo(() => {
    const m = new Map<string, number>();
    for (const v of allViews) {
      const k = v.kind as Kind;
      const rs = k === kind ? baseRows : scoped[k];
      const sc = k === kind ? schema : kindSchemas[k];
      if (rs && sc) m.set(v.id, filterRelated(rs, sc, v.q, k, relateGraph, placeIdx).rows.length);
    }
    return m;
  }, [allViews, kind, baseRows, schema, scoped, kindSchemas, relateGraph, placeIdx]);

  const onView = (v: SavedView) => {
    push({ kind: v.kind, q: v.q, sorts: v.sorts, view: v.id, open: '', tab: '' });
    setPrefs(null);
    setNotice(null);
    setAdding(null);
  };
  const onSaveAs = (name: string, everyone: boolean) => saveView(name, everyone ? 'organisation' : 'mine', kind, q, sorts, go);
  /** Keeps a view: in this browser, with the organisation, or with this design (d48); `land` opens it. */
  const saveView = (name: string, who: 'mine' | 'organisation' | 'design', viewKind: Kind, line: string, viewSorts: typeof sorts, land: (patch: Partial<ListState>) => void) => {
    const clean = name.trim() || 'My view';
    if (who !== 'mine') {
      void shared.share({ kind: viewKind, name: clean, q: line, sorts: viewSorts }, who === 'design').then((made) => {
        if (!made) return;
        land({ kind: viewKind, q: line, sorts: viewSorts, view: made.id });
        setNotice(who === 'design' ? `Shared “${made.name}” with everyone who can read this design, under ${kindLabelOf(viewKind)}.` : `Shared “${made.name}” with everyone in the organisation, under ${kindLabelOf(viewKind)}.`);
      });
      return;
    }
    const id = `m${Date.now().toString(36)}`;
    const next = addMine(mine, viewKind, name, line, viewSorts, id);
    setMine(next);
    saveMine(next);
    const made = next.find((v) => v.id === id) ?? next.find((v) => v.name === clean);
    land({ kind: viewKind, q: line, sorts: viewSorts, view: made?.id ?? id });
    setNotice(`Saved “${clean}” under ${kindLabelOf(viewKind)}.`);
  };
  const onUpdateView = () => {
    if (!currentView) return;
    const next = updateMine(mine, currentView.id, q, sorts);
    setMine(next);
    saveMine(next);
  };
  const savedViewActions: ViewActions = {
    remove: (v) => {
      if (v.who === 'Shared') {
        void shared.remove(v).then((ok) => {
          if (ok && ls.view === v.id) go({ view: '' });
        });
        return;
      }
      const next = removeMine(mine, v.id);
      setMine(next);
      saveMine(next);
      if (ls.view === v.id) go({ view: '' });
    },
    rename: (v, name) => {
      if (v.who === 'Shared') {
        void shared.rename(v, name).then((made) => {
          if (made && ls.view === v.id) go({ view: made.id });
        });
        return;
      }
      const next = renameMine(mine, v.id, name);
      setMine(next);
      saveMine(next);
    },
    // Sharing a view of mine moves it: it is the organisation's now, and not listed twice.
    share: canDraw
      ? (v) => {
          void shared.share({ kind: v.kind, name: v.name, q: v.q, sorts: v.sorts }).then((made) => {
            if (!made) return;
            const next = removeMine(mine, v.id);
            setMine(next);
            saveMine(next);
            if (ls.view === v.id) go({ view: made.id });
            setNotice(`Shared “${made.name}” with everyone in the organisation.`);
          });
        }
      : undefined,
  };

  useEffect(() => {
    if (!onPrintableChange) return undefined;
    if (doc == null || kind === 'networks' || kind === 'issues' || kind === 'tags' || kind === 'counts' || kind === 'unsorted' || kind === 'firmware' || kind === 'passwords' || kind === 'everywhere') {
      onPrintableChange(null);
      return undefined;
    }
    onPrintableChange({
      kindLabel,
      columns: columns.map((c) => ({ key: c.key, label: c.label, width: c.width })),
      rows,
      filterWords: q.trim() === '' ? [] : [q.trim()],
    });
    return () => onPrintableChange(null);
  }, [onPrintableChange, doc, kind, kindLabel, columns, rows, q]);

  const switchKind = (next: Kind) => {
    setStockFocus(undefined);
    push({ kind: next, q: '', sorts: [], view: '', open: '', tab: '' });
    setPrefs(null);
    setNotice(null);
    setAdding(null);
  };
  // What was chosen on a slip is sorted on Unsorted, so this place goes there as it arrives.
  const asked = placeRequest ?? null;
  useEffect(() => {
    if (asked !== null) switchKind('unsorted');
    // Once for each request.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asked]);

  const openPage = (row: InvRow) => {
    push({ open: row.key, tab: '' }, { lastOpened: row.key });
  };

  /** A name in Checks: open the page of the row that element is, in whichever list holds it. False when no list does. */
  const openElement = (id: string): boolean => {
    const hit = doc == null ? null : elementRow(doc, rowsByKind, id);
    if (hit == null) return false;
    setPrefs(null);
    setNotice(null);
    setAdding(null);
    push({ kind: hit.kind as Kind, q: '', sorts: [], view: '', open: hit.row.key, tab: '', find: '' }, { lastOpened: hit.row.key });
    return true;
  };

  /** One step back, as the browser's Back button does; the label says where it goes. */
  const closePage = () => {
    setAdding(null);
    if (openKey) stepBack();
  };

  const pageSelection = openRow?.selection ?? null;
  const selectedId = pageSelection?.id ?? null;
  useEffect(() => {
    onSelectedChange?.(selectedId);
  }, [onSelectedChange, selectedId]);

  const ctx = useMemo(() => ({ catalogue, actor: getSession()?.accountId, defs: fieldDefs }), [catalogue, fieldDefs]);

  const commitEdits = (edits: CellEdit[]): string | void => {
    if (!doc) return;
    const result = applyCellEdits(doc, kind, edits, ctx);
    if (result.refused.length > 0 && result.changed <= 0) return result.refused[0];
    if (result.doc !== doc) applyDocChange(result.doc);
    if (result.refused.length > 0) setNotice(`${result.refused.length} not changed: ${result.refused.slice(0, 3).join('; ')}`);
    else setNotice(null);
  };

  const onCommit = (row: InvRow, col: Column, value: string) => commitEdits([{ row, col, value }]);

  // A previewed bulk change is written as one undo step, and the notice carries an Undo for it.
  const [bulkUndo, setBulkUndo] = useState<{ id: string; notice: string } | null>(null);
  const [bulkProgress, setBulkProgress] = useState<{ done: number; total: number } | null>(null);
  const finishBulk = (r: ReturnType<typeof applyPlan>, title: string): string | void => {
    if (r.changed <= 0) return r.refused[0] ?? 'Nothing changed.';
    applyDocChange(r.doc);
    const text = `${title} on ${r.changed.toLocaleString('en-GB')} ${kindLabel.toLowerCase()}.${r.refused.length ? ` ${r.refused.length} not changed: ${r.refused.slice(0, 3).join('; ')}` : ''}`;
    setNotice(text);
    setBulkUndo(r.batchId ? { id: r.batchId, notice: text } : null);
  };
  const onBulkApply = (plan: BulkPlan): string | void | Promise<string | void> => {
    if (!doc || bulkProgress) return;
    // Only rows ticked now (and still listed) are written, whatever the preview held.
    const live = keepSelected(plan, new Set(checkedRows.map((r) => r.key)));
    if (live.edits.length === 0) return 'Nothing is ticked that this would change.';
    if (live.edits.length <= PROGRESS_FROM) return finishBulk(applyPlan(doc, kind, live, ctx), live.title);
    // A big change is written in steps with a progress line, and is still one undo step.
    const base = doc;
    setBulkProgress({ done: 0, total: live.edits.length });
    return (async () => {
      try {
        const r = await applyPlanChunked(base, kind, live, ctx, {
          onProgress: (done, total) => setBulkProgress({ done, total }),
          yieldToUi: nextPaint,
        });
        if (liveDoc.current !== base) return 'The design changed while this was being written. Nothing was applied; try again.';
        return finishBulk(r, live.title);
      } finally {
        setBulkProgress(null);
      }
    })();
  };
  const runBulkUndo = () => {
    if (!doc || !bulkUndo || !accountId) return;
    if (!bulkStillUndoable(doc, bulkUndo.id)) {
      setBulkUndo(null);
      setNotice('That change was already undone.');
      return;
    }
    try {
      applyDocChange(undoBatch(doc, bulkUndo.id, { actor: accountId, now: Date.now() }));
      setBulkUndo(null);
      setNotice('Undone.');
    } catch (e) {
      setNotice(e instanceof Error ? e.message : 'That could not be undone.');
    }
  };

  /** New racks and devices go to the premises Where names, else the first. */
  const addTo = placeIdx.premisesOfSite.get(where.site) ?? (view.premisesId === '' ? null : view.premisesId);
  const onAdd = (name: string): string | void => {
    if (!doc) return;
    try {
      const made = addThing(doc, kind, name, addTo, ctx);
      applyDocChange(made.doc);
      push({ open: made.row.key, tab: '' }, { lastOpened: made.row.key });
      setNotice(null);
    } catch (e) {
      return e instanceof Error ? e.message : 'That was refused.';
    }
  };

  const toggleChecked = (row: InvRow, shift: boolean) => {
    const next = new Set(checked);
    if (shift && lastChecked) {
      const a = rows.findIndex((r) => r.key === lastChecked);
      const b = rows.findIndex((r) => r.key === row.key);
      if (a >= 0 && b >= 0) {
        for (let i = Math.min(a, b); i <= Math.max(a, b); i += 1) next.add(rows[i]!.key);
        setChecked(next);
        return;
      }
    }
    if (next.has(row.key)) next.delete(row.key);
    else next.add(row.key);
    setLastChecked(row.key);
    setChecked(next);
  };

  const checkedRows = rows.filter((r) => checked.has(r.key));

  // ADR-0110: the write-off dialog, opened from a device's menu or its page.
  const [writingOff, setWritingOff] = useState<WriteOffTarget | null>(null);
  const onWriteOff = canDraw ? (chassisId: string, keep: boolean) => setWritingOff({ kind: 'device', chassisId, keep }) : undefined;

  const editorActions = {
    onEdit: canDraw ? handleEdit : undefined,
    onWriteOff,
    // A link inside a page is a history entry like any other, so the browser's Back works.
    onSelect: (s: Selection) => {
      const t = linkTarget(s);
      if (t) push({ kind: t.kind, q: '', sorts: [], view: '', open: t.open, tab: '' });
    },
    wifi,
    hostnames,
    dns,
    notesOf: notesActions.notesOf,
    onAddNote: canDraw ? notesActions.onAddNote : undefined,
    onRemoveNote: canDraw ? notesActions.onRemoveNote : undefined,
    tagsOf: tagsActions.tagsOf,
    allTags: tagsActions.allTags,
    onAddTag: canDraw ? tagsActions.onAddTag : undefined,
    onRemoveTag: canDraw ? tagsActions.onRemoveTag : undefined,
    onRenameTag: canDraw ? tagsActions.onRenameTag : undefined,
    fieldsOf: fieldsActions.fieldsOf,
    onSetField: canDraw ? fieldsActions.onSetField : undefined,
    onAddFieldDef: canDraw ? fieldsActions.onAddFieldDef : undefined,
    onRemoveFieldDef: canDraw ? fieldsActions.onRemoveFieldDef : undefined,
    previewSwap: (chassisId: string, m: { vendor: string; model: string }) => (doc ? previewSwapIn(doc, catalogue, chassisId, m) : null),
    guessModel: (chassisId: string) => (doc ? guessModel(doc, chassisId, catalogue) : null),
  };

  const actorOpts = ctx.actor ? { actor: ctx.actor } : undefined;
  // Corrections from the floor. Accepting is the ordinary edit, made by this person as one undoable
  // batch; the server is asked first, so two people accepting at once make the edit once.
  const correctionsApi: CorrectionsApi = {
    list: corrections.list,
    canDraw,
    redact,
    send: corrections.send,
    accept: async (c) => {
      if (!liveDoc.current) return { refused: 'No design is open.' };
      const gone = whyNotApplicable(liveDoc.current, c);
      if (gone) return { refused: gone };
      const decided = await corrections.decide(c, 'accept');
      if ('refused' in decided) return decided;
      // The server now says accepted. If the edit cannot be made or saved, say so there too, so the
      // correction is waiting again rather than recorded as done.
      const putBack = async (why: string): Promise<{ refused: string }> => {
        const back = await corrections.decide(decided, 'reopen');
        return {
          refused:
            'refused' in back
              ? `${why} It is still marked accepted and could not be put back in the waiting list (${back.refused}); make the change by hand.`
              : `${why} The correction is back in the waiting list.`,
        };
      };
      let next: typeof doc;
      try {
        const current = liveDoc.current;
        next = current ? applyCorrection(current, decided, actorOpts) : null;
      } catch (e) {
        return putBack(`The edit could not be made${e instanceof Error && e.message ? ` (${e.message})` : ''}.`);
      }
      if (!next) return putBack('No design is open.');
      const saved = await session.applyAndConfirm(next);
      if (saved && 'refused' in saved) return putBack('The edit could not be saved, so it is not in the design.');
    },
    dismiss: async (c) => {
      const decided = await corrections.decide(c, 'dismiss');
      if ('refused' in decided) return decided;
    },
  };
  const waitingCount = canDraw ? corrections.list.filter((c) => c.state === 'open').length : 0;
  const openWaiting = () => {
    setPrefs(null);
    setNotice(null);
    if (openKey) push({ open: '', tab: '' });
    setAdding('waiting');
  };
  const cableLabels = useMemo(() => new Map(view.cables.map((cb) => [cb.id, cb.label] as const)), [view]);

  // Verify (ADR-0094): start a count from the Where bar, a rack's page or a store's page; review counts here.
  const [verifyMsg, setVerifyMsg] = useState<string | null>(null);
  const verifyHere = verify && doc ? verifyScopeFromWhere(where, placeIdx) : null;
  const startVerify = (scope: CountScope) => {
    if (!verify) return;
    setVerifyMsg(null);
    void verify.begin(scope).then((refused) => setVerifyMsg(refused));
  };
  const openCount = (id: string) => push({ kind: 'counts', q: '', sorts: [], view: '', open: id, tab: '' });
  // Receive and Unsorted (ADR-0094 decision 10): kept beside Verify, and absent where Verify is.
  const receiving = useReceiving(doc, verifyHere?.scope ? { id: verifyHere.scope.id, label: verifyHere.words } : null);
  const openCountedItem = (nodeId: string) => {
    const hash = doc ? scanHash(doc, nodeId) : null;
    const st = hash ? parseHash(hash) : null;
    if (st) push({ kind: st.kind, q: '', sorts: [], view: '', open: st.open, tab: '' });
    else setVerifyMsg('That thing has no page of its own to open.');
  };

  const afterIpamWrite = (next: typeof doc, openNext?: string) => {
    if (!next) return;
    applyDocChange(next);
    setAdding(null);
    setNotice(null);
    if (openNext) push({ open: openNext, tab: '' }, { lastOpened: openNext });
  };
  const openModelPage = (model: string) => push({ kind: 'models', q: '', sorts: [], view: '', open: modelKey(model), tab: '' });
  const openDevicePage = (chassisId: string) => {
    const t = linkTarget({ kind: 'chassis', id: chassisId });
    if (t) push({ kind: t.kind, q: '', sorts: [], view: '', open: t.open, tab: '' });
  };
  const ipamPage = (() => {
    if (!doc) return null;
    if (adding === 'prefix') return <AddPrefixForm doc={doc} actor={actorOpts} onDone={(next, key) => afterIpamWrite(next, key)} onCancel={() => setAdding(null)} />;
    if (adding === 'waiting')
      return (
        <WaitingPage
          api={correctionsApi}
          cables={cableLabels}
          onOpenCable={(id) => {
            const t = linkTarget({ kind: 'cable', id });
            setAdding(null);
            if (t) push({ kind: t.kind, q: '', sorts: [], view: '', open: t.open, tab: '' });
          }}
        />
      );
    if (adding === 'upload' && firmware)
      return (
        <UploadForm
          api={firmware}
          onCancel={() => setAdding(null)}
          onDone={() => {
            setAdding(null);
            setNotice(null);
          }}
        />
      );
    if (firmware && kind === 'firmware' && openKey) return <ImagePage key={openKey} api={firmware} rowKey={openKey} onOpenModel={openModelPage} />;
    if (firmware && kind === 'models' && openKey && modelOfKey(openKey) !== null) {
      return <ModelPage key={openKey} api={firmware} model={modelOfKey(openKey)!} onOpenDevice={openDevicePage} />;
    }
    if (adding === 'vlan') return <AddVlanForm doc={doc} actor={actorOpts} onDone={(next) => afterIpamWrite(next)} onCancel={() => setAdding(null)} />;
    if (!openRow) return null;
    const prefix = kind === 'prefixes' ? ipam.prefixes.find((p) => p.key === openRow.key) : undefined;
    if (prefix) return <PrefixPage key={prefix.key} doc={doc} row={prefix} actor={actorOpts} canDraw={canDraw} applyDocChange={applyDocChange} />;
    const vlan = kind === 'vlans' ? ipam.vlans.find((v) => v.key === openRow.key) : undefined;
    if (vlan) return <VlanPage key={vlan.key} doc={doc} row={vlan} actor={actorOpts} canDraw={canDraw} applyDocChange={applyDocChange} />;
    return null;
  })();

  const customPaste: CustomPaste | undefined =
    kind === 'prefixes' || kind === 'vlans'
      ? {
          hint:
            kind === 'prefixes'
              ? 'Rows of Prefix, Address, Device and Interface, tab-separated or CSV, with or without a header row. Each row is one address put on one device interface. Pasted text passes the redaction gate.'
              : 'Rows of VLAN number, Name and Device, tab-separated or CSV, with or without a header row. Each row puts a VLAN on a device. Pasted text passes the redaction gate.',
          summarise: (table) => {
            const header = table[0]?.every((c) => c.trim() === '' || !/^\d/.test(c.trim())) ?? false;
            const n = table.length - (header ? 1 : 0);
            return `${n} ${n === 1 ? 'row' : 'rows'} to try.`;
          },
          onApply: (clean) => {
            if (!doc) return;
            const r = kind === 'prefixes' ? pastePrefixRows(doc, clean, actorOpts) : pasteVlanRows(doc, clean, actorOpts);
            if (r.done > 0) applyDocChange(r.doc);
            setPasteText(null);
            setNotice(`Pasted: ${r.done} added${r.refused.length ? `, ${r.refused.length} not added: ${r.refused.slice(0, 3).join('; ')}` : '.'}`);
          },
        }
      : undefined;

  const palette = useMemo(() => paletteFromCatalogue(catalogue), [catalogue]);

  // Sign-off r58: a device's menu here is the canvas's own list. What only the canvas can do (open it,
  // trace, plan) goes there and runs; the rest happens here.
  const onCanvas = (then: string) => (id: string) => onShowOnRack({ kind: 'chassis', id }, then);
  const openDevicePageOf = (sel: Selection) => {
    const row = (rowsByKind.devices ?? []).find((r) => r.selection?.kind === sel.kind && r.selection.id === sel.id);
    if (row == null) return false;
    if (kind !== 'devices') push({ kind: 'devices', q: '', sorts: [], view: '', open: row.key, tab: '' }, { lastOpened: row.key });
    else openPage(row);
    return true;
  };
  const deviceActions: MenuActions = {
    onSelect: (sel) => void (sel != null && openDevicePageOf(sel)),
    onOpen: onCanvas(DEVICE_WORDS.open),
    onOpenInside: onCanvas(DEVICE_WORDS.openInside),
    onTraceFrom: onCanvas(DEVICE_WORDS.trace),
    onItsDown: canDraw ? onCanvas(DEVICE_WORDS.itsDown) : undefined,
    onPlanChange: canDraw ? onCanvas(DEVICE_WORDS.planChange) : undefined,
    onPlanFirmware: canDraw && firmware ? onCanvas(DEVICE_WORDS.planFirmware) : undefined,
    onFitCard: canDraw ? onCanvas(DEVICE_WORDS.fitCard) : undefined,
    onSuggestCables: canDraw ? (id) => id != null && onCanvas(DEVICE_WORDS.suggestCables)(id) : undefined,
    onDuplicateDevice: canDraw
      ? (id) => {
          const result = handleEdit(duplicateDeviceChange(id));
          if (result != null && 'refused' in result) setNotice(result.refused);
        }
      : undefined,
    onRemoveDevice: canDraw ? (id) => void handleEdit(removeDeviceChange(id)) : undefined,
    onTakeOut: canDraw ? (id) => void handleEdit(takeOutChange(id)) : undefined,
    onWriteOff,
    ...deviceMenuActions({
      doc: doc ?? null,
      view,
      designId: session.designId ?? null,
      canDraw,
      termixUrl: termix.url,
      showInPanel: (id, event) => {
        if (openDevicePageOf({ kind: 'chassis', id })) askPanel(event, id);
      },
      done: setNotice,
      failed: setNotice,
      printLabels: (items) => setLabels({ items }),
    }),
  };
  const deviceMenuOf = (sel: Selection | null): readonly MenuItem[] | undefined => {
    if (sel == null || (sel.kind !== 'chassis' && sel.kind !== 'occupant' && sel.kind !== 'fixture')) return undefined;
    return deviceMenuItems(sel.id, deviceActions, { on: sel.kind === 'chassis' ? undefined : sel.kind, free: view.free.some((f) => f.id === sel.id) });
  };
  const showPage = doc != null && kind !== 'networks' && pageSelection != null && EditorFor(pageSelection, view, {}, palette) != null;

  const page =
    showPage && pageSelection ? (
      <ItemPage
        key={openKey ?? ''}
        doc={doc}
        view={view}
        selection={pageSelection}
        ownerId={openRow?.ownerId ?? null}
        title={openRow?.title ?? ''}
        actions={editorActions}
        palette={palette}
        accountId={accountId}
        designId={session.designId ?? undefined}
        idx={placeIdx}
        onSetWhere={(w) => go({ where: w })}
        onShowOnCanvas={() => onShowOnRack(pageSelection)}
        deviceMenu={(sel) => (sel.kind === 'chassis' ? deviceMenuItems(sel.id, deviceActions, { free: view.free.some((f) => f.id === sel.id), inPanel: true }) : undefined)}
        tab={ls.tab}
        onTab={(t) => go({ tab: t })}
        corrections={correctionsApi}
        onVerify={verify && pageSelection.kind === 'rack' ? () => startVerify({ kind: 'rack', id: pageSelection.id }) : undefined}
        verifyMessage={verifyMsg}
        onApply={canDraw ? applyDocChange : undefined}
        actor={ctx.actor ?? undefined}
      />
    ) : null;

  const refusal =
    saveRefusal != null ? (
      <div className="inventory-place__refusal">
        {saveRefusal}
        <button type="button" className="inventory-place__refusal-reload" onClick={reloadDesign}>
          Reload
        </button>
      </div>
    ) : null;

  // r31-bar A: Inventory and Sheet are this place's two faces; Diagram and Canvas open the drawing in that look.
  const mainView: ShellProps['mainView'] = {
    value: sheet ? 'sheet' : 'inventory',
    onChange: (next) => {
      if (next === 'inventory' || next === 'sheet') {
        const on = next === 'sheet';
        saveSheet(on);
        setSheet(on);
        if (on && !SHEET_KINDS.has(kind)) switchKind('devices');
        return;
      }
      saveLook(accountId, session.designId, next === 'diagram' ? 'diagram' : 'rack');
      shellProps.onPlaceChange('racks');
    },
  };
  usePaletteActions('views', () => viewActions(mainView));

  // r116: the same bar as the canvas. Doing here acts on the device whose page is open and hands it to the canvas, the
  // way this place's device menu does (r58); the Sample chip is the design's, not the canvas's.
  const pageChassis = pageSelection?.kind === 'chassis' ? pageSelection.id : null;
  const needsDevice = pageChassis == null ? 'open a device first' : undefined;
  const doing: NonNullable<ShellProps['doing']> = [
    { id: 'plan', label: DEVICE_WORDS.planChange, onSelect: canDraw && pageChassis != null ? () => onCanvas(DEVICE_WORDS.planChange)(pageChassis) : undefined, hint: canDraw ? needsDevice : 'needs Draw' },
    { id: 'down', label: DEVICE_WORDS.itsDown, onSelect: canDraw && pageChassis != null ? () => onCanvas(DEVICE_WORDS.itsDown)(pageChassis) : undefined, hint: canDraw ? needsDevice : 'needs Draw' },
    { id: 'trace', label: DEVICE_WORDS.trace, onSelect: pageChassis != null ? () => onCanvas(DEVICE_WORDS.trace)(pageChassis) : undefined, hint: needsDevice },
  ];
  const isSample = session.designId != null && sampleOfDesign(accountId, session.designId) != null;
  const resetSample = async () => {
    if (loadFirstSave == null || accountId == null || doc == null) return;
    const first = await loadFirstSave();
    applyDocChange(restoreTo(doc, first, 'Started the sample again', { actor: accountId, now: Date.now() }));
  };
  // Back is the tool row's, first in it, only while there is a page to go back from.
  const framed = Boolean(adding || (openKey && (ipamPage || page || (kind === 'addresses' && openRow) || kind === 'counts')));
  const backWord = adding || backLabel === undefined || backLabel === '' ? kindLabel : backLabel;
  // ADR-0091 as built: Checks is a tab on the edge here too, first, as on the canvas.
  const checksTab: SideTab = {
    id: 'checks',
    label: 'Checks',
    count: checks.result != null ? totalCount(checks.result) : 0,
    open: checks.open,
    onOpen: () => checks.setOpen(true),
    onClose: () => checks.setOpen(false),
  };
  const sideTabs: readonly SideTab[] | undefined = doc == null ? shellProps.sideTabs : [checksTab, ...(shellProps.sideTabs ?? [])];

  return (
    <SelectThing.Provider value={openElement}>
    <SelectThingHint.Provider value="Open its page">
    <Shell
      {...shellProps}
      path={withStartAgain(shellProps.path, doc != null && isSample && canDraw && loadFirstSave != null ? resetSample : undefined)}
      sideTabs={sideTabs}
      lens={lens}
      editor={null}
      viewOnly={!canDraw}
      mainView={mainView}
      designExtra={doc != null && isSample ? <SampleChip canStartAgain={canDraw && loadFirstSave != null} /> : undefined}
      doing={doc != null ? doing : undefined}
    >
      {labels ? <LabelsPreview items={labels.items} note={labels.note} cables={labels.cables} brotherRows={labels.brotherRows} onClose={() => setLabels(null)} /> : null}
      {writingOff != null && doc != null ? (
        <WriteOffDialog doc={doc} target={writingOff} actor={actorOpts} onApply={applyDocChange} onClose={() => setWritingOff(null)} />
      ) : null}
      {receiving.open && verify ? <ReceiveSheet store={unsorted} place={receiving.place} order={receiving.order} onClose={receiving.close} /> : null}
      {doc == null ? (
        <div className="inventory-place__loading">{loadError ?? <SkeletonRows label="Opening the design…" rows={9} />}</div>
      ) : (
        <PasteGateBoundary redact={redact}>
        <div className={(sheet ? 'inventory-place inventory-place--sheet' : 'inventory-place') + (phone && framed ? ' inventory-place--page' : '')}>
          {/* r116: this view's tool row: Back (only from a page), Find, and the lens beside it. */}
          <ToolRow
            back={framed ? { word: backWord, onBack: closePage } : undefined}
            find={sheet ? undefined : <FindBox index={searchIndex} arm={() => setFindArmed(true)} value={ls.find} onValue={(v) => go({ find: v })} where={where} onOpen={openHit} onClearWhere={() => go({ where: NO_WHERE })} slot={findSlot} />}
            lens={lens}
            onLensChange={shellProps.onLensChange}
          />
          {sheet ? null : (
          <>
          <WhereBar
            where={where}
            options={whereOpts}
            onChange={(w) => go({ where: w })}
            verify={
              verify && verifyHere
                ? {
                    words: verifyHere.scope ? verifyHere.words : '',
                    why: verifyHere.scope ? undefined : verifyHere.why,
                    onStart: () => verifyHere.scope && startVerify(verifyHere.scope),
                    message: verifyMsg,
                  }
                : undefined
            }
          />
          <div className="inv-find-slot" ref={setFindSlot} />
          </>
          )}
          <div className="inventory-place__body">
          {sheet ? null : (
          <SideList
            kind={kind}
            viewId={currentView?.id ?? ''}
            counts={counts}
            views={allViews}
            viewCounts={viewCounts}
            onList={!openKey && !adding}
            onKind={switchKind}
            onView={onView}
            viewActions={savedViewActions}
            waiting={canDraw ? { count: waitingCount, onOpen: openWaiting } : undefined}
          />
          )}

          {kind === 'counts' ? (
            <div className="inventory-place__main">
              {!verify || !session.designId ? (
                <p className="inventory-place__muted">Counts are kept with a saved design.</p>
              ) : openKey ? (
                <CountPage
                  api={verify}
                  doc={doc}
                  getDoc={() => liveDoc.current}
                  ctx={{ origin: window.location.origin, designId: session.designId }}
                  countId={openKey}
                  actor={ctx.actor ?? undefined}
                  apply={(next) => session.applyAndConfirm(next)}
                  onOpenItem={openCountedItem}
                  onBack={stepBack}
                />
              ) : (
                <CountsList api={verify} doc={doc} onOpen={openCount} />
              )}
            </div>
          ) : kind === 'unsorted' ? (
            <div className="inventory-place__main">
              {!verify || !session.designId ? (
                <p className="inventory-place__muted">Unsorted is kept with a saved design.</p>
              ) : (
                <UnsortedPage
                  store={unsorted}
                  offers={offers}
                  request={placeRequest}
                  onRequestDone={onPlaceRequestDone}
                  onOpenPurchase={onOpenPurchase}
                  catalogue={catalogue}
                  doc={doc}
                  getDoc={() => session.currentDoc?.() ?? liveDoc.current}
                  canDraw={canDraw}
                  accountId={accountId ?? ''}
                  actor={ctx.actor ?? undefined}
                  organisationId={organisationId}
                  designId={session.designId}
                  premisesId={addTo}
                  apply={(next, onRefused) => session.applyAndConfirm(next, onRefused)}
                  onReceive={receiving.start}
                  receiveInto={receiving.place?.label ?? null}
                />
              )}
            </div>
          ) : kind === 'networks' ? (
            <div className="inventory-place__main inventory-place__main--flush">
              <NetworksPanel doc={doc} derived={networksDerived} view={view} applyDocChange={applyDocChange} canDraw={canDraw} organisationId={organisationId} />
            </div>
          ) : kind === 'tags' ? (
            <div className="inventory-place__main">
              <TagsPanel doc={doc} canDraw={canDraw} applyDocChange={applyDocChange} organisationId={organisationId} />
            </div>
          ) : kind === 'issues' ? (
            <div className="inventory-place__main">
              <IssuesList doc={doc} onShowOnCanvas={onShowIssue} initialOpen={openKey != null && isNodeOfKind(openKey, 'Issue') ? openKey : null} work={(id) => <WorkFields id={id} />} />
            </div>
          ) : kind === 'parts' && doc && openKey && isStoreId(openKey) ? (
            // A scanned bin label opens here (ADR-0075).
            <div className="inventory-place__main">
              {storeById(doc, openKey) ? (
                <>
                  {session.designId ? (
                    <button
                      type="button"
                      className="btn-quiet"
                      onClick={() => {
                        const store = storeById(doc, openKey);
                        if (store) setLabels({ items: [storeLabel(store, window.location.origin, session.designId ?? '')] });
                      }}
                    >
                      Print bin label
                    </button>
                  ) : null}
                  {verify ? (
                    <button type="button" className="btn-quiet" onClick={() => startVerify({ kind: 'store', id: openKey })}>
                      Verify this store
                    </button>
                  ) : null}
                  {verifyMsg ? (
                    <p className="inv-corr__refused" role="alert">
                      {verifyMsg}
                    </p>
                  ) : null}
                  <StoreBinPage doc={doc} storeId={openKey} canDraw={canDraw} onChange={applyDocChange} onBack={stepBack} fieldDefs={fieldDefs} verified={verifiedAt} />
                </>
              ) : (
                <p className="inventory-place__muted">That store is no longer in this design.</p>
              )}
            </div>
          ) : kind === 'parts' && onHand && doc && !openKey ? (
            <div className="inventory-place__main">
              <PartsSwitch onHand={onHand} onChange={setOnHand} />
              <ReceiveOrder.Provider value={verify ? receiving.startOrder : null}>
                <StockPanel doc={doc} canDraw={canDraw} applyDocChange={applyDocChange} redact={redact} fieldDefs={fieldDefs} createField={createField} verified={verifiedAt} onOpenStore={(id) => push({ open: id, tab: '' })} focus={stockFocus} designId={session.designId ?? undefined} />
              </ReceiveOrder.Provider>
            </div>
          ) : kind === 'everywhere' ? (
            <div className="inventory-place__main">
              <EverywherePanel organisationId={organisationId} currentDesign={session.designId ?? null} />
            </div>
          ) : kind === 'passwords' ? (
            <div className="inventory-place__main">
              {vaultPlace ? (
                <PasswordsPage organisation={vaultPlace.organisation} organisationName={vaultPlace.organisationName} mode="mine" />
              ) : (
                <p className="inventory-place__muted">Passwords are kept with a saved design.</p>
              )}
            </div>
          ) : kind === 'firmware' && !adding && !openKey ? (
            <div className="inventory-place__main">
              {firmware ? (
                <FirmwareList
                  api={firmware}
                  onOpenImage={(key) => push({ open: key, tab: '' })}
                  onOpenModel={openModelPage}
                  onOpenDevices={(query) => push({ kind: 'devices', q: query, sorts: [], view: '', open: '', tab: '' })}
                  onUpload={() => setAdding('upload')}
                />
              ) : (
                <p className="inventory-place__muted">{FIRMWARE_OFF_WORDS}</p>
              )}
            </div>
          ) : adding || (openKey && (ipamPage || page || (kind === 'addresses' && openRow))) ? (
            <div className="inv-pageframe">
              {refusal}
              {adding ? (
                <div className="inv-pageframe__bar">
                  <span className="inv-pageframe__crumb">{adding === 'prefix' ? 'New prefix' : adding === 'vlan' ? 'New VLAN' : adding === 'upload' ? 'Upload image' : 'Corrections waiting'}</span>
                </div>
              ) : null}
              <div className="inv-pageframe__body">{kind === 'addresses' ? <AddressNote row={openRow} onOpenDevice={() => switchKind('devices')} /> : (ipamPage ?? page)}</div>
            </div>
          ) : fullFilter != null && doc ? (
            <div className="inventory-place__main inv-full">
              <FullFilter
                initial={fullFilter}
                graph={relateGraph()}
                idx={placeIdx}
                schema={kindSchemas.devices!}
                allowed={new Set((scoped.devices ?? []).map((r) => r.key))}
                canShareDesign={canDraw && !!session.designId}
                onClose={(line) => {
                  setFullFilter(null);
                  if (kind === 'devices') go({ q: line });
                  else push({ kind: 'devices', q: line, sorts: [], view: '', open: '', tab: '' });
                }}
                onOpen={(key) => {
                  setFullFilter(null);
                  push({ kind: 'devices', q: '', sorts: [], view: '', open: key, tab: '' });
                }}
                onShowOnCanvas={(lit) => onShowFilter?.(lit)}
                onSave={(name, toDesign, line) => {
                  setFullFilter(null);
                  saveView(name, toDesign ? 'design' : 'mine', 'devices', line, [], (patch) => push({ ...patch, open: '', tab: '' }));
                }}
              />
            </div>
          ) : (
            <div className="inv-list">
              {refusal}
              {kind === 'parts' ? <PartsSwitch onHand={onHand} onChange={setOnHand} /> : null}
              {doc && (kind === 'devices' || kind === 'parts') ? <WarrantyCopyOffer doc={doc} defs={fieldDefs} canDraw={canDraw} apply={applyDocChange} actor={actorOpts} /> : null}
              <ListHead
                title={currentView ? `${kindLabel} › ${currentView.name}` : kindLabel}
                shown={rows.length}
                total={baseRows.length}
                edited={!!currentView && (currentView.q !== q || JSON.stringify(currentView.sorts) !== JSON.stringify(sorts))}
                canUpdate={currentView?.who === 'Mine'}
                hasQuery={q.trim() !== ''}
                onUpdate={onUpdateView}
                onSaveAs={onSaveAs}
                canShare={canDraw && organisationId !== ''}
              />
              <ListToolbar
                kindLabel={kindLabel}
                columnsAll={columnsAll}
                columns={columns}
                onColumns={(keys) => {
                  setPrefs(keys);
                  saveColumnPrefs(kind, keys);
                }}
                canAdd={canDraw && CAN_ADD.has(kind)}
                addAction={
                  canDraw && (kind === 'prefixes' || kind === 'vlans')
                    ? { label: kind === 'prefixes' ? '+ Add a prefix' : '+ Add a VLAN', onClick: () => setAdding(kind === 'prefixes' ? 'prefix' : 'vlan') }
                    : undefined
                }
                addHint={kind === 'cables' ? 'Draw cables on the canvas.' : kind === 'ports' ? 'Ports come with a device.' : kind === 'addresses' ? 'Addresses are read from your devices.' : ''}
                onAdd={onAdd}
                kindFilter={roleFilter}
                onImport={canDraw && kind === 'devices' ? () => { importBase.current = liveDoc.current; setImporting(true); } : undefined}
                onPaste={canDraw && (kind === 'devices' || kind === 'racks' || kind === 'cables' || kind === 'ports' || kind === 'prefixes' || kind === 'vlans') ? () => setPasteText('') : undefined}
                checkedRows={checkedRows}
                bulkColumns={columnsAll.filter((c) => c.editable)}
                onBulkApply={canDraw ? onBulkApply : undefined}
                bulkCheck={(plan) => (doc ? dryRun(doc, kind, plan, ctx) : null)}
                matching={rows.length}
                onSelectAllMatching={() => setChecked(new Set(rows.map((r) => r.key)))}
                onClearChecked={() => setChecked(new Set())}
                notice={notice}
                progress={bulkProgress}
                undo={bulkUndo && bulkUndo.notice === notice && bulkStillUndoable(doc, bulkUndo.id) ? { run: runBulkUndo } : null}
                filter={{ shown: filterShown || q !== '', onToggle: () => setFilterShown(!filterShown), onFullScreen: RELATED_KINDS.has(kind) ? () => setFullFilter(kind === 'devices' ? q : relationOnly(q)) : undefined }}
                onPrintLabels={
                  isLabelListKind(kind) && session.designId
                    ? () =>
                        setLabels({
                          items: labelItems(kind, checkedRows, window.location.origin, session.designId ?? ''),
                          note: kind === 'cables' ? 'Two labels per cable, one for each end.' : undefined,
                          cables: kind === 'cables',
                          brotherRows: kind === 'cables' ? brotherCableRows(checkedRows, window.location.origin, session.designId ?? '') : undefined,
                        })
                    : undefined
                }
                termix={
                  kind === 'devices' ? (
                    <TermixSend
                      devices={checkedRows.map((r) => ({ name: r.cells.name ?? '', address: r.cells.mgmt ?? '', reference: termixReference(r.key) }))}
                      design={shellProps.path[shellProps.path.length - 1]?.label ?? ''}
                      onSent={presence.refresh}
                      onRefresh={columns.some((c) => c.key === 'termix') ? presence.refresh : undefined}
                    />
                  ) : undefined
                }
              />
              {filterShown || q !== '' ? (
                <FilterLine q={q} onQ={(next) => go({ q: next })} schema={schema} rows={baseRows} parsed={filtered.parsed} kindLabel={kindLabel} autoFocus={filterShown && q === ''} />
              ) : null}
              <div
                className="inv-list__grid"
                onPaste={(e) => {
                  const target = e.target as HTMLElement;
                  if (!canDraw || target.tagName === 'INPUT' || target.tagName === 'SELECT') return;
                  const text = e.clipboardData.getData('text/plain');
                  if (/[\t\n]/.test(text)) {
                    e.preventDefault();
                    setPasteText(text);
                  }
                }}
              >
                <DataTable
                  key={`${kind}:${moves}`}
                  aiMarked={aiTargets}
                  columns={shownColumns}
                  rows={rows}
                  openKey={lastOpened}
                  checked={checked}
                  sorts={sorts}
                  canEdit={canDraw}
                  onCommit={onCommit}
                  onFilterTag={(tag) => go({ q: joinUnits([...units(q), `tags:${quoteValue(tag)}`]) })}
                  onOpen={(row) => {
                    // A doc or a plan opens where it lives (#375); the list keeps its place and marks the row.
                    if (workKinds.open(kind, row)) {
                      rememberList({ lastOpened: row.key });
                      setLastOpened(row.key);
                    } else openPage(row);
                  }}
                  rowMenu={(row) => deviceMenuOf(row.selection) ?? []}
                  sheet={sheet}
                  onToggleChecked={toggleChecked}
                  onToggleAll={(all) => setChecked(all ? new Set(rows.map((r) => r.key)) : new Set())}
                  onSort={(key, additive) => go({ sorts: nextSorts(sorts, key, additive) })}
                  columnMenu={(col, close) => (
                    <ColumnMenu
                      col={col}
                      kind={kind}
                      schema={schema}
                      rows={baseRows}
                      q={q}
                      onQ={(next) => go({ q: next })}
                      sorts={sorts}
                      onSort={(dir, additive) => go({ sorts: setSort(sorts, col.key, dir, additive) })}
                      onClose={close}
                    />
                  )}
                  emptyText={baseRows.length === 0 ? `No ${kindNoun(kind)} yet.` : 'Nothing matches the filters.'}
                  empty={
                    baseRows.length === 0 ? (
                      <EmptyState
                        title={`No ${kindNoun(kind)} yet.`}
                        compact
                        action={
                          canDraw && (kind === 'prefixes' || kind === 'vlans')
                            ? { label: kind === 'prefixes' ? 'Add a prefix' : 'Add a VLAN', onClick: () => setAdding(kind === 'prefixes' ? 'prefix' : 'vlan') }
                            : canDraw && kind === 'devices'
                              ? { label: 'Import devices', onClick: () => { importBase.current = liveDoc.current; setImporting(true); } }
                              : undefined
                        }
                      >
                        {!canDraw && (kind === 'devices' || kind === 'racks' || kind === 'prefixes' || kind === 'vlans')
                          ? 'None are recorded in this design yet.'
                          : kind === 'devices'
                          ? 'Press + above to name one, or import a list.'
                          : kind === 'racks'
                            ? 'Press + above to name a rack.'
                            : kind === 'cables'
                              ? 'Draw cables on the canvas and they are listed here.'
                              : kind === 'ports'
                                ? 'Ports come with a device.'
                                : kind === 'addresses'
                                  ? 'Addresses are read from your devices.'
                                  : kind === 'parts'
                                    ? "Right-click a device and choose Fit a card, set an optic in a port's panel, or paste the device's show inventory onto the canvas."
                                    : 'Add one with the button above.'}
                      </EmptyState>
                    ) : (
                      <EmptyState title="Nothing matches the filters." compact action={{ label: 'Clear filters', onClick: () => go({ q: '' }) }}>
                        Loosen the search, or clear it to see every row.
                      </EmptyState>
                    )
                  }
                  initialScrollTop={scrollTop.current}
                  onScrollTop={(top) => {
                    scrollTop.current = top;
                    if (scrollSave.current !== null) window.clearTimeout(scrollSave.current);
                    scrollSave.current = window.setTimeout(() => rememberList(), 200);
                  }}
                />
              </div>
              <ListFoot kind={kind} rows={rows} total={baseRows.length} checkedRows={checkedRows} />
            </div>
          )}
          </div>
          {sheet ? (
            <nav className="inv-sheet-tabs" aria-label="Sheets">
              {KINDS.filter((k) => SHEET_KINDS.has(k.key)).map((k) => (
                <button key={k.key} type="button" className="inv-sheet-tab" aria-current={k.key === kind ? 'page' : undefined} data-testid={`sheet-tab-${k.key}`} onClick={() => switchKind(k.key)}>
                  {k.label}
                  {counts[k.key] != null ? <span className="inv-sheet-tab__n">{counts[k.key]}</span> : null}
                </button>
              ))}
            </nav>
          ) : null}
          {importing && doc ? (
            <ImportDialog
              doc={doc}
              catalogue={catalogue}
              fieldDefs={fieldDefs}
              createField={createField}
              redact={redact}
              actor={accountId ?? undefined}
              canDraw={canDraw}
              onCancel={() => setImporting(false)}
              onApply={(next, summary) => {
                setImporting(false);
                if (liveDoc.current !== importBase.current) {
                  setNotice('The design changed while you were importing. Nothing was applied; try again.');
                  return;
                }
                applyDocChange(next);
                setNotice(`Imported ${summary.fileName}: ${summary.created} new, ${summary.filled} filled in. One undo step.`);
              }}
            />
          ) : null}
          {pasteText !== null ? (
            <PasteDialog
              custom={customPaste}
              initialText={pasteText}
              kindLabel={kindLabel}
              columns={columnsAll.filter((c) => c.editable)}
              rows={baseRows}
              canAdd={CAN_ADD.has(kind)}
              redact={redact}
              onCancel={() => setPasteText(null)}
              onApply={(plan) => {
                let working = doc;
                const refused: string[] = [];
                const edits: CellEdit[] = [];
                for (const add of plan.adds) {
                  try {
                    const made = addThing(working, kind, add.name, addTo, ctx);
                    working = made.doc;
                    for (const e of add.edits) edits.push({ row: made.row, col: e.col, value: e.value });
                  } catch (e) {
                    refused.push(`${add.name}: ${e instanceof Error ? e.message : 'refused'}`);
                  }
                }
                for (const u of plan.updates) for (const e of u.edits) edits.push({ row: u.row, col: e.col, value: e.value });
                const result = applyCellEdits(working, kind, edits, ctx);
                refused.push(...result.refused);
                applyDocChange(result.doc);
                setPasteText(null);
                setNotice(
                  `Pasted: ${plan.adds.length} added, ${plan.updates.length} updated${refused.length ? `, ${refused.length} not changed: ${refused.slice(0, 3).join('; ')}` : ''}.`,
                );
              }}
            />
          ) : null}
          {/* Show needs the canvas: here a name opens the item's page instead. */}
          <ChecksSurface controller={checks} canShow={false} />
        </div>
        </PasteGateBoundary>
      )}
    </Shell>
    </SelectThingHint.Provider>
    </SelectThing.Provider>
  );
}

/** Parts: what is fitted in the devices, or what is on hand and not fitted (ADR-0076). */
function PartsSwitch({ onHand, onChange }: { onHand: boolean; onChange: (onHand: boolean) => void }) {
  return (
    <div className="parts-switch" role="group" aria-label="Which parts" data-testid="parts-switch">
      <button type="button" className="parts-switch__btn" aria-pressed={!onHand} onClick={() => onChange(false)}>
        Fitted
      </button>
      <button type="button" className="parts-switch__btn" aria-pressed={onHand} onClick={() => onChange(true)}>
        On hand
      </button>
    </div>
  );
}

function AddressNote({ row, onOpenDevice }: { row: InvRow | null; onOpenDevice: () => void }) {
  if (!row) return null;
  return (
    <aside className="shell-editor inv-page" aria-label="Address">
      <div className="inv-page__head">
        <span className="inv-page__title">{row.title}</span>
      </div>
      <div className="inv-page__body">
        <p className="inv-page__muted">
          On {row.cells.device} · {row.cells.interface} in {row.cells.subnet}.
        </p>
        <button type="button" onClick={onOpenDevice}>
          Go to Devices
        </button>
      </div>
    </aside>
  );
}

/** "switch" -> "Switches", "access_point" -> "Access points". */
function roleWord(role: string): string {
  const words = role.replace(/_/g, ' ');
  const plural = /(s|sh|ch|x)$/.test(words) ? `${words}es` : `${words}s`;
  return plural.charAt(0).toUpperCase() + plural.slice(1);
}

/** A line from another list carried into the full filter: its relations and grouping, without that list's own terms. */
function relationOnly(q: string): string {
  const f = readFilter(q);
  return writeFilter({ ...f, steps: f.steps.filter((s) => s.type === 'relation') });
}
