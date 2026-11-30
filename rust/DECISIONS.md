# Migration decisions

## ADR-001: Rust/Svelte owns all new runtime behavior

Status: accepted (2026-11-22)

Laravel is retained only as read-only behavior and data evidence. New production behavior is
implemented in Axum, PostgreSQL, the worker, and SvelteKit.

## ADR-002: Preserve old URLs only as server-side compatibility redirects

Status: accepted (2026-11-22)

An old URL redirects only to a concrete Svelte workflow with equivalent ownership and permission.
Unknown URLs remain 404. A generic workspace must not be used to imply feature parity.

## ADR-003: One bounded context at a time

Status: accepted (2026-11-22)

Each remaining Laravel domain gets typed Rust persistence, tenant-scoped API endpoints,
authorization, Svelte screens, and tests before the next unit begins. Generic JSON records are
not a replacement for a domain model.

## ADR-004: Improve legacy workflows while preserving historical evidence

Status: accepted (2026-11-29)

Laravel supplies historical data and evidence of user needs, not a mandate to reproduce defects,
unnecessary complexity, or slow implementation. The rewrite may simplify workflows and correct
faulty rules. Migration must preserve the original meaning and exact historical financial values,
make intentional behavioral differences explicit, and verify reconciliation before retiring data.

## ADR-005: POS authorization during the rewrite

Status: provisional (2026-11-30)

The rewrite keeps POS available to tenant members with `admin.pos.manage`; reports also require
`admin.reports.view`. Legacy enterprise license enforcement is not replicated without an
agreed license issuer and verification policy. This provisional behavior preserves current
rewrite access and may be changed if the product owner chooses enterprise licensing.
