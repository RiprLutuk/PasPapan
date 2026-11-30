-- Per-tenant row lock serializes sequence assignment through transaction commit.
CREATE TABLE collaboration_event_cursors (
    company_id UUID PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    last_sequence BIGINT NOT NULL CHECK(last_sequence > 0)
);
CREATE TABLE collaboration_events (
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    sequence BIGINT NOT NULL,
    thread_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(company_id,sequence)
);
CREATE INDEX collaboration_events_retention_idx ON collaboration_events(created_at);
CREATE OR REPLACE FUNCTION notify_collaboration_change() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE tenant UUID; room UUID; next_sequence BIGINT;
BEGIN
    tenant := COALESCE(NEW.company_id,OLD.company_id);
    IF TG_TABLE_NAME = 'collaboration_threads' THEN room := COALESCE(NEW.id,OLD.id);
    ELSE room := COALESCE(NEW.thread_id,OLD.thread_id); END IF;
    -- Parent may already be gone during company deletion; never recreate tenant state.
    IF NOT EXISTS(SELECT 1 FROM companies WHERE id=tenant) THEN RETURN COALESCE(NEW,OLD); END IF;
    INSERT INTO collaboration_event_cursors(company_id,last_sequence) VALUES(tenant,1)
    ON CONFLICT(company_id) DO UPDATE SET last_sequence=collaboration_event_cursors.last_sequence+1
    RETURNING last_sequence INTO next_sequence;
    INSERT INTO collaboration_events(company_id,sequence,thread_id) VALUES(tenant,next_sequence,room);
    PERFORM pg_notify('paspapan_collaboration',json_build_object('company_id',tenant,'thread_id',room)::text);
    RETURN COALESCE(NEW,OLD);
END $$;
