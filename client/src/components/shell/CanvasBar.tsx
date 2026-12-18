// r31-bar A and r116: the drawing's own controls sit on the drawing, top left, not in the bar. Back (when there is
// somewhere to go back to), Select and Pan (drawn by the canvas), the lens, Layers, Look and Views share one tool
// row; the camera (zoom out, the stop, zoom in, fit) is a pill at the bottom (`BottomPill`). Undo and Redo are the bar's.

import type { ReactNode } from 'react';

import { DIAGRAM_STYLES, DIAGRAM_STYLE_LABEL } from '../drawing/diagramStyle';
import { CABLE_COLOURS, CABLE_COLOUR_LABEL, CABLE_STYLES, CABLE_STYLE_HINT, CABLE_STYLE_LABEL } from '../drawing/cableStyle';
import { LAYERS } from '../drawing/layers';
import { hint } from './hints';
import { LENS_HINT, LENS_HINT_INVENTORY, LENS_OFF_SHORT, LENS_OFF_WHY, TOOL_HINT, ZOOM_HINT } from './hintWords';
import { LENSES, LENSES_IN, LENS_LABEL, type Lens } from './lens';
import { Popover, PopoverRow, usePopoverClose } from './Popover';
import { usePhone } from '../phone/usePhone';
import { useWindowWidth } from './Dock';
import { shortcutText } from './shortcuts';
import type { Place, ShellProps } from './types';
import { useShownZoom } from './liveZoom';

export interface LensGroupProps {
  place: Place;
  lens: Lens;
  onLensChange: (lens: Lens) => void;
  cablesGroupsPopover?: ReactNode;
  cablesGroupsSummary?: string | null;
}

/** UI review r1 (ui-r1-editor-lens): the five lenses as one row of buttons, the same on every view; one that changes
 * nothing here is greyed and says why on hover. The lit Cables lens opens its list of groups. On a phone the row
 * folds into one picker named for the lit lens. */
