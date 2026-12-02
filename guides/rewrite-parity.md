# Status rewrite dan pengujian lokal

Matriks ini mencatat workflow rewrite yang terhubung ke BE dan FE beserta batas operasionalnya. Halaman generik `workspace_records` tidak dihitung sebagai parity domain.

| Domain | Implementasi saat ini | Batas operasional dan konfigurasi |
| --- | --- | --- |
| Akun dan RBAC | Login, reset password, profil, sesi, role/grant/deny, izin per domain, pembatasan autentikasi di DB, pemilihan tenant dan rotasi sesi | Pembatasan autentikasi memakai jendela 15 menit; pemilihan tenant terikat sesi |
| Presensi | GPS, QR dinamis, riwayat, pagination/filter server, ekspor CSV lintas halaman, impor JSON dengan dry-run atomik, realisasi koreksi | Ekspor masih disusun di browser per batch; belum streaming jutaan baris. Impor maksimal 200 baris, tidak menimpa data, dan menolak tanggal dengan payroll yang sudah dipublikasikan atau ditutup |
| Shift | Master shift, penugasan, kalender, jadwal pribadi, persetujuan rekan, pertukaran otomatis dengan deteksi jadwal berubah | Pertukaran hanya satu hari dan dua jadwal yang sudah ditetapkan |
| Pengajuan | Tujuh jenis, dua tahap persetujuan, pembatalan, lampiran privat, buku pencairan dan cicilan, WFH terhubung presensi | Buku pembayaran mencatat transaksi eksternal, tidak mentransfer uang. Tidak ada pemotongan kasbon otomatis ke payroll |
| Cuti | Jenis/kuota, pengecualian, reservasi, kalender hari kerja/libur, snapshot hari terpakai, carry-over tahunan yang ditetapkan admin | Carry-over ditetapkan eksplisit; belum transfer otomatis sisa tahun sebelumnya atau kedaluwarsa tengah tahun |
| Operasional | Client, lokasi, proyek dengan penanggung jawab, penugasan task, checklist, dan kunjungan dengan lampiran privat | Pilihan client/lokasi/anggota hanya dari tenant aktif; pelaporan lintas domain masih perlu diperluas |
| Pengumuman | Draft, versi, publikasi/arsip, audiens divisi, jadwal tayang, notifikasi idempoten, tanda baca/jumlah pembaca | Worker harus aktif untuk pengiriman terjadwal tanpa kunjungan pengguna |
| Aset | Inventaris, penugasan/penerimaan/pengembalian, timeline serah terima, valuasi dan depresiasi garis lurus | Depresiasi memakai bulan penuh dan nilai sisa; bukan jurnal akuntansi |
| Payroll | Periode terkunci, aturan berversi, kontribusi/tunjangan/potongan, lembur, prorata, THR, kategori/tarif efektif/progresif, snapshot perhitungan dan rekening, pemetaan/ekspor CSV bank | Tidak ada tarif resmi bawaan. Perusahaan mengonfigurasi tarif/kategori dan menyetujui format bank. Ekspor bukan transfer uang; rekonsiliasi pajak tahunan tidak otomatis |
| Organisasi | Master data, relasi divisi/jabatan dengan foreign key tenant, backfill nama lama, pilihan ID di profil, sinkronisasi nama dan versi saat master diganti | Klien lama dapat mengirim nama yang cocok dengan master; nama baru harus dikonfigurasi dahulu. Referensi nonaktif tetap dapat dipertahankan pada profil lama |
| KPI | Target, bukti, review, bobot, siklus appraisal dan skor gabungan, penutupan sesudah semua target disetujui | Skor capaian dibatasi 100%; bobot dinormalisasi per karyawan/siklus, target belum disetujui bernilai nol |
| Dokumen HR | Template berversi, snapshot variabel terisi, pratinjau/cetak PDF A4 dengan font lokal, penerbitan PDF privat, penolakan, audit/notifikasi, receipt tanda tangan terikat hash | PDF dibuat melalui dialog cetak browser lalu diunggah untuk penerbitan. Tanda tangan sebenarnya memakai provider; dokumen biasa tidak dilabeli bertanda tangan |
| Onboarding/offboarding | Checklist, template reusable dengan snapshot langkah, penutupan terkunci, pemeriksaan aset | Status kerja tetap diubah eksplisit di direktori karyawan |
| Biometrik | Consent, profil privat, tantangan provider bertanda tangan, expiry dan bukti sekali pakai; pendaftaran menolak konfigurasi/bukti yang tidak sah. Provider dinamis dikelola super admin/owner di `/admin/integrations` | Vendor nyata harus mendukung adapter yang dipakai. Kredensial terenkripsi membutuhkan master key server; descriptor browser bukan otorisasi presensi |

