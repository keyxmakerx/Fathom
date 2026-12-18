import { matchesNow, useMediaQuery } from '../../util/media';

/** The field view's width (ADR-0075): the same 760px Inventory already folds to one column at. */
export const PHONE_QUERY = '(max-width: 760px)';

export function isPhoneNow(): boolean {
  return matchesNow(PHONE_QUERY);
}

/** True while the window is phone-narrow; follows rotation and a resized desktop window. */
export function usePhone(): boolean {
  return useMediaQuery(PHONE_QUERY);
}

/** Sign-off ui-r1-narrow: a tablet's width or less, phones included. A design opened this narrow fits its whole
 * drawing, as a camera left on a wide screen shows little or nothing here. */
export const TABLET_QUERY = '(max-width: 1024px)';

/** True while the window is tablet-narrow or less; follows rotation and a resized desktop window. */
export function useTablet(): boolean {
  return useMediaQuery(TABLET_QUERY);
}

export function isTabletNow(): boolean {
  return matchesNow(TABLET_QUERY);
}
