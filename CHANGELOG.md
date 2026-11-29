# Changelog

## [6.0.0-beta.1] — 2026-11-29

Rilis beta pertama untuk rewrite PasPapan dengan SvelteKit, Rust/Axum, worker Rust, dan PostgreSQL. Branch utama `main-vps` memakai rewrite; sumber Laravel sebelumnya dipertahankan pada `release/laravel-v5`. Rilis stabil Laravel terakhir adalah `v5.0.2`.

### Tersedia

- Presensi QR/GPS, penjadwalan, pengajuan dan persetujuan, direktori karyawan, RBAC, payroll, dokumen HR, aset, pengumuman, serta sejumlah workspace operasional.
- API Rust dan worker terpisah dari frontend SvelteKit, dengan PostgreSQL dan storage privat.
- Penguatan transaksi POS, integritas presensi, akses ruang kolaborasi dan lampirannya, sesi realtime, serta sinkronisasi perangkat.
- Pemeriksaan baca-saja sumber Laravel dan dry-run kandidat pemetaan akun.

### Batas beta

- Importer dan rekonsiliasi data historis Laravel belum selesai. Simpan database dan lampiran lama sampai migrasi diverifikasi.
- Presensi offline dan antrean klien belum selesai; endpoint mutasi perangkat saat ini hanya mencatat mutasi.
- Mentions, realtime kolaborasi yang lengkap, sebagian pelaporan operasional, dan entitlement POS masih terbuka.
- Provider biometrik/tanda tangan memerlukan konfigurasi dan adapter yang kompatibel; attestation Android/iOS nyata belum disertifikasi.
- Rincian cakupan dan bukti pemeriksaan: [rewrite parity](guides/rewrite-parity.md), [peta migrasi](rust/MAP.md), dan [migrasi data](guides/legacy-data-migration.md).

## Laravel v5.0.2 dan sebelumnya

Riwayat dan artefak rilis Laravel tetap tersedia di [GitHub Releases](https://github.com/RiprLutuk/PasPapan/releases) dan branch [release/laravel-v5](https://github.com/RiprLutuk/PasPapan/tree/release/laravel-v5).
