ALTER TABLE pos_sales ADD COLUMN idempotency_key UUID, ADD COLUMN request_snapshot JSONB;
ALTER TABLE pos_sales ADD CONSTRAINT pos_sale_idempotency_snapshot_check CHECK ((idempotency_key IS NULL AND request_snapshot IS NULL) OR (idempotency_key IS NOT NULL AND jsonb_typeof(request_snapshot) = 'object'));
CREATE UNIQUE INDEX pos_sale_idempotency_key_idx ON pos_sales(company_id,idempotency_key) WHERE idempotency_key IS NOT NULL;