export function LensGroup({ place, lens, onLensChange, cablesGroupsPopover, cablesGroupsSummary }: LensGroupProps) {
  const phone = usePhone();
  const words = place === 'inventory' ? LENS_HINT_INVENTORY : LENS_HINT;
  const offWhy = (candidate: Lens): string | null => (LENSES_IN[place].includes(candidate) ? null : (LENS_OFF_WHY[place][candidate] ?? 'Changes nothing in this view.'));
  if (phone) {
    // Find comes first on a phone (inventory.css), so the picker sits at the row's right and opens leftward.
    return (
      <Popover
        align="right"
        renderTrigger={({ open, triggerProps, triggerRef }) => (
          <button
            type="button"
            className={open ? 'shell-lens shell-bar__fold shell-lens-pick shell-lens--on' : 'shell-lens shell-bar__fold shell-lens-pick'}
            data-testid="lens-picker"
            aria-label={`Lens: ${LENS_LABEL[lens]}`}
            ref={(el) => {
              triggerRef.current = el;
            }}
            {...triggerProps}
          >
            {LENS_LABEL[lens]} ▾
          </button>
        )}
      >
        {LENSES.map((candidate) => {
          const why = offWhy(candidate);
          return (
            <PopoverRow key={candidate} current={candidate === lens} disabled={why != null} hint={why != null ? (LENS_OFF_SHORT[place][candidate] ?? why) : undefined} onSelect={() => onLensChange(candidate)} testId={`lens-${candidate}`}>
              {LENS_LABEL[candidate]}
            </PopoverRow>
          );
        })}
      </Popover>
    );
  }
  return (
    <div className="shell-bar__lenses" role="group" aria-label="Lens">
      {LENSES.map((candidate) => {
        const why = offWhy(candidate);
        if (why != null) {
          // Greyed, not disabled: a disabled button gets no hover, and the hover is where it says why.
          return (
            <button
              key={candidate}
              type="button"
              aria-pressed={false}
              aria-disabled="true"
              className="shell-lens shell-lens--off"
              data-testid={`lens-${candidate}`}
              {...hint(LENS_LABEL[candidate], why)}
              onClick={() => {}}
            >
              {LENS_LABEL[candidate]}
            </button>
          );
        }
        return candidate === 'cables' && cablesGroupsPopover != null ? (
          <Popover
            key={candidate}
            align="left"
            renderTrigger={({ toggle, triggerRef, triggerProps }) => (
              <button
                type="button"
                aria-pressed={candidate === lens}
                className={candidate === lens ? 'shell-lens shell-lens--on' : 'shell-lens'}
                data-testid={`lens-${candidate}`}
                aria-haspopup={triggerProps['aria-haspopup']}
                aria-expanded={candidate === lens ? triggerProps['aria-expanded'] : false}
                aria-controls={triggerProps['aria-controls']}
                {...hint(LENS_LABEL[candidate], words[candidate])}
                onClick={(event) => {
                  triggerRef.current = event.currentTarget;
                  // Clicking the Cables lens while it is lit opens
                  // the list; while it is some other lens's turn, a
                  // click only switches to Cables, the same as any
                  // other lens button — it never also opens the
                  // popover in the same click.
                  if (candidate !== lens) {
                    onLensChange(candidate);
                    return;
                  }
                  toggle();
                }}
              >
                {LENS_LABEL[candidate]}
                {cablesGroupsSummary != null && ` · ${cablesGroupsSummary}`}
                {candidate === lens && (
                  <span className="shell-lens__caret" aria-hidden="true">
                    {' '}
                    ▾
                  </span>
                )}
              </button>
            )}
          >
            {cablesGroupsPopover}
          </Popover>
        ) : (
          <button
            key={candidate}
            type="button"
            aria-pressed={candidate === lens}
            className={candidate === lens ? 'shell-lens shell-lens--on' : 'shell-lens'}
            data-testid={`lens-${candidate}`}
            {...hint(LENS_LABEL[candidate], words[candidate])}
            onClick={() => onLensChange(candidate)}
          >
            {LENS_LABEL[candidate]}
          </button>
        );
      })}
    </div>
  );
}

export interface LayersMenuProps {
  layers: NonNullable<ShellProps['layers']>;
  look?: ShellProps['look'];
}

/** One kind of tick box for every row that is on or off. */
function TickRow({ id, label, on, note, onToggle }: { id: string; label: string; on: boolean; note?: string; onToggle: () => void }) {
  return (
    <button type="button" role="menuitemcheckbox" aria-checked={on} className="shell-show__row" data-testid={`show-${id}`} onClick={onToggle}>
      <span className="shell-show__tick" aria-hidden="true">{on ? '✓' : ''}</span>
      <span>{label}</span>
      {note != null && <span className="shell-show__note">{note}</span>}
    </button>
  );
}

/** What Layers holds: the ticks, and nothing about how the drawing looks. */
export function LayersPanel({ layers, look }: LayersMenuProps) {
  return (
      <div className="shell-show" role="group" aria-label="Show on the drawing">
        <div className="shell-show__head">Show on the drawing</div>
        {LAYERS.filter((l) => l.available).map((l) => (
          <TickRow key={l.id} id={l.id} label={l.label} on={layers.value[l.id]} note={l.onByDefault ? 'on by default' : undefined} onToggle={() => layers.onToggle(l.id)} />
        ))}
        {layers.aids?.items.map((a) => (
          <TickRow key={a.id} id={a.id} label={a.label} on={a.on} note={a.note} onToggle={() => layers.aids!.onToggle(a.id)} />
        ))}
        {/* UI review polish: on the Canvas this read as if the ticks did nothing here. */}
        {look?.value === 'rack' && <p className="shell-show__hint">These layers draw in the Diagram view; your ticks wait here for it.</p>}
        <p className="shell-show__hint">Each layer adds words in ink, placed so they never overlap. Kept in this browser, not in the design.</p>
      </div>
  );
}