Workflow aplikasi pada matriks ini sudah mempunyai implementasi BE dan FE. Integrasi provider mengikuti [kontrak bridge](provider-integrations.md); konfigurasi kosong sengaja tidak mengaktifkan verifikasi. Hal ini tidak berarti seluruh fitur historis Laravel di luar matriks atau migrasi seluruh data legacy telah disertifikasi setara.

## Pemeriksaan penerimaan

- Akun memilih tenant secara eksplisit; perpindahan tenant mematikan token sesi lama, termasuk uji isolasi dan pembatasan autentikasi. Pendaftaran, pembuatan/impor karyawan, dan penerima laporan terjadwal memvalidasi bentuk alamat email ASCII umum sebelum menyimpan; validasi ini tidak membuktikan kepemilikan atau pengiriman email.
- Koreksi disetujui mengubah catatan presensi; tukar shift memerlukan consent rekan dan memperbarui dua penugasan secara atomik.
- Field nominal, durasi lembur, dan jam koreksi hanya diterima pada jenis pengajuan yang sesuai. Durasi lembur tidak boleh melebihi seluruh menit dalam rentang tanggal yang diajukan.
- Koreksi memilih sesi presensi secara eksplisit bila ada beberapa sesi, mempertahankan zona waktunya, dan menolak interval yang bertabrakan dengan sesi lain. Persetujuan menolak bila sesi berubah sejak pengajuan; pengajuan lama tanpa snapshot memerlukan pengajuan ulang bila sesinya ambigu.
- Jam masuk dan pulang koreksi harus membentuk interval valid dan jam pulang harus sudah lewat pada zona waktu yang disimpan; jam yang sama tidak dianggap sesi 24 jam.
- Jam presensi pada ringkasan dan dashboard memakai zona waktu sesi ketika tersedia; sesi terbuka tetap terdeteksi ketika zona waktu perusahaan berubah. Untuk shift lintas tengah malam, batas check-out dihitung pada tanggal akhir shift ditambah grace, termasuk grace yang melewati hari berikutnya, dan ditampilkan pada zona waktu sesi.
- Metrik hadir dan tren kehadiran menghitung karyawan unik per tanggal, sehingga sesi tambahan tidak menggandakan jumlah orang.
- WFH harus disetujui untuk tanggal perusahaan saat ini. GPS tetap disimpan, sedangkan mode kantor memakai QR aktif dan radius lokasi.
- Kalender cuti menghitung hari kerja/libur dan menyimpan snapshot hari terpakai. Perubahan kalender tidak mengubah pemakaian pengajuan lama.
- Pengajuan cuti atau WFH yang masih menunggu atau sudah disetujui tidak boleh bertabrakan tanggalnya untuk karyawan yang sama, termasuk antarjenis cuti. Pengajuan ditolak atau dibatalkan tidak mengunci tanggal.
- Saldo cuti memakai tahun lokal perusahaan. Penurunan kuota bawaan ditolak bila kuota baru lebih kecil daripada reservasi tahun berjalan atau mendatang bagi karyawan tanpa kuota khusus; kuota khusus tetap diperiksa terpisah.
- Pencairan/cicilan menolak pengajuan belum disetujui, pencatatan sendiri, referensi yang dipakai untuk transaksi berbeda dan nominal di atas sisa yang sah.
- Retry pencairan/cicilan dengan referensi, pengguna, pengajuan, jenis, dan jumlah yang sama mengembalikan hasil sukses tanpa menambah catatan; referensi yang sama dengan isi berbeda tetap ditolak.
- Ringkasan kasbon dan reimbursement menampilkan nilai yang disetujui, dicairkan, belum dicairkan, dan sisa pengembalian; nilai dihitung server dan akses dibatasi pemilik atau pengelola payroll.
- Template dokumen membatasi variabel, mengisi data tenant yang tepat dan mempertahankan snapshot setelah template diedit. PDF browser diuji dengan font lokal; teks HTML tidak dieksekusi.
- Payroll menguji batas tarif efektif/progresif, prorata, THR, penghasilan tidak kena pajak, kategori yang tidak lengkap, snapshot berversi, dan rekening ekspor yang tidak berubah sesudah publikasi.
- Periode payroll baru tidak boleh bertabrakan dalam satu perusahaan. THR dan komponen tambahan dimasukkan ke periode terkait; model saat ini belum menyediakan jenis payroll tambahan dengan periode yang sama. Periode lama tidak diubah otomatis.
- Publikasi payroll ditolak selama ada sesi presensi yang masih terbuka dalam periodenya. Check-in dan check-out untuk tanggal yang sudah dikunci payroll ditolak; kasus lama yang sudah terlanjur terkunci perlu ditangani melalui penyesuaian payroll.
- Verifikasi provider diuji dengan receipt lokal bertanda tangan dan penolakan receipt palsu, salah tenant/hash, atau dipakai ulang. Tes protokol tidak menggantikan pengujian sertifikasi vendor.

