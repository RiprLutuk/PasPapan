-- Opt-in accounting integration; old sales are not posted retroactively.
CREATE TABLE pos_ledger_settings (
    company_id UUID PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    enabled BOOLEAN NOT NULL DEFAULT false,
    cash_account_id UUID,
    transfer_account_id UUID,
    qris_account_id UUID,
    revenue_account_id UUID NOT NULL,
    tax_account_id UUID,
    version BIGINT NOT NULL DEFAULT 1 CHECK(version>0),
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY(cash_account_id,company_id) REFERENCES accounting_accounts(id,company_id) ON DELETE RESTRICT,
    FOREIGN KEY(transfer_account_id,company_id) REFERENCES accounting_accounts(id,company_id) ON DELETE RESTRICT,
    FOREIGN KEY(qris_account_id,company_id) REFERENCES accounting_accounts(id,company_id) ON DELETE RESTRICT,
    FOREIGN KEY(revenue_account_id,company_id) REFERENCES accounting_accounts(id,company_id) ON DELETE RESTRICT,
    FOREIGN KEY(tax_account_id,company_id) REFERENCES accounting_accounts(id,company_id) ON DELETE RESTRICT
);
ALTER TABLE pos_sales ADD COLUMN sale_journal_id UUID REFERENCES accounting_journals(id) ON DELETE RESTRICT,
    ADD COLUMN refund_journal_id UUID REFERENCES accounting_journals(id) ON DELETE RESTRICT;
CREATE UNIQUE INDEX pos_ledger_source_once ON accounting_journals(company_id,source_type,source_id)
    WHERE source_type IN ('pos_sale','pos_refund');
