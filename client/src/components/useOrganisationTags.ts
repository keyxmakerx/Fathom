// The organisation's tag list (sign-off d86) for a place that offers or marks tags: Add tag in a
// design, tagging several devices at once, a network's tags, and Inventory › Tags. The one copy of
// the fetch; `organisationTags` caches it, so every place shares one request.
import { useEffect, useState } from 'react';

import { organisationTags, type OrgTag } from '../api/orgTags';

const NONE: readonly OrgTag[] = [];

/** The organisation's tags, or none while they load, when the request fails, or with no organisation. */
export function useOrganisationTags(organisationId: string | undefined): readonly OrgTag[] {
  const [tags, setTags] = useState<readonly OrgTag[]>(NONE);
  useEffect(() => {
    if (organisationId === undefined) return undefined;
    let live = true;
    void organisationTags(organisationId).then((list) => {
      if (live) setTags(list);
    });
    return () => {
      live = false;
    };
  }, [organisationId]);
  return tags;
}