## Menjalankan lokal

Konfigurasi tetap dipisah di `apps/api/.env` dan `apps/web/.env`. Gunakan database rewrite, bukan database Laravel lama.

```sh
bun run dev:services
```

Frontend: `http://127.0.0.1:4173`. API mengikuti `API_BIND` di `apps/api/.env` (default `127.0.0.1:3000`). `AUTO_MIGRATE=true` menerapkan migrasi saat API mulai.

```sh
cargo fmt --check
cargo clippy --workspace -- -D warnings
cargo test --workspace
bun run check
bun run test:web
bun run build
bun run test:integration
```

Tes integrasi memerlukan API aktif serta database lokal bernama `paspapan_rewrite`. Set `TEST_API_URL` jika port berbeda. Suite membuat fixture perusahaan terisolasi dan membersihkannya sesudah tes. Jangan menjalankannya terhadap production.

Data generik lama tidak dihapus. Konversi data domain perlu mapping eksplisit; judul/deskripsi bebas tidak bisa dianggap mempunyai employee, nominal, tanggal, atau status persetujuan yang sah. Jalankan alat [preflight baca-saja](legacy-data-migration.md) sebelum menyusun batch impor.

## Bukti validasi lokal — 23 November 2026

- Rust: formatting, Clippy seluruh target, dan 30 unit test workspace lulus (termasuk MIME attachment email).
- Frontend: pemeriksaan tipe Svelte tanpa error/warning dan 68 tes web lulus.
- Build adapter Node dan Cloudflare berhasil. SDK wajah masih menghasilkan peringatan ukuran chunk; modul tersebut dimuat sesuai kebutuhan dan tidak dimuat ketika layanan verifikasi nonaktif.
- Integrasi tanpa provider environment: 305 pemeriksaan HTTP operasional; akun/direktori 86 pemeriksaan; isolasi tenant 13 tes negatif; suite pengajuan/RBAC juga lulus.
- Integrasi dengan kunci provider khusus pengujian: 323 pemeriksaan HTTP operasional lulus, termasuk receipt biometrik/tanda tangan, expiry, hash, pencegahan pemakaian ulang, rotasi konfigurasi dan pergantian provider bersamaan dengan pembuatan tantangan. Ini uji kontrak, bukan layanan vendor sungguhan.
- Panel integrasi diuji pada viewport 390 px: simpan/edit berhasil, kredensial tidak diisi kembali, font lokal aktif dan tidak ada overflow. Dua tes preflight migrasi juga lulus; sumber legacy hanya dibaca.
- Browser: edit/simpan rincian payroll berbasis aturan, panel pengaturan bank dan tarif, serta log/impor presensi diuji pada viewport 390 px tanpa overflow. Kanvas desktop pada viewport 1440 px mengisi area konten 1208 px. Font lokal terdeteksi aktif.
- PDF HR: dokumen satu halaman berhasil dihasilkan melalui browser dengan font lokal; placeholder dalam nilai data dan teks HTML tidak dieksekusi sebagai template/kode.
- Workspace finance: accounting balance summary, period close/reconciliation, commercial approval/PDF, POS tax/discount/refund/receipt PDF, pencatatan pergerakan stok dan audit, serta scheduled CSV/PDF attachment telah diuji melalui type-check, Rust test, dan Clippy. Pengujian database end-to-end tetap harus memakai database lokal, bukan production.
- Collaboration: inbox per pengguna, penanda baca, attachment privat, penyebutan anggota aktif dengan notifikasi privat, sinyal SSE lintas instance melalui PostgreSQL, serta jadwal/join meeting tersedia. Sinyal tersimpan berurutan per tenant selama tujuh hari dan dibaca ulang dengan Last-Event-ID; reconnect juga memuat ulang inbox bila riwayat sinyal sudah melewati retensi. Sinyal tidak membawa isi pesan dan hanya dikirim kepada anggota ruang aktif.
- Offline: credential perangkat berumur 30 hari, pencabutan permanen per kunci perangkat, cursor idempoten atomik, respons konflik refresh-then-reapply, serta antrean media tersedia di API. Mutasi generik hanya dicatat (`applied: false`) dan belum menerapkan perubahan domain. Halaman scan yang sudah terbuka dapat menyimpan bukti QR di IndexedDB dan menyinkronkannya ketika online; browser harus disiapkan sebelumnya. Navigasi ulang ke halaman scan saat offline membuka shell publik yang dapat menyimpan bukti untuk perangkat yang sudah disiapkan; tidak menyimpan HTML sesi atau respons API privat. Pemindai kamera bergantung pada BarcodeDetector browser; tersedia input token manual.
- Anti-fraud: akurasi GPS/kecepatan/impossible travel dapat dikonfigurasi, memberi alert reviewer dan menerapkan retensi untuk event yang telah direview. Attestation Android/iOS nyata belum diklaim karena masih membutuhkan aplikasi terdaftar dan kredensial provider.

