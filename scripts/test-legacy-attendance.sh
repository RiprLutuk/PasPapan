#!/usr/bin/env bash
# Runs only against disposable databases in a private temporary PostgreSQL cluster.
set -euo pipefail
test_dir=$(mktemp -d "${TMPDIR:-/tmp}/paspapan-legacy-attendance.XXXXXX")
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
CREATE TABLE users(id TEXT PRIMARY KEY, company_id BIGINT NOT NULL);
CREATE TABLE attendances(id BIGINT PRIMARY KEY,user_id TEXT NOT NULL,date DATE,time_in TIMESTAMP,time_out TIMESTAMP,status TEXT NOT NULL,photo TEXT,attachment TEXT,note TEXT);
INSERT INTO companies VALUES (1), (2);
INSERT INTO users VALUES ('source-u1',1), ('foreign-u1',2);
INSERT INTO attendances VALUES
 (1,'source-u1','2026-01-01','2026-01-01 08:00','2026-01-01 16:00','present',NULL,NULL,'first'),
 (2,'source-u1','2026-01-01','2026-01-01 17:00','2026-01-01 20:00','late','photo.jpg',NULL,'second'),
 (3,'source-u1','2026-01-02',NULL,NULL,'sick',NULL,'certificate.pdf','sick'),
 (4,'foreign-u1','2026-01-01','2026-01-01 08:00','2026-01-01 16:00','present',NULL,NULL,'foreign');
