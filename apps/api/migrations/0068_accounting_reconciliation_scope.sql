-- Enforce tenant ownership for new/updated reconciliation records. Existing
-- inconsistent historical rows remain for explicit review instead of deletion.
ALTER TABLE accounting_accounts ADD CONSTRAINT accounting_accounts_id_company_unique UNIQUE(id,company_id);
ALTER TABLE accounting_reconciliations ADD CONSTRAINT accounting_reconciliations_account_tenant_fk
    FOREIGN KEY(account_id,company_id) REFERENCES accounting_accounts(id,company_id) NOT VALID;