Tarif pajak/BPJS, format bank dan kredensial vendor tetap menjadi konfigurasi perusahaan. Tidak ada tarif mock atau verifikasi client yang otomatis dianggap sah untuk produksi.

Stok POS lama diberi saldo awal saat migrasi skema; transaksi sebelumnya tidak direka ulang sebagai riwayat pergerakan. Penjualan, retur, dan penyesuaian stok mencatat perubahan secara atomik. Penyesuaian memerlukan alasan, memeriksa saldo yang dilihat pengguna, dan memakai kunci idempoten agar retry tidak menggandakan perubahan.

Checkout POS memakai kunci idempoten untuk mencegah penjualan ganda setelah respons hilang.
Kasir menyimpan transaksi tertunda di sessionStorage tab, terikat akun dan perusahaan, dan
dapat mengirim ulang permintaan yang sama. Penyimpanan tab bukan antrean offline presensi.

QR lokasi baru menyimpan hash dan snapshot geofence sementara sebagai bukti masa berlaku;
worker menghapus bukti 72 jam setelah kedaluwarsa. Jam perangkat tetap merupakan klaim, bukan
bukti terpercaya atau izin otomatis untuk presensi offline.

API bukti presensi offline memeriksa kredensial perangkat, pengulangan, QR, waktu yang diklaim,
dan radius lokasi. Bukti yang lolos hanya menunggu tinjauan; belum mencatat presensi. Reviewer presensi dapat menerima atau menolak dengan catatan. Penerimaan memeriksa tabrakan sesi, memastikan check-out lebih lambat dari check-in, dan memeriksa payroll terkunci sebelum mencatat presensi; antrean browser berlaku untuk halaman scan yang sudah terbuka dan perangkat yang sudah disiapkan.

