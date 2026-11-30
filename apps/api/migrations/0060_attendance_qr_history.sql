-- QR evidence is retained briefly as a one-way digest, never as a reusable token.
-- Client capture time alone is not trusted and this table does not grant attendance.
CREATE TABLE attendance_qr_history (
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    location_id UUID NOT NULL REFERENCES attendance_locations(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL CHECK (token_hash ~ '^[0-9a-f]{64}$'),
    valid_from TIMESTAMPTZ NOT NULL,
    valid_until TIMESTAMPTZ NOT NULL,
    latitude DOUBLE PRECISION NOT NULL,
    longitude DOUBLE PRECISION NOT NULL,
    radius_meters INTEGER NOT NULL,
    PRIMARY KEY(company_id, token_hash)
);
CREATE INDEX attendance_qr_history_expiry_idx ON attendance_qr_history(valid_until);

-- Existing live QR tokens can only be evidenced from migration time onward.
INSERT INTO attendance_qr_history(company_id,location_id,token_hash,valid_from,valid_until,latitude,longitude,radius_meters)
SELECT company_id,id,encode(digest(lower(qr_token),'sha256'),'hex'),clock_timestamp(),qr_expires_at,latitude,longitude,radius_meters
FROM attendance_locations WHERE active AND qr_expires_at>clock_timestamp();

CREATE FUNCTION record_attendance_qr_evidence() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE observed TIMESTAMPTZ := clock_timestamp();
BEGIN
    IF TG_OP = 'UPDATE' AND (OLD.qr_token IS DISTINCT FROM NEW.qr_token OR NOT NEW.active OR NEW.qr_expires_at < OLD.qr_expires_at OR OLD.latitude IS DISTINCT FROM NEW.latitude OR OLD.longitude IS DISTINCT FROM NEW.longitude OR OLD.radius_meters IS DISTINCT FROM NEW.radius_meters) THEN
        UPDATE attendance_qr_history SET valid_until=LEAST(valid_until,observed,NEW.qr_expires_at)
        WHERE company_id=OLD.company_id AND token_hash=encode(digest(lower(OLD.qr_token),'sha256'),'hex');
    END IF;
    IF NEW.active AND NEW.qr_expires_at > observed AND (TG_OP = 'INSERT' OR OLD.qr_token IS DISTINCT FROM NEW.qr_token) THEN
        INSERT INTO attendance_qr_history(company_id,location_id,token_hash,valid_from,valid_until,latitude,longitude,radius_meters)
        VALUES(NEW.company_id,NEW.id,encode(digest(lower(NEW.qr_token),'sha256'),'hex'),observed,NEW.qr_expires_at,NEW.latitude,NEW.longitude,NEW.radius_meters);
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER attendance_qr_evidence AFTER INSERT OR UPDATE ON attendance_locations FOR EACH ROW EXECUTE FUNCTION record_attendance_qr_evidence();