ALTER TABLE attendances ADD COLUMN latitude_in DOUBLE PRECISION, ADD COLUMN longitude_in DOUBLE PRECISION, ADD COLUMN latitude_out DOUBLE PRECISION, ADD COLUMN longitude_out DOUBLE PRECISION;
UPDATE attendances SET latitude_in=-6.2,longitude_in=106.8,latitude_out=-6.21,longitude_out=106.81 WHERE id=1;
SQL
DATABASE_URL="$target_url" cargo run -q -p paspapan-api --bin migrate
psql "$target_url" -X -q -v ON_ERROR_STOP=1 <<'SQL'
INSERT INTO companies(id,name,slug) VALUES ('64b3a020-5e21-4bad-9805-2692dc60d1f2','Fixture','legacy-fixture');
INSERT INTO users(id,email,password_hash,full_name) VALUES ('e7a459b5-64b0-4cb6-b78f-f773d612e1c3','fixture@example.test','disabled','Fixture');
INSERT INTO company_memberships(company_id,user_id,role) VALUES ('64b3a020-5e21-4bad-9805-2692dc60d1f2','e7a459b5-64b0-4cb6-b78f-f773d612e1c3','employee');
SQL
cat > "$test_dir/mapping.json" <<'JSON'
{"source_label":"fixture","source_company_id":1,"target_company_id":"64b3a020-5e21-4bad-9805-2692dc60d1f2","source_timezone":"Asia/Jakarta","users":{"source-u1":"e7a459b5-64b0-4cb6-b78f-f773d612e1c3"}}
JSON
cargo build -q -p paspapan-api --bin import_legacy_attendance
export LEGACY_DATABASE_URL="$source_url" MIGRATION_TARGET_DATABASE_URL="$target_url"
importer=target/debug/import_legacy_attendance
"$importer" "$test_dir/mapping.json" > "$test_dir/dry.json"
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM legacy_attendance_imports')" = 0
"$importer" "$test_dir/mapping.json" --apply > "$test_dir/apply.json"
"$importer" "$test_dir/mapping.json" --apply > "$test_dir/retry.json"
python3 - "$test_dir" <<'PY'
import json, pathlib, sys
p=pathlib.Path(sys.argv[1])
dry=json.loads((p/'dry.json').read_text())
applied=json.loads((p/'apply.json').read_text())
retry=json.loads((p/'retry.json').read_text())
assert dry['mode']=='dry_run' and dry['source_rows']==3
assert applied['native_attendance']==2 and applied['status_only_needs_review']==1
assert applied['rows_with_attachment_references']==2 and not applied['attachments_copied']
assert retry['already_imported']==3
PY
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM attendances')" = 2
test "$(psql "$target_url" -X -qAt -c "SELECT count(*) FROM audit_events WHERE event_type='legacy.attendance_imported'")" = 1
test "$(psql "$target_url" -X -qAt -c 'SELECT string_agg(session_index::text, $q$,$q$ ORDER BY session_index) FROM attendances')" = '1,2'
test "$(psql "$target_url" -X -qAt -c "SELECT to_char(checked_in_at AT TIME ZONE 'UTC','HH24:MI') FROM attendances WHERE session_index=1")" = '01:00'
test "$(psql "$target_url" -X -qAt -c 'SELECT check_in_latitude::text FROM attendances WHERE session_index=1')" = '-6.2'
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "UPDATE attendances SET note='changed' WHERE id=2"
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Changed source unexpectedly accepted' >&2; exit 1; fi
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM legacy_attendance_imports')" = 3
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "UPDATE attendances SET note='second' WHERE id=2"
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c 'DELETE FROM attendances WHERE id=3'
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Deleted source row unexpectedly accepted' >&2; exit 1; fi
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "INSERT INTO attendances(id,user_id,date,time_in,time_out,status,photo,attachment,note) VALUES (3,'source-u1','2026-01-02',NULL,NULL,'sick',NULL,'certificate.pdf','sick')"
psql "$target_url" -X -q -v ON_ERROR_STOP=1 -c "UPDATE attendances SET checked_in_at=checked_in_at+interval '1 minute' WHERE session_index=1"
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Changed target unexpectedly accepted' >&2; exit 1; fi
psql "$target_url" -X -q -v ON_ERROR_STOP=1 -c "UPDATE attendances SET checked_in_at=checked_in_at-interval '1 minute' WHERE session_index=1"
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "INSERT INTO attendances(id,user_id,date,time_in,time_out,status,photo,attachment,note) VALUES(5,'source-u1','2026-01-01','2026-01-01 07:00','2026-01-01 07:30','present',NULL,NULL,'older session')"
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Out-of-order session unexpectedly accepted' >&2; exit 1; fi
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c 'DELETE FROM attendances WHERE id=5'
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "INSERT INTO attendances(id,user_id,date,time_in,time_out,status,photo,attachment,note) VALUES(5,'source-u1','2026-01-03','2026-01-03 08:00','2026-01-03 16:00','present',NULL,NULL,'valid'),(6,'source-u1','2026-01-04',NULL,NULL,'unknown',NULL,NULL,'invalid')"
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Invalid batch unexpectedly accepted' >&2; exit 1; fi
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM legacy_attendance_imports')" = 3
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c 'DELETE FROM attendances WHERE id IN (5,6)'
psql "$source_url" -X -q -v ON_ERROR_STOP=1 -c "INSERT INTO attendances(id,user_id,date,time_in,time_out,status,photo,attachment,note) VALUES(5,'source-u1','2026-01-04','2026-01-04 08:00','2026-01-04 16:00','present',NULL,NULL,'collision')"
psql "$target_url" -X -q -v ON_ERROR_STOP=1 -c "INSERT INTO attendances(id,company_id,user_id,attendance_date,checked_in_at) VALUES ('8ad5a7d5-f199-4c8a-a769-fd6d122d6e68','64b3a020-5e21-4bad-9805-2692dc60d1f2','e7a459b5-64b0-4cb6-b78f-f773d612e1c3','2026-01-04','2026-01-04 01:00+00')"
if "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Existing unrelated attendance unexpectedly accepted' >&2; exit 1; fi
test "$(psql "$target_url" -X -qAt -c 'SELECT count(*) FROM legacy_attendance_imports')" = 3
if LEGACY_DATABASE_URL="$target_url" "$importer" "$test_dir/mapping.json" --apply > /dev/null 2>&1; then echo 'Same source and target unexpectedly accepted' >&2; exit 1; fi
echo 'Legacy attendance import: dry run, tenant isolation, timezone, multi-session, retry and reconciliation checks passed.'