Katalog POS mendukung perubahan SKU, nama, harga, dan status aktif dengan versi untuk mencegah
timpa edit. Kasir mengirim harga yang ditampilkan; server menolak checkout bila harga berubah.
Receipt lama tetap memakai snapshot harga dan nama saat transaksi. Klien API lama yang tidak
mengirim harga harapan masih memakai harga server terkini.

CSV presensi menggunakan skema kehadiran Rust, menyertakan catatan historis status-only, dan
menggunakan waktu lokal sesuai snapshot zona kehadiran. CSV langsung dan terjadwal menetralkan
teks yang berpotensi menjadi formula spreadsheet. Laporan presensi terjadwal menggunakan
kolom dan sumber yang sama dengan unduhan, termasuk catatan historis tanpa check-in;
PDF presensi juga menyertakan catatan tersebut. CSV POS menyertakan status dan nilai sen
per transaksi, termasuk retur; akses memerlukan izin laporan dan POS. Laporan POS PDF dan jadwal CSV/PDF tersedia; unduhan CSV memuat maksimal 10.000 baris,
CSV terjadwal dan PDF maksimal 1.000 baris. PDF dan receipt berlanjut ke halaman berikutnya sehingga baris yang diambil tidak terpotong pada halaman pertama. Worker memeriksa kembali
status jadwal dan izin laporan pembuatnya sebelum pengiriman semua jenis laporan; POS juga memerlukan izin POS. Jadwal dapat dijeda atau diaktifkan kembali; aktivasi mengantre laporan segera.

Semua laporan mendeteksi jika batas baris terlampaui. Nama file diberi akhiran `-partial`,
PDF menampilkan peringatan, aplikasi memberi tahu pengguna, dan email terjadwal menjelaskan
bahwa lampirannya tidak lengkap. Ini belum menyediakan ekspor seluruh data secara streaming.

PDF menyertakan font Noto Sans dan pemetaan Unicode sehingga teks Latin beraksen dapat
dicetak dan disalin. Cakupan font dan pembentukan aksara kompleks tetap terbatas; karakter
yang tidak tersedia di font tidak dijanjikan tampil dengan benar. Lisensi font disertakan
di `crates/adapters/assets/NotoSans-LICENSE.txt`.

Akses pusat laporan memerlukan `admin.reports.view` dan izin domain yang sesuai untuk setiap
jenis: `admin.attendances.view`, `admin.payroll.view`, `requests.approvals.company`,
`admin.accounting.view`, atau `admin.pos.manage`. Ini berlaku untuk unduhan, jadwal, dan
pengiriman worker; pengguna dengan izin laporan saja perlu diberi izin domain yang relevan.

Laporan keuangan hanya menjumlahkan jurnal posted. Rekonsiliasi hanya menerima akun tenant
sendiri dan menjaga hasil pengurangan tetap dalam rentang integer. Periode akuntansi baru
tidak boleh saling tumpang tindih; penutupan periode diserialkan dengan pembuatan jurnal dan
dokumen komersial. Pembayaran komersial tidak boleh melebihi sisa invoice/tagihan dan jurnal
pembayaran memakai tanggal pembayaran, bukan tanggal invoice.

