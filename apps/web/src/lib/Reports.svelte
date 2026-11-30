<script lang="ts">
	import { onMount } from 'svelte';
	import { request } from './api';
	import { workSession } from './session';
	const session=workSession();
	import { AlertBanner, PageHeader } from './ui';
	let reports=$derived([
		{permission:'admin.attendances.view',key:'attendance',title:'Presensi',description:'Check-in, check-out, dan status presensi hingga 10.000 baris terbaru.',path:'/v1/reports/attendance.csv',file:'attendance-report.csv'},
		{permission:'admin.payroll.view',key:'payroll',title:'Payroll',description:'Rekap gaji bersih dan status periode; draf belum dipublikasikan.',path:'/v1/reports/payroll.csv',file:'payroll-report.csv'},
		{permission:'requests.approvals.company',key:'leave',title:'Cuti',description:'Riwayat pengajuan cuti, tanggal, status, dan alasan.',path:'/v1/reports/leave.csv',file:'leave-report.csv'},
		{permission:'admin.accounting.view',key:'accounting',title:'Buku besar',description:'Jurnal yang sudah dibukukan beserta akun debit dan kredit.',path:'/v1/reports/accounting.csv',file:'accounting-ledger.csv'},
		...(session.current?.capabilities.includes('admin.pos.manage')?[{permission:'admin.pos.manage',key:'pos',title:'Penjualan POS',description:'Transaksi dan status retur; CSV unduhan maksimal 10.000 baris, CSV terjadwal 1.000 baris, PDF maksimal 1.000 baris.',path:'/v1/reports/pos.csv',file:'pos-sales.csv'}]:[])
	].filter(report=>session.current?.capabilities.includes(report.permission)));
	type Schedule={id:string;report_key:string;format:string;frequency:string;recipient_email:string;is_active:boolean;version:number};
	let scheduleLoading=$state(true),scheduleLoaded=$state(false);
	let downloading=$state(''),error=$state(''),notice=$state(''),schedules=$state<Schedule[]>([]),recipientEmail=$state(''),reportKey=$state('attendance'),format=$state('csv'),frequency=$state('weekly'),saving=$state(false);
	$effect(()=>{if(!reports.some(report=>report.key===reportKey))reportKey=reports[0]?.key??'';});
	async function loadSchedules(){scheduleLoading=true;try{schedules=await request<Schedule[]>('/v1/reports/schedules');scheduleLoaded=true;}catch(cause){error=cause instanceof Error?cause.message:'Jadwal laporan tidak dapat dimuat.';}finally{scheduleLoading=false;}}
	async function schedule(){saving=true;error='';try{await request('/v1/reports/schedules',{method:'POST',body:JSON.stringify({report_key:reportKey,format,frequency,recipient_email:recipientEmail})});recipientEmail='';await loadSchedules();}catch(cause){error=cause instanceof Error?cause.message:'Jadwal laporan tidak dapat disimpan.';}finally{saving=false;}}
	async function setSchedule(item:Schedule,active:boolean){saving=true;error='';try{await request(`/v1/reports/schedules/${item.id}/status`,{method:'POST',body:JSON.stringify({active,version:item.version})});await loadSchedules();}catch(cause){error=cause instanceof Error?cause.message:'Jadwal tidak dapat diubah.';}finally{saving=false;}}
	onMount(()=>void loadSchedules());
	async function download(path:string,file:string){downloading=path;error='';notice='';try{const response=await fetch(path,{credentials:'include'});if(!response.ok)throw new Error('Ekspor gagal disiapkan.');const partial=response.headers.get('x-report-truncated')==='true';if(partial)notice='Laporan hanya memuat baris terbaru hingga batas ekspor. Nama file ditandai partial.';const url=URL.createObjectURL(await response.blob());const anchor=document.createElement('a');anchor.href=url;anchor.download=partial?file.replace(/(\.[^.]+)$/,'-partial$1'):file;anchor.click();URL.revokeObjectURL(url);}catch(cause){error=cause instanceof Error?cause.message:'Ekspor gagal.';}finally{downloading='';}}
