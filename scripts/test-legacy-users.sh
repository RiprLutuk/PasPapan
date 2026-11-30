#!/usr/bin/env bash
# Runs only against disposable databases in a private temporary PostgreSQL cluster.
set -euo pipefail
test_dir=$(mktemp -d "${TMPDIR:-/tmp}/paspapan-legacy-users.XXXXXX")
test_port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
started=0
cleanup() {
  if [ "$started" = 1 ]; then pg_ctl -D "$test_dir/data" -m fast stop >/dev/null || true; fi
  rm -rf -- "$test_dir"
}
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
CREATE TABLE users(
 id TEXT PRIMARY KEY,company_id BIGINT,email TEXT,name TEXT,nip TEXT,phone TEXT,address TEXT,
 employment_status TEXT,"group" TEXT,gender TEXT,birth_date DATE,birth_place TEXT,
 education_id BIGINT,division_id BIGINT,job_title_id BIGINT,email_verified_at TIMESTAMP,
 profile_photo_path TEXT,created_at TIMESTAMP,updated_at TIMESTAMP,manager_id TEXT,ptkp_status TEXT,
 bank_name TEXT,bank_account_name TEXT,bank_account_number TEXT,probation_ends_at DATE,contract_ends_at DATE,
 resignation_submitted_at TIMESTAMP,resigned_at TIMESTAMP,resignation_reason TEXT,exit_interview_completed_at TIMESTAMP,
 account_auto_disable_at TIMESTAMP,basic_salary NUMERIC(15,2),hourly_rate NUMERIC(15,2),
 language TEXT,account_deletion_requested_at TIMESTAMP,account_deletion_reason TEXT,account_deletion_reviewed_at TIMESTAMP,account_deletion_reviewed_by TEXT,account_deletion_review_notes TEXT,
 password TEXT,two_factor_secret TEXT,remember_token TEXT
);
INSERT INTO companies VALUES(1),(2);
INSERT INTO users(id,company_id,email,name,nip,phone,address,employment_status,"group",basic_salary,password,two_factor_secret,remember_token) VALUES
 ('legacy-owner',1,'owner@example.test','Owner','OWNER-OLD','','','active','admin',123.45,'old-password','old-2fa','old-token'),
 ('legacy-a',1,'a@example.test','A','DUP','','','active','admin',100.25,'old-password','old-2fa','old-token'),
 ('legacy-b',1,'b@example.test','B','DUP','','','resigned','user',200.50,'old-password','old-2fa','old-token'),
 ('foreign',2,'foreign@example.test','Foreign','FOREIGN','','','active','user',0,'old-password','old-2fa','old-token');
