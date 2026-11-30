# Release checklist — Rust + SvelteKit

Gunakan checklist ini untuk setiap rilis. Status beta tidak berarti semua data atau fitur Laravel telah dimigrasikan.

## Validasi

- [ ] `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, dan `cargo test --workspace` lulus.
- [ ] `bun run check`, `bun run test:web`, `bun run build`, dan `ADAPTER=cloudflare bun run build` lulus.
- [ ] Tes integrasi dijalankan pada database rewrite lokal terisolasi; hasil dan batas provider dicatat.
- [ ] `bun run test:migration` lulus dengan PostgreSQL sementara untuk importer akun dan presensi.
- [ ] Batas yang belum selesai di `rust/MAP.md` dan `guides/rewrite-parity.md` ditinjau.

## Deployment

- [ ] Backup database, storage, dan konfigurasi privat diverifikasi; migrasi dicoba pada salinan sebelum production.
- [ ] API dan worker berasal dari commit yang sama dan memakai storage serta konfigurasi production yang benar.
- [ ] Frontend Pages dibangun dengan adapter Cloudflare; branch produksi Pages saat ini `rewrite/svelte-rust`.
- [ ] Health API, halaman login, guard sesi, dan alur pengguna terpilih diverifikasi setelah deployment.
- [ ] Rencana rollback memperhitungkan kompatibilitas skema dan menjaga data yang dibuat setelah backup.

## Sebelum melepas Laravel

- [ ] Importer dan rekonsiliasi pengguna, presensi, payroll, lampiran, dan data lain yang diperlukan selesai serta diverifikasi.
- [ ] Pemilik layanan menerima batas fitur dan integrasi yang tersisa; backup lama masih dapat dipulihkan.
