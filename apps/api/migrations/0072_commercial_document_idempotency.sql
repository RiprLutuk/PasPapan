ALTER TABLE commercial_documents ADD COLUMN idempotency_key UUID, ADD COLUMN request_snapshot JSONB;
ALTER TABLE commercial_documents ADD CONSTRAINT commercial_document_idempotency_snapshot_check
    CHECK ((idempotency_key IS NULL AND request_snapshot IS NULL) OR
           (idempotency_key IS NOT NULL AND jsonb_typeof(request_snapshot) = 'object'));
CREATE UNIQUE INDEX commercial_documents_company_idempotency_idx
    ON commercial_documents(company_id,idempotency_key) WHERE idempotency_key IS NOT NULL;
