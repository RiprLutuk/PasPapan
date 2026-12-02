//! Domain-level permission required in addition to report-center access.
/// Shared attendance export query. Limits are supplied by the caller to keep interactive
/// downloads and scheduled attachments bounded without changing their semantics.
pub const ATTENDANCE_EXPORT_SQL: &str = "SELECT u.full_name,u.email,a.attendance_date::text,
    COALESCE(to_char(a.checked_in_at AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone),'YYYY-MM-DD HH24:MI:SS'),''),
    COALESCE(to_char(a.checked_out_at AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone),'YYYY-MM-DD HH24:MI:SS'),''),
    COALESCE(l.source_record->>'status',CASE WHEN a.checked_in_at IS NULL THEN 'not_checked_in' ELSE 'present' END),
    COALESCE(l.source_record->>'note','')
    FROM attendances a JOIN users u ON u.id=a.user_id JOIN companies c ON c.id=a.company_id
    LEFT JOIN legacy_attendance_imports l ON l.company_id=a.company_id AND l.attendance_id=a.id
    WHERE a.company_id=$1
    UNION ALL
    SELECT u.full_name,u.email,l.source_record->>'date','','',l.source_record->>'status',COALESCE(l.source_record->>'note','')
    FROM legacy_attendance_imports l JOIN users u ON u.id=l.user_id
    WHERE l.company_id=$1 AND l.attendance_id IS NULL
    ORDER BY 3 DESC,1 LIMIT $2";
pub const ATTENDANCE_EXPORT_HEADER: &str =
    "employee,email,attendance_date,check_in_local,check_out_local,status,note";
pub type AttendanceExportRow = (String, String, String, String, String, String, String);

pub const PAYROLL_EXPORT_SQL: &str =
    "SELECT u.full_name,u.email,p.period_start::text,p.period_end::text,p.status,r.net_amount::text
    FROM payroll_records r JOIN payroll_periods p ON p.id=r.period_id AND p.company_id=r.company_id
    JOIN users u ON u.id=r.user_id WHERE r.company_id=$1
    ORDER BY p.period_end DESC,p.id DESC,u.full_name,u.id LIMIT $2";
pub const PAYROLL_EXPORT_HEADER: &str =
    "employee,email,period_start,period_end,period_status,net_amount";
pub type PayrollExportRow = (String, String, String, String, String, String);

/// Shared CSV exports keep scheduled and interactive reports consistent.
pub const LEAVE_EXPORT_SQL: &str = "SELECT u.full_name,u.email,r.starts_on::text,r.ends_on::text,r.status,r.reason FROM workforce_requests r JOIN users u ON u.id=r.user_id WHERE r.company_id=$1 AND r.kind='leave' ORDER BY r.created_at DESC,r.id DESC LIMIT $2";
pub const LEAVE_EXPORT_HEADER: &str = "employee,email,starts_on,ends_on,status,reason";
pub type LeaveExportRow = (String, String, String, String, String, String);

pub const ACCOUNTING_EXPORT_SQL: &str = "SELECT j.number,j.entry_date::text,j.reference,a.code,l.debit_cents,l.credit_cents,j.description FROM accounting_journals j JOIN accounting_journal_lines l ON l.journal_id=j.id JOIN accounting_accounts a ON a.id=l.account_id WHERE j.company_id=$1 AND j.status='posted' ORDER BY j.entry_date DESC,j.number,j.id,l.id LIMIT $2";
pub const ACCOUNTING_EXPORT_HEADER: &str =
    "journal,entry_date,reference,account,debit_cents,credit_cents,description";
pub type AccountingExportRow = (String, String, String, String, i64, i64, String);

pub fn required_capability(key: &str) -> Option<&'static str> {
    match key {
        "attendance" => Some("admin.attendances.view"),
        "payroll" => Some("admin.payroll.view"),
        "leave" => Some("requests.approvals.company"),
        "accounting" => Some("admin.accounting.view"),
        "pos" => Some("admin.pos.manage"),
        _ => None,
    }
}
