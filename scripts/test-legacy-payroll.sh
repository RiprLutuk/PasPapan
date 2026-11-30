#!/usr/bin/env bash
set -euo pipefail
test_dir=$(mktemp -d "${TMPDIR:-/tmp}/paspapan-legacy-payroll.XXXXXX")
test_port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
started=0
cleanup() { if [ "$started" = 1 ]; then pg_ctl -D "$test_dir/data" -m fast stop >/dev/null || true; fi; rm -rf -- "$test_dir"; }
trap cleanup EXIT
initdb -D "$test_dir/data" -A trust --no-locale -E UTF8 >/dev/null
pg_ctl -D "$test_dir/data" -l "$test_dir/postgres.log" -o "-h 127.0.0.1 -p $test_port -k $test_dir" start >/dev/null
started=1
createdb -h 127.0.0.1 -p "$test_port" source_fixture
createdb -h 127.0.0.1 -p "$test_port" target_fixture
test_user=$(id -un)
source_url="postgresql://$test_user@127.0.0.1:$test_port/source_fixture"
target_url="postgresql://$test_user@127.0.0.1:$test_port/target_fixture"
psql "$source_url" -X -q -v ON_ERROR_STOP=1 <<'SQL'
CREATE TABLE companies(id BIGINT PRIMARY KEY);
CREATE TABLE users(id BIGINT PRIMARY KEY, company_id BIGINT);
CREATE TABLE payrolls(id BIGINT PRIMARY KEY,user_id BIGINT,year INT,month INT,status TEXT,basic_salary NUMERIC,overtime_pay NUMERIC,total_allowance NUMERIC,total_deduction NUMERIC,net_salary NUMERIC,taxable_income NUMERIC,non_taxable_income NUMERIC,pph21_tax NUMERIC,bpjs_employee_total NUMERIC,bpjs_employer_total NUMERIC,employer_contribution_total NUMERIC,details JSONB);
INSERT INTO companies VALUES(1),(2);
INSERT INTO users VALUES(1,1),(2,2);
INSERT INTO payrolls(id,user_id,year,month,status,basic_salary,net_salary,details) VALUES (1,1,2024,1,'published',1234567890123.45,1234567890123.45,'{"nested":12345678901234567890.123456789}'),(2,1,2024,2,'draft',1,1,'{}'),(3,2,2024,1,'paid',2,2,'{}');
SQL
DATABASE_URL="$target_url" cargo run -q -p paspapan-api --bin migrate
psql "$target_url" -X -q -v ON_ERROR_STOP=1 <<'SQL'
INSERT INTO companies(id,name,slug) VALUES ('64b3a020-5e21-4bad-9805-2692dc60d1f2','Fixture','legacy-payroll-fixture');
INSERT INTO users(id,email,password_hash,full_name) VALUES ('e7a459b5-64b0-4cb6-b78f-f773d612e1c3','payroll@example.test','hash','Fixture');
INSERT INTO company_memberships(company_id,user_id,role) VALUES ('64b3a020-5e21-4bad-9805-2692dc60d1f2','e7a459b5-64b0-4cb6-b78f-f773d612e1c3','employee');
SQL
cat > "$test_dir/mapping.json" <<'JSON'
{"source_label":"fixture","source_company_id":1,"target_company_id":"64b3a020-5e21-4bad-9805-2692dc60d1f2","users":{"1":"e7a459b5-64b0-4cb6-b78f-f773d612e1c3"}}
JSON
cargo build -q -p paspapan-api --bin import_legacy_payroll
export LEGACY_DATABASE_URL="$source_url" MIGRATION_TARGET_DATABASE_URL="$target_url"
importer=target/debug/import_legacy_payroll
"$importer" "$test_dir/mapping.json" > /dev/null
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM legacy_payroll_imports')" = 0
"$importer" "$test_dir/mapping.json" --apply > /dev/null
"$importer" "$test_dir/mapping.json" --apply > "$test_dir/retry.json"
python3 - "$test_dir/retry.json" <<'PY'
import json,sys
r=json.load(open(sys.argv[1])); assert r['source_rows']==2 and r['already_imported']==2 and not r['bank_export_eligible']
PY
test "$(psql "$target_url" -X -qAt -c "SELECT source_record->>'net_salary' FROM legacy_payroll_imports WHERE source_payroll_id='1'")" = '1234567890123.45'
test "$(psql "$target_url" -X -qAt -c "SELECT source_record->'details'->>'nested' FROM legacy_payroll_imports WHERE source_payroll_id='1'")" = '12345678901234567890.123456789'
test "$(psql "$target_url" -X -qAt -c "SELECT count(*) FROM audit_events WHERE event_type='legacy.payroll_imported'")" = 1
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c 'UPDATE payrolls SET net_salary=0 WHERE id=1'
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Changed source unexpectedly accepted' >&2; exit 1; fi
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c 'UPDATE payrolls SET net_salary=1234567890123.45 WHERE id=1'
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c 'DELETE FROM payrolls WHERE id=2'
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Deleted source unexpectedly accepted' >&2; exit 1; fi
if LEGACY_DATABASE_URL="$target_url" "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Same database unexpectedly accepted' >&2; exit 1; fi
echo 'Legacy payroll: dry run, precision, tenant isolation and reconciliation checks passed.'
