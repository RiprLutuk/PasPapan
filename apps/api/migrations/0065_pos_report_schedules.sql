ALTER TABLE report_schedules DROP CONSTRAINT report_schedules_report_key_check;
ALTER TABLE report_schedules ADD CONSTRAINT report_schedules_report_key_check CHECK (report_key IN ('attendance','payroll','leave','accounting','pos'));
