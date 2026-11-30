ALTER TABLE offline_attendance_evidence
    ADD COLUMN reviewed_by UUID REFERENCES users(id) ON DELETE SET NULL,
    ADD COLUMN reviewed_at TIMESTAMPTZ,
    ADD COLUMN review_note TEXT NOT NULL DEFAULT '' CHECK(length(review_note)<=1000),
    ADD COLUMN attendance_id UUID REFERENCES attendances(id) ON DELETE RESTRICT,
    ADD CONSTRAINT offline_attendance_review_state_check CHECK (
        (status='pending_review' AND reviewed_at IS NULL AND attendance_id IS NULL)
        OR (status='rejected' AND reviewed_at IS NOT NULL AND attendance_id IS NULL)
        OR (status='accepted' AND reviewed_at IS NOT NULL AND attendance_id IS NOT NULL)
    );
