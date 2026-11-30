-- Migration provenance is tenant-scoped and contains no credential material.
CREATE TABLE legacy_user_imports (
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    source_label TEXT NOT NULL CHECK (source_label ~ '^[a-z0-9][a-z0-9_-]{0,63}$'),
    source_company_id BIGINT NOT NULL CHECK (source_company_id > 0),
    source_user_id TEXT NOT NULL,
    user_id UUID NOT NULL,
    source_record JSONB NOT NULL CHECK (jsonb_typeof(source_record) = 'object'),
    target_snapshot JSONB NOT NULL CHECK (jsonb_typeof(target_snapshot) = 'object'),
    created_by_import BOOLEAN NOT NULL,
    imported_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, source_label, source_company_id, source_user_id),
    UNIQUE (company_id, source_label, source_company_id, user_id),
    FOREIGN KEY (company_id, user_id) REFERENCES company_memberships(company_id, user_id) ON DELETE RESTRICT
);
