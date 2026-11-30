# Migration handoff

Read `MAP.md` and `DECISIONS.md` before changing a unit. User import/export is marked done;
operational workspace, collaboration, POS, and offline remain open in the map. On 2026-11-29,
isolated PostgreSQL HTTP tests exposed and verified fixes for POS repeated product quantities and
overflow, attendance import/correction conflict targets, and multi-session attendance decoding.
The complete local integration suite passed; operations smoke includes the new regressions.
These fixes do not certify the remaining workflows or establish Laravel replay parity.

The device sync endpoint was also corrected to retain its cursor on re-registration, reject
cross-user device-key reuse, and recognize identical retries before checking the stale cursor;
reusing an idempotency key for different contents is rejected. This endpoint explicitly reports `status: recorded` and `applied: false`: it records
mutations only and does not implement Laravel's offline attendance processing. A revoked device key cannot be reactivated through registration, and queued media rejects an idempotency key reused with different content.

Collaboration lists and writes now require membership in an unarchived room; room members can
download message attachments through the authenticated file endpoint. The realtime pulse stream
revalidates its session on each pulse and closes after logout or revocation. These fixes do not
complete durable realtime delivery or the remaining offline implementation. Mentions now use explicitly selected active room members, persist with the message, and create one private notification per recipient in the same transaction.

Concurrent check-ins now lock the membership before checking for an open attendance. The HTTP
suite reproduces the prior race with two requests held behind a database lock and checks that
only one succeeds. `migration:plan-users` produces read-only candidate ID mappings and aggregate
conflict counts. User and attendance importers now use explicit tenant mappings, read-only source
snapshots, atomic target transactions, and repeatable reconciliation. User accounts created by
import need password reset; privileged legacy roles are not automatically granted. Duplicate NIPs
require explicit generated-code consent or reviewed overrides.
Its fixture tests cover duplicates, changed/deleted source, changed target, conflicts, timezone,
coordinates, tenant isolation, and rollback. A local Laravel-company-1 import into a synthetic
target reconciled 35 users and 3,540 attendance rows, but 1,011 rows have attachment references and file transfer is not
implemented. Status-only rows are displayed as historical sick/leave/absence, not as approvals.
The actual target tenant/user mapping remains to be confirmed. Manager/organization links, payroll,
other domain and attachment import/reconciliation are incomplete; retain Laravel database/storage.

Validate changes with `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`,
`cargo test --workspace`, `bun run check`, `bun run test:web`, and the isolated API integration
suite described in `guides/rewrite-parity.md`.

POS now records an opening stock baseline and atomic sale/refund stock movements with audit events;
refund locks products in stable order and rejects stock overflow, and receipts correctly convert
cents to rupiah. Existing pre-migration stock movements are not reconstructed. Entitlement rules
and broader inventory/accounting workflows still need explicit implementation and verification.

POS stock adjustment is available through the API and Svelte, with required reason, expected
balance conflict detection, idempotent retries, atomic movement and audit records.

POS checkout now supports idempotent server-side retries and keeps an unconfirmed checkout in
the cashier tab's sessionStorage. Identical concurrent requests create one sale; a reused key
with a different cart or actor is rejected. This does not implement the offline attendance queue.

Collaboration commits now notify all API instances via PostgreSQL LISTEN/NOTIFY. Streams
revalidate the session and active room membership before emitting a content-free change signal;
clients reload stored messages on signals, reconnection, and periodic pulses. Notifications are
best-effort wakeups, not a durable event log, and listener uses one dedicated DB connection per API.

Offline attendance foundation: QR issuance/rotation now keeps SHA-256 token digests and
time-bounded location snapshots, expires them on disable/change, and the worker purges them
72 hours after expiry. A claimed capture timestamp is untrusted; history alone must never
authorize offline attendance. Submission, review/policy, and durable browser queue remain open.

Offline evidence API accepts device-authenticated, idempotent scans with 48-hour claimed capture
window, hashed QR validity and geofence snapshots. Captures remain pending and do not mutate
attendance. Employee and authorized admin lists exist, including the attendance log. Reviewer
decision/application and the durable browser capture queue remain unimplemented.

