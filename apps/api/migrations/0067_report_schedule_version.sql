ALTER TABLE report_schedules ADD COLUMN version BIGINT NOT NULL DEFAULT 1 CHECK (version > 0);