</script>
<main class="workspace-page reports-page">
	<PageHeader title="Laporan" description="Unduh laporan atau jadwalkan pengiriman ke email." backHref="/admin/dashboard" />
	{#if error}<AlertBanner title="Permintaan belum berhasil" message={error} />{/if}
	{#if notice}<AlertBanner title="Laporan tidak lengkap" message={notice} />{/if}
	<section class="panel">
		<div class="intro"><h2>Unduh laporan</h2><p>File CSV dapat dibuka di Excel atau Google Sheets.</p></div>
		<div class="report-list">
			{#each reports as report}
				<article>
					<div><h3>{report.title}</h3><p>{report.description}</p></div>
					<div class="download-actions">
						<button class="quiet" aria-label={`Unduh laporan ${report.title} sebagai CSV`} disabled={Boolean(downloading)} onclick={() => void download(report.path, report.file)}>{downloading === report.path ? 'Menyiapkan…' : 'CSV'}</button>
						<button class="quiet" aria-label={`Unduh laporan ${report.title} sebagai PDF`} disabled={Boolean(downloading)} onclick={() => void download(`/v1/reports/${report.key}/pdf`, `${report.key}-report.pdf`)}>{downloading === `/v1/reports/${report.key}/pdf` ? 'Menyiapkan…' : 'PDF'}</button>
					</div>
				</article>
			{:else}<p>Anda belum memiliki akses ke laporan.</p>{/each}
		</div>
	</section>
	<section class="panel">
		<h2>Jadwalkan laporan</h2>
		<p class="section-description">Kirim laporan secara berkala ke alamat email yang dipilih.</p>
		<form novalidate onsubmit={(event) => { event.preventDefault(); void schedule(); }}>
			<label>Jenis laporan<select bind:value={reportKey}>{#each reports as report}<option value={report.key}>{report.title}</option>{/each}</select></label>
			<label>Format<select bind:value={format}><option value="csv">CSV</option><option value="pdf">PDF</option></select></label>
			<label>Frekuensi<select bind:value={frequency}><option value="daily">Harian</option><option value="weekly">Mingguan</option><option value="monthly">Bulanan</option></select></label>
			<label>Email penerima<input type="email" bind:value={recipientEmail} required placeholder="penerima@perusahaan.com" /></label>
			<button disabled={saving || !reports.length}>{saving ? 'Menyimpan…' : 'Simpan jadwal'}</button>
		</form>
		<div class="schedules" aria-live="polite">
			{#if scheduleLoading}<p>Memuat jadwal…</p>
			{:else if scheduleLoaded && schedules.length === 0}<p>Belum ada laporan terjadwal.</p>
			{:else}
				{#each schedules as item (item.id)}
					<article><div><h3>{reports.find(report => report.key === item.report_key)?.title ?? item.report_key}</h3><p>{item.format.toUpperCase()} · {({daily:'Harian',weekly:'Mingguan',monthly:'Bulanan'} as Record<string, string>)[item.frequency] ?? item.frequency} · {item.recipient_email} · {item.is_active ? 'Aktif' : 'Dijeda'}</p></div><button type="button" class="quiet" aria-label={`${item.is_active ? 'Jeda' : 'Aktifkan'} laporan untuk ${item.recipient_email}`} disabled={saving} onclick={() => void setSchedule(item, !item.is_active)}>{item.is_active ? 'Jeda' : 'Aktifkan'}</button></article>
				{/each}
			{/if}
		</div>
	</section>
</main>
<style>
	.reports-page{display:grid;gap:12px}.panel{padding:14px;border-radius:var(--radius)}h2,h3{margin:0;color:var(--ink)}h2{font-size:14px}h3{font-size:13px}.intro p,.section-description,article p,.schedules>p{color:var(--muted);font-size:12px;line-height:1.5}.intro p,.section-description{margin:4px 0 0}.report-list,.schedules{margin-top:12px;border-top:1px solid var(--line)}article{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:12px 0;border-bottom:1px solid var(--line)}article p{margin:4px 0 0;overflow-wrap:anywhere}.download-actions{display:flex;gap:8px;flex-shrink:0}form{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px;margin-top:12px;align-items:end}label{display:grid;gap:4px;font-size:12px;font-weight:700}form button{justify-self:start}@media(max-width:680px){form{grid-template-columns:1fr}article{align-items:flex-start;flex-direction:column}}
</style>
