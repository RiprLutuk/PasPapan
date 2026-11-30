# Pemeriksaan migrasi data Laravel

`migration:preflight` memeriksa sumber PostgreSQL dalam mode baca-saja, tanpa menampilkan password, hash, rekening, atau data personal. Semua query dibatasi perusahaan yang dipilih. Koneksi diberi `default_transaction_read_only=on` dan batas waktu query. Tidak ada opsi apply pada perintah ini.

Simpan `LEGACY_DATABASE_URL` dalam environment operator atau file environment privat yang diabaikan Git. Jangan memasukkan URL berkredensial ke argumen perintah atau chat.

```sh
bun run migration:preflight --company-id 1
bun test scripts/legacy-preflight.test.ts
```

Laporan memuat jumlah data, hambatan pemetaan dan kebutuhan rekonsiliasi. Pemeriksaan lokal pada `absensi_pg17`, perusahaan 1, menemukan 35 akun, 3.540 presensi, 37 payroll, 6 reimbursement dan 0 jadwal. Sumber tidak diubah.

Untuk menyiapkan pemetaan akun, tetapkan `MIGRATION_TARGET_DATABASE_URL` pada environment privat
dan jalankan:

```sh
bun run migration:plan-users --company-id 1 --target-company-id <uuid-tenant-tujuan>
```

Perintah ini membaca kedua database dalam transaksi read-only, menampilkan jumlah dan kandidat
pasangan ID tanpa nama, email, password, atau hash, dan tidak mengimpor data. Kandidat hanya
dibuat jika email dan NIP cocok secara unik dengan akun dalam tenant tujuan. Email yang sudah
dipakai di tenant lain, kode yang bentrok, atau sumber yang tidak lengkap dihitung sebagai
konflik. Kedua database dibaca pada waktu terpisah: jalankan ulang setelah perubahan dan jangan
memperlakukan hasil sebagai snapshot atomik atau persetujuan impor. Lindungi laporan karena ID
tetap dapat dihubungkan ke data internal.

Sebelum menerapkan importer, tentukan:

- Tenant tujuan dan mapping ID lama ke UUID baru yang tersimpan dalam batch/jurnal agar retry idempoten.
- Akun pemilik tujuan secara eksplisit; tidak semua role lama dipromosikan otomatis.
- Alur reset password untuk akun baru. Session, token reset, API token, hash password dan bukti biometrik lama tidak dipindahkan sebagai autentikasi sah.
- Kebijakan enam payroll yang memiliki pecahan rupiah, sementara kalkulasi baru memakai rupiah penuh. Jangan membulatkan diam-diam atau mengubah slip terpublikasi.
- Pemetaan nama bank lama ke kode bank yang digunakan pada format ekspor perusahaan.
- Pemindahan lampiran/foto ke penyimpanan privat dengan manifest dan checksum, serta rekonsiliasi jumlah per perusahaan.

## Impor akun terpetakan

Importer akun tersedia setelah migrasi rewrite `0053_legacy_users.sql` diterapkan. Tenant tujuan
dan owner-nya harus sudah ada; importer tidak membuat owner atau mempromosikan role lama. Gunakan
file mapping privat, misalnya:

```json
{
  "source_label": "laravel_lokal",
  "source_company_id": 1,
  "target_company_id": "00000000-0000-4000-8000-000000000001",
  "existing_users": {},
  "employee_codes": {},
  "allow_generated_codes": false
}
```

`existing_users` opsional berisi pasangan ID pengguna Laravel ke UUID anggota tenant tujuan yang
sudah ada dan emailnya cocok; data dan role akun tersebut tidak ditimpa. Akun lain dibuat sebagai
`employee` dengan password acak yang tidak diketahui siapa pun: pengguna aktif harus menjalankan
reset password melalui email yang sudah dikonfigurasi. Status nonaktif/resign dipertahankan dan
tidak dapat reset sampai diaktifkan secara eksplisit. Role admin/superadmin Laravel tidak otomatis
dipromosikan; owner meninjau hak akses setelah migrasi. `employee_codes` opsional menetapkan kode
unik per ID pengguna sumber.

Jika NIP kosong, terlalu panjang, atau duplikat, dry-run mengusulkan kode deterministik `LEGACY-*`
dan mempertahankan NIP asli dalam snapshot privat. Importer hanya menerapkan kode tersebut ketika
`allow_generated_codes` disetel `true` secara eksplisit; alternatifnya isi `employee_codes` untuk
setiap akun yang perlu diperbaiki. Pada sumber lokal perusahaan 1 terdapat lima kelompok NIP
duplikat yang melibatkan 21 dari 35 akun. Jangan menganggap kode usulan sebagai NIP yang benar.

```sh
umask 077
cargo run -p paspapan-api --bin import_legacy_users -- /path/privat/pemetaan-akun.json > /path/privat/preview-akun.json
# Setelah tenant, owner, email, role, kode usulan, backup, dan pengiriman reset ditinjau:
cargo run -p paspapan-api --bin import_legacy_users -- /path/privat/pemetaan-akun.json --apply > /path/privat/hasil-akun.json
```

