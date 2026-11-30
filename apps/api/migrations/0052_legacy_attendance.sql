-- Original attendance data remains available for reconciliation, including
-- status-only records and attachment references that are not native check-ins.
CREATE TABLE legacy_attendance_imports (
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    source_label TEXT NOT NULL CHECK (source_label ~ '^[a-z0-9][a-z0-9_-]{0,63}$'),
    source_company_id BIGINT NOT NULL CHECK (source_company_id > 0),
    source_attendance_id TEXT NOT NULL,
    source_user_id TEXT NOT NULL,
    user_id UUID NOT NULL,
    source_timezone TEXT NOT NULL,
    source_record JSONB NOT NULL CHECK (jsonb_typeof(source_record) = 'object'),
    attendance_id UUID UNIQUE REFERENCES attendances(id) ON DELETE RESTRICT,
    imported_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, source_label, source_company_id, source_attendance_id),
    FOREIGN KEY (company_id, user_id) REFERENCES company_memberships(company_id, user_id) ON DELETE RESTRICT
);

CREATE INDEX legacy_attendance_imports_user_idx ON legacy_attendance_imports(company_id, user_id);
