import type { Scope } from '../../api/scopes';
import { placeFormLabel, placeRoleLabel, takesRole } from '../organisation/place';
import type { MapBox } from './placesMap';

/** What a box is called in the counts under it. */
const INSIDE_WORD: Record<string, [string, string]> = {
  network: ['building', 'buildings'],
  building: ['closet', 'closets'],
  rack: ['folder', 'folders'],
};
const LEVEL: Record<string, string> = { network: 'Site', building: 'Building', rack: 'Closet' };

export function PlaceWords({ scope }: { scope: Scope }) {
  const level = LEVEL[scope.kind] ?? scope.kind;
  const formLabel = placeFormLabel(scope.kind, scope.placeForm);
  // "Closet" twice says nothing: the kind shows only where it adds to the level.
  const form = formLabel === level ? null : formLabel;
  const role = takesRole(scope.kind) ? placeRoleLabel(scope.placeRole) : null;
  return (
    <span className="places-map__words">
      <span className="places-map__level">{level}</span>
      {form && <span>{form}</span>}
      {role && <span className={`places-map__role${scope.placeRole === 'hub' ? ' places-map__role--hub' : ''}`}>{role}</span>}
    </span>
  );
}

export function PlaceBox({ box, opens, onOpen }: { box: MapBox; opens: boolean; onOpen: () => void }) {
  const { scope } = box;
  const words = INSIDE_WORD[scope.kind] ?? ['folder', 'folders'];
  const counts = [
    scope.kind !== 'rack' ? `${box.inside} ${box.inside === 1 ? words[0] : words[1]}` : null,
    box.designs === 0 ? 'no design yet' : `${box.designs} ${box.designs === 1 ? 'design' : 'designs'}`,
  ].filter(Boolean);
  const hub = scope.placeRole === 'hub' && takesRole(scope.kind);
  return (
    <button
      type="button"
      className={`places-box${hub ? ' places-box--hub' : ''}${box.here ? ' places-box--here' : ''}`}
      data-testid="places-box"
      disabled={!opens}
      onClick={onOpen}
    >
      <span className="places-box__name">{scope.displayName}</span>
      <PlaceWords scope={scope} />
      <span className="places-box__counts">{counts.join(' · ')}</span>
      {box.here && <span className="places-box__here">You are here</span>}
    </button>
  );
}
