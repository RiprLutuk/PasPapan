-- Existing payments remain unchanged; new keyed requests are unique per company.
ALTER TABLE commercial_payments ADD COLUMN idempotency_key UUID;
CREATE UNIQUE INDEX commercial_payments_company_idempotency_idx
    ON commercial_payments(company_id,idempotency_key)
    WHERE idempotency_key IS NOT NULL;
