-- An offline scan is evidence for review; client clock and location are not trusted proof.
CREATE TABLE offline_attendance_evidence (
    id UUID PRIMARY KEY,
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    user_id UUID NOT NULL,
    device_id UUID NOT NULL REFERENCES device_sync_devices(id) ON DELETE RESTRICT,
    idempotency_key UUID NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('check_in','check_out')),
    captured_at TIMESTAMPTZ NOT NULL,
    latitude DOUBLE PRECISION NOT NULL CHECK(latitude BETWEEN -90 AND 90),
    longitude DOUBLE PRECISION NOT NULL CHECK(longitude BETWEEN -180 AND 180),
    accuracy_meters DOUBLE PRECISION CHECK(accuracy_meters >= 0),
    qr_hash TEXT NOT NULL CHECK(qr_hash ~ '^[0-9a-f]{64}$'),
    location_id UUID NOT NULL REFERENCES attendance_locations(id) ON DELETE RESTRICT,
    location_snapshot JSONB NOT NULL,
    request_snapshot JSONB NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending_review' CHECK(status IN ('pending_review','accepted','rejected')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE(company_id,user_id,idempotency_key),
    FOREIGN KEY(company_id,user_id) REFERENCES company_memberships(company_id,user_id) ON DELETE RESTRICT
);
CREATE INDEX offline_attendance_review_idx ON offline_attendance_evidence(company_id,status,created_at);
