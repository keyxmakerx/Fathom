// The opt-in SCP/SFTP add-on on a plan (docs/SSH-FETCH.md): one control to ask for access to the plan's image,
// and the one place the password is ever shown. It lives in this component's props for as long as the plan is
// open or until the person closes it; Fathom keeps no copy and the server cannot show it again.
import { CopyButton } from './parts';
import type { SshGrant } from '../../api/firmware';
import { closesWords } from '../plans/PlanFirmwareWindow';

export function SshAccessBox({
  grant,
  busy,
  disabled,
  hostKey,
  onGet,
  onDone,
}: {
  grant: SshGrant | undefined;
  busy: boolean;
  disabled: boolean;
  /** The add-on's host-key fingerprint, shown before any grant so it can be compared at the first prompt. */
  hostKey: string | null;
  onGet(): void;
  onDone(): void;
}) {
  if (!grant) {
    return (
      <div className="fw-ssh" data-testid="fw-ssh">
        <h3 className="plans-label">SCP / SFTP</h3>
        <p>
          <button type="button" className="btn" disabled={busy || disabled} onClick={onGet} data-testid="fw-ssh-get">
            {busy ? 'Getting…' : 'Get SCP/SFTP access'}
          </button>
          <span className="plans-note"> For a device that fetches by scp or sftp. Works only from the addresses above, and ends when the maintenance is Done.</span>
        </p>
        {hostKey ? (
          <p className="plans-note" data-testid="fw-ssh-hostkey-idle">
            The add-on&apos;s host key: <span className="plans-mono fw-hash">{hostKey}</span>
          </p>
        ) : null}
      </div>
    );
  }
  return (
    <div className="fw-ssh fw-link-box" data-testid="fw-ssh" role="group" aria-label="SCP and SFTP access, shown once">
      <h3 className="plans-label">SCP / SFTP</h3>
      <dl className="fw-ssh__rows">
        <dt>SFTP</dt>
        <dd>
          <span className="plans-mono" data-testid="fw-ssh-sftp-user">
            {grant.sftpUser}
          </span>{' '}
          <CopyButton text={grant.sftpUrl} label="Copy sftp address" className="btn" />
        </dd>
        <dt>SCP</dt>
        <dd>
          <span className="plans-mono" data-testid="fw-ssh-scp-user">
            {grant.scpUser}
          </span>{' '}
          <CopyButton text={grant.scpUrl} label="Copy scp address" className="btn" />
        </dd>
        <dt>Password</dt>
        <dd>
          <span className="plans-mono" data-testid="fw-ssh-password">
            {grant.password}
          </span>{' '}
          <CopyButton text={grant.password} label="Copy password" className="btn" />
        </dd>
        <dt>Host key</dt>
        <dd>
          <span className="plans-mono fw-hash" data-testid="fw-ssh-hostkey">
            {grant.hostKeySha256 ?? 'not available yet'}
          </span>
        </dd>
      </dl>
      <p className="plans-note" role="status">
        Shown once. Fathom does not keep the password; if it is lost, get new access. Check the host key matches when the device asks whether to trust the host.
      </p>
      <p className="plans-note" data-testid="fw-ssh-from">
        Works only from {grant.allowedSources.join(', ')}, for the file {grant.file}, until {closesWords(grant.expiresAtUnix)} or when the maintenance is Done, whichever comes first.
      </p>
      <p className="plans-note">Which of the two a device speaks is not known until it is tried. Try SFTP first; use the SCP account if the device only does scp.</p>
      <p>
        <button type="button" className="btn" onClick={onDone} data-testid="fw-ssh-done">
          I have copied it
        </button>
      </p>
    </div>
  );
}
