ALTER TABLE offline_attendance_evidence ADD COLUMN attendance_timezone TEXT;
UPDATE offline_attendance_evidence e SET attendance_timezone=c.timezone FROM companies c WHERE c.id=e.company_id;
ALTER TABLE offline_attendance_evidence ALTER COLUMN attendance_timezone SET NOT NULL;
