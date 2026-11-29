# Migration handoff

Read `MAP.md` and `DECISIONS.md` before changing a unit. User import/export is marked done;
operational workspace, collaboration, POS, and offline remain open in the map. On 2026-11-29,
isolated PostgreSQL HTTP tests exposed and verified fixes for POS repeated product quantities and
overflow, attendance import/correction conflict targets, and multi-session attendance decoding.
The complete local integration suite passed; operations smoke includes the new regressions.
These fixes do not certify the remaining workflows or establish Laravel replay parity.

The device sync endpoint was also corrected to retain its cursor on re-registration, reject
cross-user device-key reuse, and recognize identical retries before checking the stale cursor;
reusing an idempotency key for different contents is rejected. This endpoint currently records
mutations only and does not implement Laravel's offline attendance processing.

Collaboration lists and writes now require membership in an unarchived room; room members can
download message attachments through the authenticated file endpoint. The realtime pulse stream
revalidates its session on each pulse and closes after logout or revocation. These fixes do not
complete mentions, durable realtime delivery, or the remaining offline implementation.

Concurrent check-ins now lock the membership before checking for an open attendance. The HTTP
suite reproduces the prior race with two requests held behind a database lock and checks that
only one succeeds. Legacy data migration still has a read-only preflight only: no importer or
reconciliation has been completed, so retaining the legacy data source remains necessary.
`migration:plan-users` now produces read-only candidate ID mappings and aggregate conflict counts
from separately selected source and target tenants. It does not create accounts or migrate other
data; its tests include ambiguous identifiers and cross-tenant email conflicts.

Validate changes with `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`,
`cargo test --workspace`, `bun run check`, `bun run test:web`, and the isolated API integration
suite described in `guides/rewrite-parity.md`.