/** Layers ▾: what is drawn on the drawing (the nine ticks), and the Mini-map. How it looks is `LookMenu`'s. */
export function LayersMenu({ layers, look }: LayersMenuProps) {
  return (
    <Popover
      renderTrigger={({ open, triggerProps, triggerRef }) => (
        <button
          type="button"
          className={open ? 'shell-lens shell-lens--on' : 'shell-lens'}
          data-testid="shell-show"
          ref={(el) => {
            triggerRef.current = el;
          }}
          {...triggerProps}
          {...hint('Layers', TOOL_HINT.layers)}
        >
          Layers ▾
        </button>
      )}
    >
      <LayersPanel layers={layers} look={look} />
    </Popover>
  );
}

export interface LookMenuProps {
  layers: NonNullable<ShellProps['layers']>;
  /** More at the foot of the menu: the cable colour key (r30-panels). */
  extra?: ReactNode;
}

/** What Look holds: device style, cable style, cable colour and the colour key. */
export function LookPanel({ layers, extra }: LookMenuProps) {
  return (
      <div className="shell-show shell-show--look" role="group" aria-label="Look of the drawing">
        {layers.style != null && (
          <div className="shell-show__style" role="group" aria-label="Device style">
            <span className="shell-show__head">Device style</span>
            <span className="btn-group">
            {DIAGRAM_STYLES.map((st) => (
              <button
                key={st}
                type="button"
                role="menuitemradio"
                aria-checked={layers.style!.value === st}
                className={layers.style!.value === st ? 'shell-lens shell-lens--on' : 'shell-lens'}
                data-testid={`style-${st}`}
                onClick={() => layers.style!.onChange(st)}
              >
                {DIAGRAM_STYLE_LABEL[st]}
              </button>
            ))}
            </span>
          </div>
        )}
        {layers.cables != null && (
          <div className="shell-show__style shell-show__style--cables" role="group" aria-label="Cable style">
            <span className="shell-show__head">Cable style</span>
            <span className="btn-group">
            {CABLE_STYLES.map((st) => (
              <button
                key={st}
                type="button"
                role="menuitemradio"
                aria-checked={layers.cables!.value === st}
                className={layers.cables!.value === st ? 'shell-lens shell-lens--on' : 'shell-lens'}
                data-testid={`cable-style-${st}`}
                title={CABLE_STYLE_HINT[st]}
                onClick={() => layers.cables!.onChange(st)}
              >
                {CABLE_STYLE_LABEL[st]}
              </button>
            ))}
            </span>
            <p className="shell-show__hint" data-testid="cable-style-hint">{CABLE_STYLE_HINT[layers.cables.value]}</p>
          </div>
        )}
        {layers.cables?.colour != null && (
          <div className="shell-show__style" role="group" aria-label="Cable colour">
            <span className="shell-show__head">Cable colour</span>
            <span className="btn-group">
            {CABLE_COLOURS.map((c) => (
              <button
                key={c}
                type="button"
                role="menuitemradio"
                aria-checked={layers.cables!.colour!.value === c}
                className={layers.cables!.colour!.value === c ? 'shell-lens shell-lens--on' : 'shell-lens'}
                data-testid={`cable-colour-${c}`}
                onClick={() => layers.cables!.colour!.onChange(c)}
              >
                {CABLE_COLOUR_LABEL[c]}
              </button>
            ))}
            </span>
          </div>
        )}
        {extra}
      </div>
  );
}

/** Look ▾: device style, cable style, cable colour and the colour key. Nothing here changes what is drawn, only how. */
export function LookMenu({ layers, extra }: LookMenuProps) {
  if (layers.style == null && layers.cables == null && extra == null) return null;
  return (
    <Popover
      renderTrigger={({ open, triggerProps, triggerRef }) => (
        <button
          type="button"
          className={open ? 'shell-lens shell-lens--on' : 'shell-lens'}
          data-testid="shell-look"
          ref={(el) => {
            triggerRef.current = el;
          }}
          {...triggerProps}
          {...hint('Look', TOOL_HINT.look)}
        >
          Look ▾
        </button>
      )}
    >
      <LookPanel layers={layers} extra={extra} />
    </Popover>
  );
}