Mapping jurnal komersial hanya dapat diubah pengguna yang juga memiliki izin kelola
akuntansi; tipe akun dan tenant diperiksa serta perubahan diaudit. Pembayaran invoice atau
tagihan yang sudah berjurnal menggunakan akun piutang/utang dari jurnal asal meskipun
mapping berubah. Jika akun kas aktif belum tersedia, pembayaran tersebut ditolak. Dokumen
yang diterbitkan tanpa jurnal tidak otomatis dibuatkan jurnal pembayaran ketika mapping
diaktifkan belakangan; perlu proses akuntansi terpisah untuk dokumen tersebut.
API pembayaran menerima `idempotency_key` UUID opsional: retry dengan isi dan pengguna yang
sama mengembalikan transaksi awal, sedangkan penggunaan ulang untuk isi berbeda ditolak.
Klien harus menyimpan dan memakai kembali kunci tersebut saat respons belum diketahui;
permintaan lama tanpa kunci tidak memperoleh perlindungan retry otomatis.
Penerbitan dokumen komersial juga menerima kunci idempoten. Formulir menyimpan permintaan
yang belum terkonfirmasi di tab browser agar bisa dikirim ulang tanpa menerbitkan dokumen
atau jurnal kedua; klien lama tanpa kunci tidak mendapatkan perlindungan retry tersebut.
Halaman komersial menampilkan nominal terbayar, sisa, serta 50 pembayaran terbaru dan
status jurnalnya. Permintaan pembayaran yang belum terkonfirmasi disimpan di tab browser,
terikat pada akun dan perusahaan, agar dapat dikirim ulang dengan kunci yang sama.

Saldo laporan dan rekonsiliasi juga menyediakan nilai sen sebagai string `*_exact` agar
browser dapat menampilkan nominal besar tanpa pembulatan integer JavaScript. Field numerik
lama tetap tersedia untuk klien yang sudah ada.

Rekap payroll menyertakan status periode pada unduhan dan laporan terjadwal dalam CSV/PDF.
Periode draft tetap terlihat bagi pengguna berwenang dan harus dibaca sebagai angka sementara.

Jurnal POS bersifat opt-in: perusahaan memilih akun aset untuk setiap metode pembayaran yang
digunakan, akun pendapatan, dan akun kewajiban pajak bila diperlukan. Penjualan dan jurnal
dibuat dalam transaksi database yang sama; retur membalik jurnal asal meskipun pengaturan
berubah. Periode tertutup menolak pencatatan dan retur yang memerlukan jurnal. Penjualan
sebelum fitur diaktifkan dan penjualan bernilai nol tidak dibuatkan jurnal otomatis. Fitur ini
belum menghitung harga pokok penjualan atau nilai persediaan dan bukan rekonstruksi jurnal lama.

Migrasi `0068` dan `0069` menerapkan foreign key lintas tenant untuk data baru dengan
`NOT VALID`: baris historis yang sudah ada tetap perlu diaudit sebelum constraint divalidasi.
Jangan hapus atau mengubah data historis otomatis bila pemeriksaan menemukan konflik.

Pemeriksaan baca-saja sebelum memvalidasi foreign key baru (jalankan pada database rewrite,
bukan database Laravel):

```sql
SELECT 'reconciliation_account' AS check_name, count(*) AS conflicts
FROM accounting_reconciliations r
LEFT JOIN accounting_accounts a ON a.id=r.account_id AND a.company_id=r.company_id
WHERE a.id IS NULL
UNION ALL
SELECT 'document_customer', count(*)
FROM commercial_documents d
LEFT JOIN commercial_customers c ON c.id=d.counterparty_id AND c.company_id=d.company_id
WHERE d.counterparty_id IS NOT NULL AND c.id IS NULL
UNION ALL
SELECT 'payment_document', count(*)
FROM commercial_payments p
LEFT JOIN commercial_documents d ON d.id=p.document_id AND d.company_id=p.company_id
WHERE d.id IS NULL;
```

Tinjau setiap konflik sebelum menjalankan `VALIDATE CONSTRAINT`; migrasi tidak memperbaiki
atau menghapus baris yang sudah ada.