SQL
DATABASE_URL="$target_url" cargo run -q -p paspapan-api --bin migrate
psql "$target_url" -X -q -v ON_ERROR_STOP=1 <<'SQL'
INSERT INTO companies(id,name,slug) VALUES ('64b3a020-5e21-4bad-9805-2692dc60d1f2','Fixture','legacy-user-fixture');
INSERT INTO users(id,email,password_hash,full_name) VALUES ('e7a459b5-64b0-4cb6-b78f-f773d612e1c3','owner@example.test','preserve-existing-hash','Existing Owner');
INSERT INTO company_memberships(company_id,user_id,role) VALUES ('64b3a020-5e21-4bad-9805-2692dc60d1f2','e7a459b5-64b0-4cb6-b78f-f773d612e1c3','owner');
INSERT INTO employee_profiles(company_id,user_id,employee_code) VALUES ('64b3a020-5e21-4bad-9805-2692dc60d1f2','e7a459b5-64b0-4cb6-b78f-f773d612e1c3','OWNER-NEW');
SQL
cat > "$test_dir/mapping.json" <<'JSON'
{"source_label":"fixture","source_company_id":1,"target_company_id":"64b3a020-5e21-4bad-9805-2692dc60d1f2","existing_users":{"legacy-owner":"e7a459b5-64b0-4cb6-b78f-f773d612e1c3"}}
JSON
cargo build -q -p paspapan-api --bin import_legacy_users
export LEGACY_DATABASE_URL="$source_url" MIGRATION_TARGET_DATABASE_URL="$target_url"
importer=target/debug/import_legacy_users
"$importer" "$test_dir/mapping.json" > "$test_dir/dry.json"
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM legacy_user_imports')" = 0
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Generated codes accepted without opt-in' >&2; exit 1; fi
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM users')" = 1
python3 - "$test_dir" <<'PY'
import json,pathlib,sys
p=pathlib.Path(sys.argv[1]); dry=json.loads((p/'dry.json').read_text())
assert dry['source_users']==3 and dry['created']==2 and dry['linked']==1
assert len(dry['proposed_generated_codes'])==2 and dry['privileged_roles_not_promoted']==2
assert not dry['manager_and_organization_mapping_complete'] and not dry['profile_photos_copied']
mapping=json.loads((p/'mapping.json').read_text());mapping['allow_generated_codes']=True
(p/'approved.json').write_text(json.dumps(mapping))
PY
"$importer" "$test_dir/approved.json" --apply > "$test_dir/apply.json"
"$importer" "$test_dir/approved.json" --apply > "$test_dir/retry.json"
python3 - "$test_dir" <<'PY'
import json,pathlib,sys
p=pathlib.Path(sys.argv[1]); a=json.loads((p/'apply.json').read_text()); r=json.loads((p/'retry.json').read_text())
assert len(a['mappings'])==3 and r['already_imported']==3 and a['mappings']==r['mappings']
PY
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM users')" = 3
test "$(psql "$target_url" -X -qAt -c "SELECT count(*) FROM company_memberships WHERE role='employee'")" = 2
test "$(psql "$target_url" -X -qAt -c "SELECT count(*) FROM company_memberships WHERE employment_status='resigned'")" = 1
test "$(psql "$target_url" -X -qAt -c "SELECT password_hash FROM users WHERE email='owner@example.test'")" = 'preserve-existing-hash'
test "$(psql "$target_url" -X -qAt -c "SELECT count(*) FROM users WHERE email IN ('a@example.test','b@example.test') AND password_hash LIKE '\$argon2id\$%'")" = 2
test "$(psql "$target_url" -X -qAt -c "SELECT count(*) FROM legacy_user_imports WHERE source_record ?| array['password','two_factor_secret','remember_token']")" = 0
test "$(psql "$target_url" -X -qAt -c "SELECT source_record->>'basic_salary' FROM legacy_user_imports WHERE source_user_id='legacy-a'")" = '100.25'
test "$(psql "$target_url" -X -qAt -c "SELECT count(*) FROM audit_events WHERE event_type='legacy.users_imported'")" = 1
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "UPDATE users SET phone='changed' WHERE id='legacy-a'"
if "$importer" "$test_dir/approved.json" --apply > /dev/null 2>&1; then echo 'Changed source unexpectedly accepted' >&2; exit 1; fi
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "UPDATE users SET phone='' WHERE id='legacy-a'"
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "DELETE FROM users WHERE id='legacy-b'"
if "$importer" "$test_dir/approved.json" --apply > /dev/null 2>&1; then echo 'Deleted source user unexpectedly accepted' >&2; exit 1; fi
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "INSERT INTO users(id,company_id,email,name,nip,phone,address,employment_status,\"group\",basic_salary,password,two_factor_secret,remember_token) VALUES ('legacy-b',1,'b@example.test','B','DUP','','','resigned','user',200.50,'old-password','old-2fa','old-token')"
psql "$target_url" -X -q -v ON_ERROR_STOP=1 -c "UPDATE users SET full_name='Changed' WHERE email='a@example.test'"
if "$importer" "$test_dir/approved.json" --apply > /dev/null 2>&1; then echo 'Changed target unexpectedly accepted' >&2; exit 1; fi
if LEGACY_DATABASE_URL="$target_url" "$importer" "$test_dir/approved.json" --apply > /dev/null 2>&1; then echo 'Same source and target unexpectedly accepted' >&2; exit 1; fi
echo 'Legacy user import: dry run, generated-code consent, reset-only credentials, role safety, tenant isolation and reconciliation checks passed.'