export interface CanvasStripProps extends LensGroupProps {
  layers?: ShellProps['layers'];
  look?: ShellProps['look'];
  layersExtra?: ReactNode;
  /** The saved views menu. */
  views?: ReactNode;
  /** The saved views as a list, for the one View menu a narrow tool row folds Layers, Look and Views into. */
  viewsFolded?: ReactNode;
  hiddenCablesCount?: number;
  onShowAllHiddenCables?: () => void;
  /** Where the canvas's own Select and Pan, the one Back, and the note of what is on show are drawn into. */
  slotRef: (id: string) => (el: HTMLElement | null) => void;
}

/** View ▾: what a narrow tool row keeps of Layers, Look and Views, in one menu. */
export function ViewMenu({ layers, look, extra, views }: { layers: NonNullable<ShellProps['layers']>; look?: ShellProps['look']; extra?: ReactNode; views?: ReactNode }) {
  return (
    <Popover
      align="right"
      renderTrigger={({ open, triggerProps, triggerRef }) => (
        <button
          type="button"
          className={open ? 'shell-lens shell-lens--on' : 'shell-lens'}
          data-testid="shell-view-menu"
          ref={(el) => {
            triggerRef.current = el;
          }}
          {...triggerProps}
          {...hint('View', 'What is drawn, how it looks, and your saved views.')}
        >
          View ▾
        </button>
      )}
    >
      <div className="shell-viewmenu">
        <LayersPanel layers={layers} look={look} />
        <LookPanel layers={layers} extra={extra} />
        {views}
      </div>
    </Popover>
  );
}

/** The tool row as it is on the page now, or null: a fit of the drawing starts under it. */
export function canvasToolRow(): HTMLElement | null {
  return document.querySelector<HTMLElement>('.shell-canvas-bar__group');
}

/** The tool row on the drawing, top left: Back, Select and Pan, the lens, Layers, Look and the saved views. */
/** Under this width the tool row has no room for three menus: Layers, Look and Views become one View menu (UI/UX audit 2). */
export const VIEW_MENU_UNDER = 900;

export function CanvasStrip({ layers, look, layersExtra, views, viewsFolded, hiddenCablesCount, onShowAllHiddenCables, slotRef, ...lens }: CanvasStripProps) {
  const oneMenu = useWindowWidth() < VIEW_MENU_UNDER && layers != null;
  return (
    <div className="shell-canvas-bar" data-print-omit="">
      <div className="shell-canvas-bar__group" role="toolbar" aria-label="Drawing tools">
        <div className="shell-canvas-bar__slot" data-slot="jump-trail" ref={slotRef('jump-trail')} />
        <div className="shell-canvas-bar__slot" data-slot="canvas-tools" ref={slotRef('canvas-tools')} />
        <LensGroup {...lens} />
        {hiddenCablesCount != null && hiddenCablesCount > 0 && (
          <span className="shell-chip shell-bar__hidden-chip" data-testid="shell-hidden-cables-chip">
            {hiddenCablesCount} hidden ·{' '}
            <button type="button" className="shell-chip__link" onClick={onShowAllHiddenCables}>
              show
            </button>
          </span>
        )}
        {oneMenu && <ViewMenu layers={layers} look={look} extra={layersExtra} views={viewsFolded} />}
        {!oneMenu && layers != null && <LayersMenu layers={layers} look={look} />}
        {!oneMenu && layers != null && <LookMenu layers={layers} extra={layersExtra} />}
        {!oneMenu && views}
      </div>
      {/* What the drawing shows when that is not the design as it is now: the save chosen in History. */}
      <div className="shell-canvas-bar__note" data-slot="canvas-note" ref={slotRef('canvas-note')} />
    </div>
  );
}