Kedua URL database dibaca dari `LEGACY_DATABASE_URL` dan `MIGRATION_TARGET_DATABASE_URL`. Hasil
`--apply` memuat `mappings` berisi ID sumber dan UUID tujuan; lindungi file tersebut. Dry-run
tidak mengeluarkan UUID yang belum tersimpan. Import menggunakan snapshot sumber read-only dan
transaksi target atomik; retry mempertahankan UUID dan menolak perubahan sumber atau profil tujuan
yang belum direkonsiliasi. Snapshot memakai daftar field eksplisit tanpa hash password, token,
secret 2FA, atau recovery code. Snapshot tetap mengandung data pribadi dan rekening lama; batasi
akses database serta backup. Rekening ini tidak otomatis menjadi rekening payroll yang dipercaya.
Relasi atasan, divisi/jabatan, foto profil, dan domain lain belum dipetakan atau direkonsiliasi.
Sumber lokal perusahaan 1 memiliki 28 relasi atasan (tiga menunjuk pengguna di luar perusahaan
sumber), serta masing-masing 33 relasi divisi dan jabatan. Tiga relasi lintas perusahaan tidak
boleh dipindah otomatis melewati batas tenant; perlu ditinjau dengan pemilik data.

## Impor presensi terpetakan

Importer presensi tersedia setelah migrasi skema rewrite `0052_legacy_attendance.sql` diterapkan.
Siapkan file JSON privat berisi pemetaan yang sudah ditinjau; `source_label` harus stabil dan unik
untuk sumber tersebut. Setiap karyawan yang memiliki presensi harus dipetakan satu-ke-satu ke
anggota tenant tujuan. Jangan membuat mapping otomatis dari nama yang sama.

```json
{
  "source_label": "laravel_lokal",
  "source_company_id": 1,
  "target_company_id": "00000000-0000-4000-8000-000000000001",
  "source_timezone": "Asia/Jakarta",
  "users": {
    "ULID_KARYAWAN_LAMA": "00000000-0000-4000-8000-000000000002"
  }
}
```

Setelah impor akun berhasil, field `mappings` pada hasil akun dapat dipakai sebagai field `users`
di file mapping presensi, bersama `source_label`, `source_company_id`, dan `target_company_id`
yang sama serta `source_timezone` yang diverifikasi. Jangan gunakan hasil dry-run sebagai mapping.

Atur `LEGACY_DATABASE_URL` dan `MIGRATION_TARGET_DATABASE_URL` melalui environment privat, lalu
jalankan tanpa `--apply` untuk dry-run. URL tidak boleh ditulis ke file mapping atau log.

```sh
cargo run -p paspapan-api --bin import_legacy_attendance -- /path/privat/pemetaan.json
# Sesudah memeriksa hasil, backup, identitas tenant, dan konflik:
cargo run -p paspapan-api --bin import_legacy_attendance -- /path/privat/pemetaan.json --apply
```

Sumber dibaca dalam transaksi read-only dengan snapshot konsisten; target memakai satu transaksi,
penguncian tenant dan anggota, serta rollback penuh saat ada konflik. Baris `present`/`late` yang
memiliki waktu menjadi presensi native dengan zona waktu sumber yang dipilih dan koordinat yang
valid; beberapa sesi pada tanggal sama tetap terpisah. Catatan `sick`, `excused`, dan `absent`
tanpa waktu disimpan sebagai catatan historis tersendiri dan ditampilkan pada riwayat karyawan
serta log admin. Catatan itu tidak otomatis dianggap sebagai pengajuan cuti yang disetujui.
Snapshot JSON sumber disimpan untuk rekonsiliasi di database privat tenant dan dapat mengandung
data pribadi, sehingga backup dan akses database perlu perlindungan yang sama seperti data HR.

Retry aman untuk data identik. Perubahan atau penghapusan baris sumber, perubahan presensi target,
mapping yang berubah, dan tabrakan presensi target menghasilkan error yang harus ditinjau; importer
tidak menimpa data tersebut. Audit mencatat jumlah per batch tanpa menyimpan nama atau isi catatan.
Rerun setelah sumber dibekukan dan pastikan semua baris dilaporkan `already_imported`; kedua database
tidak memiliki snapshot bersama, sehingga freeze dan rekonsiliasi final tetap diperlukan.

Import ini **belum menyalin file**. `rows_with_attachment_references` adalah jumlah baris dengan
referensi, bukan jumlah file yang berhasil dipindah; `attachments_copied` tetap `false`. Pada
dry-run lokal perusahaan 1, dari 3.540 baris, 2.522 memiliki waktu, 1.018 berupa status tanpa waktu,
dan 1.011 memiliki referensi lampiran. Dari referensi tersebut, 1.009 baris menunjuk URL
`via.placeholder.com` dan dua menunjuk referensi relatif; direktori storage lokal yang diperiksa
tidak berisi file lampiran. Referensi placeholder tidak boleh dianggap sebagai bukti file yang
berhasil dipindah, dan referensi relatif perlu dicari pada sumber storage sebenarnya. Relasi
organisasi, file, dan domain lain masih memerlukan
importer dan rekonsiliasi masing-masing. Jangan hapus database atau storage Laravel berdasarkan
hasil presensi saja.

Tes importer pada database PostgreSQL sementara yang dibuat dan dihapus oleh tes:

```sh
bash scripts/test-legacy-attendance.sh
bash scripts/test-legacy-users.sh
```

### Arsip payroll

Setelah mapping pengguna ditinjau, gunakan mapping yang sama dengan importer presensi tanpa
`source_timezone` untuk `import_legacy_payroll`. Jalankan tanpa `--apply` terlebih dahulu,
lalu gunakan `--apply` hanya untuk tenant yang sudah dipastikan. Importer menyimpan arsip
terpisah, mempertahankan desimal dan detail JSON sumber, serta menolak perubahan atau
penghapusan sumber saat rekonsiliasi. Arsip tidak menjadi payroll aktif atau ekspor bank.
Data finansial ini sensitif. Arsip dapat dilihat sesuai hak akses payroll; keberhasilan import tidak membuktikan
seluruh domain Laravel telah dimigrasi.

```sh
cargo run -p paspapan-api --bin import_legacy_payroll -- /path/privat/pemetaan.json
bash scripts/test-legacy-payroll.sh
```
