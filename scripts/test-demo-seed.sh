#!/usr/bin/env bash
# Destructive seed tests run only in a disposable private PostgreSQL cluster.
set -euo pipefail
test_dir=$(mktemp -d "${TMPDIR:-/tmp}/paspapan-seed-test.XXXXXX")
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
createdb -h 127.0.0.1 -p "$test_port" paspapan_rewrite
database="postgresql://$(id -un)@127.0.0.1:$test_port/paspapan_rewrite"
DATABASE_URL="$database" cargo run -q -p paspapan-api --bin migrate
psql "$database" -X -q -v ON_ERROR_STOP=1 <<'SQL'
INSERT INTO companies(id,name,slug) VALUES ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','Other tenant','other-tenant');
INSERT INTO users(id,email,password_hash,full_name) VALUES ('bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb','other@local.test','hash','Other user');
INSERT INTO company_memberships(company_id,user_id,role) VALUES ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb','owner');
SQL
DATABASE_URL="$database" cargo run -q -p paspapan-api --bin seed_local >/dev/null
# Historical cross-tenant references must not be nullified by recreating demo users.
psql "$database" -X -q -v ON_ERROR_STOP=1 -c "INSERT INTO audit_events(id,company_id,actor_id,event_type,subject_type) VALUES ('cccccccc-cccc-4ccc-8ccc-cccccccccccc','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','d0000000-0000-4000-8000-000000000011','fixture','user')"
DATABASE_URL="$database" cargo run -q -p paspapan-api --bin seed_local >/dev/null
audit_actor=$(psql "$database" -X -Atqc "SELECT actor_id FROM audit_events WHERE id='cccccccc-cccc-4ccc-8ccc-cccccccccccc'")
test "$audit_actor" = 'd0000000-0000-4000-8000-000000000011'
preserved=$(psql "$database" -X -Atqc "SELECT count(*) FROM users u JOIN company_memberships m ON m.user_id=u.id WHERE u.email='other@local.test' AND m.company_id='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'")
test "$preserved" = 1
psql "$database" -X -q -v ON_ERROR_STOP=1 -c "INSERT INTO company_memberships(company_id,user_id,role) VALUES ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','d0000000-0000-4000-8000-000000000011','employee')"
if DATABASE_URL="$database" cargo run -q -p paspapan-api --bin seed_local >"$test_dir/failure.log" 2>&1; then
  echo 'Seed unexpectedly reset a shared account' >&2
  exit 1
fi
state=$(psql "$database" -X -Atqc "SELECT (SELECT count(*) FROM companies WHERE slug='local-demo'),(SELECT count(*) FROM company_memberships WHERE user_id='d0000000-0000-4000-8000-000000000011'),(SELECT count(*) FROM users WHERE email='other@local.test')")
test "$state" = '1|2|1'
printf 'Demo seed: repeatable reset, other-tenant account preservation and shared-account rollback passed.\n'