export interface BottomPillProps {
  /** Absent where there is nothing to zoom. */
  zoom?: { value: number; onIn: () => void; onOut: () => void; onFit?: () => void; stops?: ShellProps['zoomStops'] };
}

/** The zoom buttons as they are on the page now, or null: a fit of the drawing ends above them. */
export function zoomButtons(): HTMLElement | null {
  return document.querySelector<HTMLElement>('.shell-pill');
}

/** The percentage, following the camera while it moves (`liveZoom.ts`), so only this number re-renders. */
function ShownZoom({ settled }: { settled: number }) {
  return <>{useShownZoom(settled)}</>;
}

/** The camera, in a pill at the bottom of the drawing: zoom out, the stop or percentage (it opens the stops upward),
 * zoom in, fit. Undo and Redo are the bar's. */
export function BottomPill({ zoom }: BottomPillProps) {
  const stops = zoom?.stops;
  return (
    <div className="shell-pill" role="toolbar" aria-label="Zoom" data-print-omit="" data-testid="shell-pill">
      {zoom != null && (
        <>
          <button type="button" className="shell-pill__btn" aria-label="Zoom out" {...hint('Zoom out', ZOOM_HINT.out, shortcutText('zoom-out'))} title="Zoom out" onClick={zoom.onOut}>
            &minus;
          </button>
          {stops != null ? (
            <Popover
              className="shell-popover--above"
              renderTrigger={({ open, triggerProps, triggerRef }) => (
                <button
                  type="button"
                  className={open ? 'shell-pill__value shell-pill__value--on' : 'shell-pill__value'}
                  {...hint('Zoom stops', ZOOM_HINT.stops)}
                  title="Zoom stops"
                  ref={(el) => {
                    triggerRef.current = el;
                  }}
                  {...triggerProps}
                >
                  <ShownZoom settled={zoom.value} />%
                </button>
              )}
            >
              <ZoomStops stops={stops} />
            </Popover>
          ) : (
            <span className="shell-pill__value">
              <ShownZoom settled={zoom.value} />%
            </span>
          )}
          <button type="button" className="shell-pill__btn" aria-label="Zoom in" {...hint('Zoom in', ZOOM_HINT.in, shortcutText('zoom-in'))} title="Zoom in" onClick={zoom.onIn}>
            +
          </button>
          {zoom.onFit && (
            <>
              <span className="shell-pill__rule" aria-hidden="true" />
              <button type="button" className="shell-pill__btn" aria-label="Fit to view" {...hint('Fit to view', ZOOM_HINT.fit, shortcutText('zoom-fit'))} title="Fit to view" onClick={zoom.onFit}>
                <svg {...PILL_ICON}><path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10" /></svg>
              </button>
            </>
          )}
        </>
      )}
    </div>
  );
}

/** The stops in the pill's menu. Picking one goes there and closes the menu, so the drawing is in view as it moves. */
function ZoomStops({ stops }: { stops: NonNullable<ShellProps['zoomStops']> }) {
  const close = usePopoverClose();
  return (
    <div className="shell-pill__stops" role="group" aria-label="Zoom stops">
      {stops.stops.map((s) => (
        <button
          key={s.id}
          type="button"
          className="shell-pill__stop"
          aria-pressed={s.id === stops.current}
          onClick={() => {
            close();
            stops.onGo(s.id);
          }}
        >
          <span className="shell-pill__stop-dot" aria-hidden="true" />
          {s.label}
        </button>
      ))}
    </div>
  );
}

const PILL_ICON = { width: 16, height: 16, viewBox: '0 0 16 16', fill: 'none', stroke: 'currentColor', strokeWidth: 1.3, strokeLinejoin: 'round', strokeLinecap: 'round', 'aria-hidden': true } as const;
