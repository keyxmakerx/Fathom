/** Where this browser keeps the organisation Home last showed, per account. Apart from `Home`, which
 * is loaded only when it is shown. */
export function homeOrganisationKey(accountId: string | null): string {
  return `fathom.home.organisation.${accountId ?? 'anon'}`;
}
