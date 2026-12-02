# PasPapan migration map

Laravel is read-only evidence. The production target is `apps/api` (Axum), `apps/worker`, and
`apps/web` (SvelteKit). A unit is done only when its Rust/Svelte workflow is implemented and the
corresponding API and web checks pass.

## Completed foundation

- Authentication, tenant sessions, RBAC, employee directory, attendance, shift scheduling,
  requests/approvals, leave, payroll, announcements, assets, organization, performance, HR
  documents/checklists, provider verification, mail, storage, and audit trail.
- Legacy URLs with a concrete rewrite destination redirect server-side to that destination.
- `admin/activity-logs` is a native Svelte workspace backed by `GET /v1/admin/activity-logs`.

## Open units

| Wave | Unit | Legacy evidence | State | Completion proof |
| --- | --- | --- | --- | --- |
| 0 | Historical data migration | `guides/legacy-data-migration.md` | in progress | Transactional user and attendance importers support explicit tenant mapping and repeatable reconciliation. Tests against a synthetic target covered 35 local users and 3,540 attendance rows. Manager/organization links, payroll, attachments, other domains, the actual target tenant and final reconciliation remain |
| 1 | User import/export | `routes/web/admin/import-export.php` | done | Typed CSV preview, dry-run, atomic Rust import, audit/outbox, API + UI checks |
| 1 | Operational workspace | `app/Livewire/Admin/OperationalWorkspace.php` | in progress | Projects, tasks, checklists, client/location registry, field visits and private evidence are native; project client, location and manager plus task assignee are selectable from active tenant records; cross-domain reporting remains incremental |
| 1 | Collaboration | `app/Livewire/Admin/CollaborationWorkspace.php`, `app/Livewire/User/CollaborationInbox.php` | in progress | Tenant rooms, members, private attachments, user unread/read inbox, SSE pulse refresh, meeting schedule/join links, and email-safe views exist; PostgreSQL-backed tenant-ordered event replay, current membership checks, reconnect reload, and 7-day retention exist; expanded browser E2E remains |
| 1 | Custom forms | `app/Livewire/Admin/CustomFormManager.php`, `app/Livewire/User/MyCustomForms.php` | done | Versioned editable schemas, review/state lifecycle, Operations task automation, and owned private upload fields are implemented in API and both admin/user UI |
| 2 | Accounting | `app/Livewire/Admin/AccountingWorkspace.php` | done | Tenant chart of accounts, balanced journals, period close, reconciliation, ledger CSV/PDF, and financial-balance summary UI are native |
| 2 | Reporting/export | `routes/web/admin/reports.php` | done | Attendance/payroll/leave/accounting CSV/PDF and recurring schedules are native; the worker attaches the requested export to scheduled email |
| 3 | Toko POS | `app/Livewire/Admin/TokoPosAddon.Source.php` | in progress | Products, stock, multi-item checkout, discount/tax, refund, and server-generated receipt PDF are native; tenant RBAC is enforced; enterprise license policy remains a provisional product decision |
| 3 | Commercial workspace | `app/Livewire/Admin/CommercialWorkspace.php` | done | Customer, quote/invoice/vendor bill, payments, ledger bridge, approval note, and server-generated document PDF are native |
| 3 | Device/offline API | `routes/api.php`, `app/Services/Attendance/OfflineAttendanceSyncService.php` | in progress | Device registration and a durable IndexedDB queue now submit QR evidence for review. Accepted evidence creates or closes attendance subject to authorization, conflict and payroll checks. Offline shell and reconnection sync are implemented; expand cross-device and browser end-to-end coverage |

## Explicitly out of scope until a unit is complete

- `workspace_records` is transitional only. It must not be presented as an equivalent accounting,
  collaboration, operations, form, commercial, or Toko POS implementation.
- No Laravel controller, Livewire component, or Laravel database write is used by the rewrite.

## Current checkpoint

The remaining implementation gaps are intentionally explicit: POS enterprise license policy decision,
broader offline attendance edge-case verification, browser E2E, and platform-backed
Android/iOS attestation. The last item requires registered mobile applications and vendor credentials;
it must not be simulated by a browser-provided flag.
