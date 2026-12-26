// "Are you sure", in the app's one dialog.

import type { ReactNode } from 'react';

import '../vault/vault.css';
import { VaultModal } from '../vault/Modal';

export function Confirm({ title, children, yes, danger, busy, onYes, onNo }: { title: string; children: ReactNode; yes: string; danger?: boolean; busy?: boolean; onYes: () => void; onNo: () => void }) {
  return (
    <VaultModal title={title} onClose={onNo} testId="purchase-confirm">
      {children}
      <div className="org-actions">
        <button type="button" className={danger ? 'btn btn-danger' : 'btn btn-main'} disabled={busy} onClick={onYes}>
          {yes}
        </button>
        <button type="button" className="btn" onClick={onNo}>
          Cancel
        </button>
      </div>
    </VaultModal>
  );
}