Offline evidence review now requires attendance-management permission, a note, and a different
reviewer. Accepted evidence creates or closes an eligible attendance under company/membership
locks with payroll and overlap checks; rejected evidence does not change attendance. The capture
time zone is snapshotted when evidence reaches the server. Durable browser capture remains open.

The open scan page can prepare a per-user/tenant device online, queue explicit QR evidence in
IndexedDB, and sync on reconnect. Errors remain visible; success deletes only after server ack.
Authenticated navigation remains network-only, so opening or reloading the app offline is not
yet supported. Offline time and GPS remain claims subject to human review.

A public offline scan shell is now pre-cached for /app/scan and can reopen without caching
authenticated HTML. It uses prepared IndexedDB devices, GPS and BarcodeDetector where available
(or manual QR tokens), and the online scan page later synchronizes the same queue. Device
selection and clock/GPS are unverified claims, and server review remains mandatory.

Offline IndexedDB queue enforces its per-account capacity within a write transaction and applies
late errors only to still-existing items, preventing an acknowledged item from being resurrected
by another tab. Concurrent browser checks exercised 51 writes and conflicting sync outcomes.

POS catalog edit supports optimistic concurrency, duplicate SKU conflict handling and disabling
products. The web checkout submits displayed unit prices; server rejects stale prices atomically.
Historical sale lines remain immutable. Legacy API callers without expected prices remain supported.

Fixed attendance CSV references to removed columns, included status-only legacy records, and
neutralized spreadsheet formulas in direct and scheduled report CSVs. Scheduled CSV fields
are encoded individually rather than concatenated raw. Added POS CSV scoped to tenants and both
report/POS capabilities; POS PDF and scheduled CSV/PDF are available. Worker rechecks schedule state, recipient, tenant, and the creator’s effective POS/report permissions before POS delivery; access-revoked events are skipped with a warning.

PDF generation for API receipts/reports and worker attachments now shares one paginated renderer.
All supplied lines are wrapped and retained; report queries still explicitly cap output at 1,000
rows. A long POS receipt was validated with pdfinfo and text extraction. PDF uses embedded Noto Sans and a Unicode extraction map, which fixes accented Latin text. Font coverage and complex-script shaping remain limited.

Collaboration change events now persist with per-tenant transaction-ordered sequence numbers
for seven days. SSE resumes from Last-Event-ID and checks live membership on replay. Notifications
are wakeups; database polling catches missed wakeups. Clients reload persisted inbox on reconnect,
including if the requested cursor predates retention. The web proxy forwards the replay header.

All scheduled reports now recheck their enabled schedule, creator membership and report access
right before delivery. POS additionally requires POS permission. Pausing and resuming via API/UI
uses optimistic versioning and audit; a share lock makes pause wait for an already in-flight
delivery before returning. Enabling makes a report immediately due.

Report center access alone no longer grants domain-wide exports. API and worker share the report
key-to-capability mapping, and the UI filters available report types. Attendance, payroll, leave,
accounting and POS require their corresponding tenant-wide capability in addition to report access.
Existing custom roles may need appropriate domain grants before deployment.

Accounting balances exclude draft/void journals; reconciliation validates account tenancy,
integer range, and returns the persistent ID on update. Company locks serialize period closure
with manual and commercial posting; new periods cannot overlap. Commercial documents validate
customer tenancy, dates and exact three-decimal quantities; payments are limited to outstanding
invoice/vendor-bill balances and use the actual payment date for journals. Tenant foreign keys
are NOT VALID for historical rows and require a pre-deploy data audit. POS license policy is
provisionally open under tenant RBAC pending product-owner direction.

Optional POS accounting maps cash/transfer/QRIS to explicit asset accounts, sales to income,
and tax to a liability account. Posting and inventory changes commit together; refunds reverse
the original journal even after settings change, and closed periods reject posting or reversal.
Historic and zero-value sales are not backfilled. Inventory valuation and cost of goods sold
are not implemented. Configuration requires both POS management and accounting permissions.
