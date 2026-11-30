-- Historical payroll is read-only evidence, separate from mutable payroll and bank exports.
CREATE TABLE legacy_payroll_imports (
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    source_label TEXT NOT NULL CHECK (source_label ~ '^[a-z0-9][a-z0-9_-]{0,63}$'),
    source_company_id BIGINT NOT NULL CHECK (source_company_id > 0),
    source_payroll_id TEXT NOT NULL,
    source_user_id TEXT NOT NULL,
    user_id UUID NOT NULL,
    source_year INTEGER NOT NULL CHECK (source_year BETWEEN 1 AND 9999),
    source_month INTEGER NOT NULL CHECK (source_month BETWEEN 1 AND 12),
    source_status TEXT NOT NULL CHECK (source_status IN ('draft', 'published', 'paid')),
    source_record JSONB NOT NULL CHECK (jsonb_typeof(source_record) = 'object'),
    imported_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, source_label, source_company_id, source_payroll_id),
    FOREIGN KEY (company_id, user_id) REFERENCES company_memberships(company_id, user_id) ON DELETE RESTRICT
);

CREATE INDEX legacy_payroll_imports_user_period_idx
    ON legacy_payroll_imports(company_id, user_id, source_year DESC, source_month DESC);
