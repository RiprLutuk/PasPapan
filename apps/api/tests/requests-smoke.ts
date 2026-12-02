// Run against a dedicated LOCAL rewrite database and API. Creates isolated fixtures,
// then removes only those fixtures. Never point DATABASE_URL at Laravel.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
const base = process.env.TEST_API_URL ?? 'http://127.0.0.1:4301';
const origin = process.env.APP_ORIGIN ?? 'http://127.0.0.1:4173';
const database = process.env.DATABASE_URL;
assert(database && new URL(database).pathname === '/paspapan_rewrite', 'Requires local paspapan_rewrite database');
assert(['127.0.0.1', 'localhost'].includes(new URL(database).hostname));
assert(['127.0.0.1', 'localhost'].includes(new URL(base).hostname));
const users: string[] = [], companies: string[] = [];
const cors = await fetch(base + '/v1/auth/session', {
	method: 'OPTIONS',
	headers: {
		Origin: origin,
		'Access-Control-Request-Method': 'GET',
		'Access-Control-Request-Headers': 'content-type'
	}
});
assert.equal(cors.status, 200);
assert.equal(cors.headers.get('access-control-allow-origin'), origin);
assert.equal(cors.headers.get('access-control-allow-credentials'), 'true');
const deniedCors = await fetch(base + '/v1/auth/session', {
	method: 'OPTIONS',
	headers: {
		Origin: 'https://untrusted.example',
		'Access-Control-Request-Method': 'GET',
		'Access-Control-Request-Headers': 'content-type'
	}
});
assert.equal(deniedCors.headers.get('access-control-allow-origin'), null);
function sql(query: string) {
	const result = Bun.spawnSync(['psql', database!, '-v', 'ON_ERROR_STOP=1', '-Atqc', query]);
	assert.equal(result.exitCode, 0, result.stderr.toString());
	return result.stdout.toString().trim();
}
const serviceKey = process.env.API_INTERNAL_KEY?.trim();
async function call(path: string, cookie = '', body?: unknown, expected = 200, trusted = true) {
	const response = await fetch(base + path, {
		method: body === undefined ? 'GET' : 'POST',
		headers: {
			cookie,
			'content-type': 'application/json',
			...(trusted ? { Origin: origin } : {}),
			...(serviceKey ? { 'x-paspapan-service-key': serviceKey } : {})
		},
		body: body === undefined ? undefined : JSON.stringify(body)
	});
	const text = await response.text();
	assert.equal(response.status, expected, path + ': ' + text);
	return { body: text ? JSON.parse(text) : null, cookie: response.headers.get('set-cookie')?.split(';')[0] ?? '' };
}
async function account(label: string) {
	const suffix = crypto.randomUUID();
	const registered = await call('/v1/auth/register', '', {
		company_name: 'Smoke ' + label, company_slug: 'smoke-' + suffix,
		full_name: label, email: suffix + '@example.test', password: 'smoke-password-123'
	});
	const { body } = await call('/v1/auth/session', registered.cookie);
	users.push(body.user.id); companies.push(body.company.id);
	return { cookie: registered.cookie, id: body.user.id, company: body.company.id };
}
try {
	const owner = await account('Owner'), employee = await account('Employee');
	const manager = await account('Manager'), stranger = await account('Other manager');
	const foreign = await account('Foreign owner');
	const ownerCapabilities = (await call('/v1/auth/session', owner.cookie)).body.capabilities;
	assert(ownerCapabilities.includes('admin.employees.manage'));
	assert(ownerCapabilities.includes('admin.barcodes.manage'));
	assert(ownerCapabilities.includes('requests.approvals.admin'));
	assert(ownerCapabilities.includes('admin.payroll.manage'));
	const employeeDraft = { full_name: 'New Employee', email: crypto.randomUUID() + '@example.test', password: 'employee-test-123', employee_code: 'TEST-NEW', manager_user_id: owner.id };
	const created = (await call('/v1/admin/employees', owner.cookie, employeeDraft, 201)).body;
	users.push(created.id);
	assert.equal(created.role, 'employee');
	const login = await call('/v1/auth/login', '', { email: employeeDraft.email, password: employeeDraft.password });
	assert.equal((await call('/v1/auth/session', login.cookie)).body.company.id, owner.company);
	await call('/v1/admin/attendance-locations', login.cookie, undefined, 403);
	await call('/v1/admin/attendance-locations', owner.cookie, {
		name: '  Kantor smoke test  ',
		latitude: -6.2,
		longitude: 106.8,
		radius_meters: 100
	}, 403, false);
	await call('/v1/admin/attendance-locations', owner.cookie, {
		name: 'Radius tidak valid', latitude: -6.2, longitude: 106.8, radius_meters: 10001
	}, 400);
	const qrLocation = (await call('/v1/admin/attendance-locations', owner.cookie, {
		name: '  Kantor smoke test  ',
		latitude: -6.2,
		longitude: 106.8,
		radius_meters: 100
	}, 201)).body;
	assert.equal(qrLocation.name, 'Kantor smoke test');
	assert.equal(qrLocation.qr_token.length, 64);
	const tokenHash=(token:string)=>createHash('sha256').update(token.toLowerCase()).digest('hex');
	const initialHash=tokenHash(qrLocation.qr_token);
	assert.equal(sql(`SELECT count(*) FROM attendance_qr_history WHERE company_id='${owner.company}' AND location_id='${qrLocation.id}' AND token_hash='${initialHash}' AND valid_from<valid_until AND latitude=-6.2 AND longitude=106.8 AND radius_meters=100`),'1');
	assert.equal(sql(`SELECT count(*) FROM attendance_qr_history WHERE token_hash='${qrLocation.qr_token}'`),'0');
	assert(Date.parse(qrLocation.qr_expires_at) > Date.now());
	await call('/v1/admin/attendance-locations/refresh', login.cookie, {}, 403);
	await call('/v1/admin/attendance-locations/refresh', owner.cookie, {}, 403, false);
	const offlineDeviceKey=`device-${crypto.randomUUID()}`;
	const offlineDevice=(await call('/v1/devices/sync/register',login.cookie,{device_key:offlineDeviceKey})).body;
	const capturedAt=new Date().toISOString();
	const offline={device_key:offlineDeviceKey,credential:offlineDevice.credential,idempotency_key:crypto.randomUUID(),action:'check_in',captured_at:capturedAt,latitude:-6.2,longitude:106.8,accuracy_meters:10,qr_token:qrLocation.qr_token};
	const received=(await call('/v1/devices/sync/offline-attendance',login.cookie,offline)).body;
	assert.equal(received.status,'pending_review'); assert.equal(received.applied,false);
	assert((await call('/v1/devices/sync/offline-attendance',login.cookie)).body.some((item:any)=>item.id===received.id));
	assert((await call('/v1/admin/attendance/offline-evidence',owner.cookie)).body.some((item:any)=>item.id===received.id));
	await call('/v1/admin/attendance/offline-evidence',login.cookie,undefined,403);
	assert(!(await call('/v1/admin/attendance/offline-evidence',foreign.cookie)).body.some((item:any)=>item.id===received.id));
	assert.equal((await call('/v1/devices/sync/offline-attendance',login.cookie,offline)).body.id,received.id);
	await call('/v1/devices/sync/offline-attendance',login.cookie,{...offline,latitude:-6.3},409);
	await call('/v1/devices/sync/offline-attendance',login.cookie,{...offline,idempotency_key:crypto.randomUUID(),latitude:-6.3},400);
	await call('/v1/devices/sync/offline-attendance',foreign.cookie,offline,401);
	await call('/v1/devices/sync/offline-attendance',login.cookie,{...offline,idempotency_key:crypto.randomUUID(),captured_at:'2020-01-01T00:00:00Z'},400);
	assert.equal(sql(`SELECT count(*) FROM attendances WHERE company_id='${owner.company}' AND user_id='${created.id}'`),'0');
	assert.equal(sql(`SELECT count(*) FROM offline_attendance_evidence WHERE id='${received.id}' AND status='pending_review' AND request_snapshot::text NOT LIKE '%${qrLocation.qr_token}%'`),'1');
	const ownerDeviceKey=`device-${crypto.randomUUID()}`;
	const ownerDevice=(await call('/v1/devices/sync/register',owner.cookie,{device_key:ownerDeviceKey})).body;
	const ownerOffline=(await call('/v1/devices/sync/offline-attendance',owner.cookie,{...offline,device_key:ownerDeviceKey,credential:ownerDevice.credential,idempotency_key:crypto.randomUUID()})).body;
	await call(`/v1/admin/attendance/offline-evidence/${ownerOffline.id}/review`,owner.cookie,{decision:'accept',note:'Self review'},403);
	const oldQr = qrLocation.qr_token;
	sql(`UPDATE attendance_locations SET qr_expires_at=now()-interval '1 second' WHERE id='${qrLocation.id}'`);
	await call('/v1/attendance/check-in', login.cookie, {
		latitude: -6.2, longitude: 106.8, qr_token: oldQr
	}, 400);
	const renewed = await Promise.all([1, 2].map(() => call('/v1/admin/attendance-locations/refresh', owner.cookie, {})));
	qrLocation.qr_token = renewed[0].body.find((item: any) => item.id === qrLocation.id).qr_token;
	assert.notEqual(qrLocation.qr_token, oldQr);
	assert.equal((await call('/v1/devices/sync/offline-attendance',login.cookie,offline)).body.duplicate,true);
	assert.equal(sql(`SELECT count(*) FROM attendance_qr_history WHERE location_id='${qrLocation.id}'`),'2');
	assert.equal(sql(`SELECT count(*) FROM attendance_qr_history WHERE location_id='${qrLocation.id}' AND token_hash='${initialHash}' AND valid_until<=now()`),'1');
	assert.equal(renewed[1].body.find((item: any) => item.id === qrLocation.id).qr_token, qrLocation.qr_token);
	assert.equal((await call('/v1/admin/attendance-locations/refresh', foreign.cookie, {})).body.length, 0);
	await call('/v1/attendance/check-in', login.cookie, {
		latitude: -6.2, longitude: 106.8, qr_token: oldQr
	}, 400);
	await call('/v1/attendance/check-in', login.cookie, {
		latitude: -6.2, longitude: 106.802, qr_token: qrLocation.qr_token
	}, 400);
	const checkedIn = await call('/v1/attendance/check-in', login.cookie, {
		latitude: -6.2, longitude: 106.8, qr_token: qrLocation.qr_token.toUpperCase()
	}, 200);
	assert.match(checkedIn.body.check_in_time, /^\d{2}:\d{2}$/);
	assert.equal(checkedIn.body.check_out_time, null);
	await call('/v1/attendance/check-out', login.cookie, {
		latitude: -6.2, longitude: 106.802, qr_token: qrLocation.qr_token
	}, 400);
	const checkedOut = await call('/v1/attendance/check-out', login.cookie, {
		latitude: -6.2, longitude: 106.8, qr_token: qrLocation.qr_token
	}, 200);
	assert.match(checkedOut.body.check_in_time, /^\d{2}:\d{2}$/);
	assert.match(checkedOut.body.check_out_time, /^\d{2}:\d{2}$/);
	assert.equal(checkedOut.body.status, 'checked_out');
	await call(`/v1/admin/attendance/offline-evidence/${received.id}/review`,login.cookie,{decision:'accept',note:'No permission'},403);
	await call(`/v1/admin/attendance/offline-evidence/${received.id}/review`,foreign.cookie,{decision:'accept',note:'Other tenant'},400);

	const payrollLock=crypto.randomUUID();
	sql(`INSERT INTO payroll_periods(id,company_id,period_start,period_end,status) SELECT '${payrollLock}',company_id,(captured_at AT TIME ZONE attendance_timezone)::date,(captured_at AT TIME ZONE attendance_timezone)::date,'published' FROM offline_attendance_evidence WHERE id='${received.id}'`);
	await call(`/v1/admin/attendance/offline-evidence/${received.id}/review`,owner.cookie,{decision:'accept',note:'Locked payroll'},409);
	assert.equal(sql(`SELECT status FROM offline_attendance_evidence WHERE id='${received.id}'`),'pending_review');
	sql(`DELETE FROM payroll_periods WHERE id='${payrollLock}'`);
	await call(`/v1/admin/attendance/offline-evidence/${received.id}/review`,owner.cookie,{decision:'accept',note:'Overlaps'},409);
	await call(`/v1/admin/attendance/offline-evidence/${received.id}/review`,owner.cookie,{decision:'reject',note:'Already recorded online'});
	await call(`/v1/admin/attendance/offline-evidence/${received.id}/review`,owner.cookie,{decision:'reject',note:'Repeat'},409);
	await Bun.sleep(30);
	const nextOffline={...offline,idempotency_key:crypto.randomUUID(),captured_at:new Date().toISOString(),qr_token:qrLocation.qr_token};
	const pendingIn=(await call('/v1/devices/sync/offline-attendance',login.cookie,nextOffline)).body;
	const originalTimezone=sql(`SELECT timezone FROM companies WHERE id='${owner.company}'`);
	sql(`UPDATE companies SET timezone='UTC' WHERE id='${owner.company}'`);
	const acceptedIn=(await call(`/v1/admin/attendance/offline-evidence/${pendingIn.id}/review`,owner.cookie,{decision:'accept',note:'Verified with employee'})).body;
	assert.equal(sql(`SELECT attendance_timezone FROM attendances WHERE id='${acceptedIn.attendance_id}'`),originalTimezone);
	sql(`UPDATE companies SET timezone='${originalTimezone}' WHERE id='${owner.company}'`);
	assert.equal(acceptedIn.status,'accepted');
	const acceptedRetry=(await call('/v1/devices/sync/offline-attendance',login.cookie,nextOffline)).body; assert.equal(acceptedRetry.applied,true); assert.equal(acceptedRetry.attendance_id,acceptedIn.attendance_id);
	assert.equal(sql(`SELECT count(*) FROM attendances WHERE id='${acceptedIn.attendance_id}' AND checked_in_at IS NOT NULL AND checked_out_at IS NULL`),'1');
	const equalOut=(await call('/v1/devices/sync/offline-attendance',login.cookie,{...nextOffline,idempotency_key:crypto.randomUUID(),action:'check_out'})).body;
	await call(`/v1/admin/attendance/offline-evidence/${equalOut.id}/review`,owner.cookie,{decision:'accept',note:'Same time as check-in'},409);
	assert.equal(sql(`SELECT count(*) FROM attendances WHERE id='${acceptedIn.attendance_id}' AND checked_out_at IS NULL`),'1');
	await call(`/v1/admin/attendance/offline-evidence/${equalOut.id}/review`,owner.cookie,{decision:'reject',note:'Zero-duration evidence'});
	await Bun.sleep(30);
	const pendingOut=(await call('/v1/devices/sync/offline-attendance',login.cookie,{...nextOffline,idempotency_key:crypto.randomUUID(),action:'check_out',captured_at:new Date().toISOString()})).body;
	const acceptedOut=(await call(`/v1/admin/attendance/offline-evidence/${pendingOut.id}/review`,owner.cookie,{decision:'accept',note:'Verified checkout'})).body;
	assert.equal(acceptedOut.attendance_id,acceptedIn.attendance_id);
	assert.equal(sql(`SELECT count(*) FROM attendances WHERE id='${acceptedIn.attendance_id}' AND checked_out_at > checked_in_at`),'1');
	assert.equal((await call('/v1/devices/sync/offline-attendance',login.cookie)).body.find((item:any)=>item.id===pendingOut.id).review_note,'Verified checkout');

	// A previous-day overnight shift remains eligible until its end time on the next day.
	const nightEmail=`${crypto.randomUUID()}@example.test`;
	const nightUser=(await call('/v1/admin/employees',owner.cookie,{...employeeDraft,email:nightEmail,employee_code:'NIGHT-TEST'},201)).body;
	users.push(nightUser.id);
	const nightLogin=await call('/v1/auth/login','',{email:nightEmail,password:employeeDraft.password});
	const nightId=crypto.randomUUID();
	sql(`INSERT INTO attendances(id,company_id,user_id,attendance_date,checked_in_at,attendance_timezone,work_mode,shift_snapshot,checkout_grace_minutes,check_in_policy_snapshot) SELECT '${nightId}',c.id,'${nightUser.id}',(now() AT TIME ZONE c.timezone)::date-1,(((now() AT TIME ZONE c.timezone)::date-1)+time '23:59:59') AT TIME ZONE c.timezone,c.timezone,'wfh',jsonb_build_object('name','Night fixture','starts_at','23:59:59.999999','ends_at','23:59:59','crosses_midnight',true),0,jsonb_build_object('mode','wfh','wfh_approved',true) FROM companies c WHERE c.id='${owner.company}'`);
	const expectedDeadline=sql(`SELECT to_char((now() AT TIME ZONE timezone)::date,'YYYY-MM-DD')||' 23:59' FROM companies WHERE id='${owner.company}'`);
	const nightToday=(await call('/v1/attendance/today',nightLogin.cookie)).body;
	assert.equal(nightToday.status,'checked_in'); assert.equal(nightToday.checkout_deadline,expectedDeadline); assert.equal(nightToday.requires_correction,false);
	await call('/v1/attendance/check-out',nightLogin.cookie,{mode:'wfh',qr_token:'',latitude:-6.2,longitude:106.8});
	assert.equal(sql(`SELECT count(*) FROM attendances WHERE id='${nightId}' AND checked_out_at > checked_in_at`),'1');
	assert(!(await call('/v1/admin/attendance-exceptions',owner.cookie)).body.some((row:any)=>row.id===nightId&&row.kind==='late_checkout'));
	// The offline reviewer uses the same previous-day recovery boundary.
	sql(`DELETE FROM attendances WHERE id='${nightId}'; INSERT INTO attendances(id,company_id,user_id,attendance_date,checked_in_at,attendance_timezone,work_mode,shift_snapshot,checkout_grace_minutes) SELECT '${nightId}',c.id,'${nightUser.id}',(now() AT TIME ZONE c.timezone)::date-1,(((now() AT TIME ZONE c.timezone)::date-1)+time '23:59:59') AT TIME ZONE c.timezone,c.timezone,'onsite',jsonb_build_object('starts_at','23:59:59.999999','ends_at','23:59:59','crosses_midnight',true),0 FROM companies c WHERE c.id='${owner.company}'`);
	const nightDeviceKey=`night-${crypto.randomUUID()}`;
	const nightDevice=(await call('/v1/devices/sync/register',nightLogin.cookie,{device_key:nightDeviceKey})).body;
	const nightEvidence=(await call('/v1/devices/sync/offline-attendance',nightLogin.cookie,{device_key:nightDeviceKey,credential:nightDevice.credential,idempotency_key:crypto.randomUUID(),action:'check_out',captured_at:new Date().toISOString(),latitude:-6.2,longitude:106.8,accuracy_meters:10,qr_token:qrLocation.qr_token})).body;
	const nightReviewed=(await call(`/v1/admin/attendance/offline-evidence/${nightEvidence.id}/review`,owner.cookie,{decision:'accept',note:'Night checkout verified'})).body;
	assert.equal(nightReviewed.attendance_id,nightId);
	assert.equal(sql(`SELECT count(*) FROM attendances WHERE id='${nightId}' AND checked_out_at > checked_in_at`),'1');
	// A long allowed grace period can extend into the second day after check-in.
	const graceId=crypto.randomUUID();
	sql(`INSERT INTO attendances(id,company_id,user_id,attendance_date,checked_in_at,attendance_timezone,work_mode,shift_snapshot,checkout_grace_minutes,check_in_policy_snapshot) SELECT '${graceId}',c.id,'${nightUser.id}',(now() AT TIME ZONE c.timezone)::date-2,(((now() AT TIME ZONE c.timezone)::date-2)+time '23:59:59') AT TIME ZONE c.timezone,c.timezone,'wfh',jsonb_build_object('name','Long grace','ends_at','23:59:59','crosses_midnight',true),1440,jsonb_build_object('mode','wfh','wfh_approved',true) FROM companies c WHERE c.id='${owner.company}'`);
	const graceToday=(await call('/v1/attendance/today',nightLogin.cookie)).body;
	assert.equal(graceToday.status,'checked_in'); assert.equal(graceToday.checkout_deadline,expectedDeadline); assert.equal(graceToday.requires_correction,false);
	await call('/v1/attendance/check-out',nightLogin.cookie,{mode:'wfh',qr_token:'',latitude:-6.2,longitude:106.8});
	assert.equal(sql(`SELECT count(*) FROM attendances WHERE id='${graceId}' AND checked_out_at IS NOT NULL`),'1');
	sql(`DELETE FROM attendances WHERE id='${graceId}'; INSERT INTO attendances(id,company_id,user_id,attendance_date,checked_in_at,attendance_timezone,work_mode,shift_snapshot,checkout_grace_minutes) SELECT '${graceId}',c.id,'${nightUser.id}',(now() AT TIME ZONE c.timezone)::date-2,(((now() AT TIME ZONE c.timezone)::date-2)+time '23:59:59') AT TIME ZONE c.timezone,c.timezone,'onsite',jsonb_build_object('ends_at','23:59:59','crosses_midnight',true),1440 FROM companies c WHERE c.id='${owner.company}'`);
	const graceEvidence=(await call('/v1/devices/sync/offline-attendance',nightLogin.cookie,{device_key:nightDeviceKey,credential:nightDevice.credential,idempotency_key:crypto.randomUUID(),action:'check_out',captured_at:new Date().toISOString(),latitude:-6.2,longitude:106.8,accuracy_meters:10,qr_token:qrLocation.qr_token})).body;
	const graceReviewed=(await call(`/v1/admin/attendance/offline-evidence/${graceEvidence.id}/review`,owner.cookie,{decision:'accept',note:'Extended grace verified'})).body;
	assert.equal(graceReviewed.attendance_id,graceId);
	const expiredId=crypto.randomUUID();
	sql(`INSERT INTO attendances(id,company_id,user_id,attendance_date,checked_in_at,attendance_timezone,work_mode,shift_snapshot,checkout_grace_minutes,check_in_policy_snapshot) SELECT '${expiredId}',c.id,'${nightUser.id}',(now() AT TIME ZONE c.timezone)::date-3,(((now() AT TIME ZONE c.timezone)::date-3)+time '23:59:59') AT TIME ZONE c.timezone,c.timezone,'onsite',jsonb_build_object('ends_at','00:00:00','crosses_midnight',true),0,jsonb_build_object('mode','onsite') FROM companies c WHERE c.id='${owner.company}'`);
	assert.equal((await call('/v1/attendance/today',nightLogin.cookie)).body.requires_correction,true);
	await call('/v1/attendance/check-out',nightLogin.cookie,{mode:'onsite',qr_token:qrLocation.qr_token,latitude:-6.2,longitude:106.8},400);
	const expiredEvidence=(await call('/v1/devices/sync/offline-attendance',nightLogin.cookie,{device_key:nightDeviceKey,credential:nightDevice.credential,idempotency_key:crypto.randomUUID(),action:'check_out',captured_at:new Date().toISOString(),latitude:-6.2,longitude:106.8,accuracy_meters:10,qr_token:qrLocation.qr_token})).body;
	await call(`/v1/admin/attendance/offline-evidence/${expiredEvidence.id}/review`,owner.cookie,{decision:'accept',note:'After recovery deadline'},409);
	await call(`/v1/admin/attendance/offline-evidence/${expiredEvidence.id}/review`,owner.cookie,{decision:'reject',note:'Outside recovery window'});
	sql(`UPDATE attendances SET checked_out_at=now() WHERE id='${expiredId}'`);
	assert((await call('/v1/admin/attendance-exceptions',owner.cookie)).body.some((row:any)=>row.id===expiredId&&row.kind==='late_checkout'));

	await call('/v1/attendance/check-in', foreign.cookie, {
		latitude: -6.2, longitude: 106.8, qr_token: qrLocation.qr_token
	}, 400);
	await call(`/v1/admin/attendance-locations/${qrLocation.id}/status`, owner.cookie, { active: false }, 204);
	assert.equal(sql(`SELECT count(*) FROM attendance_qr_history WHERE location_id='${qrLocation.id}' AND token_hash='${tokenHash(qrLocation.qr_token)}' AND valid_until<=now()`),'1');
	await call('/v1/attendance/check-in', login.cookie, {
		latitude: -6.2, longitude: 106.8, qr_token: qrLocation.qr_token
	}, 400);
	assert.equal(sql(`SELECT count(*) FROM audit_events WHERE company_id='${owner.company}' AND event_type LIKE 'attendance.location.%'`), '2');
	await call('/v1/admin/employees', login.cookie, { ...employeeDraft, email: crypto.randomUUID() + '@example.test' }, 403);
	await call('/v1/admin/employees', owner.cookie, { ...employeeDraft, manager_user_id: foreign.id }, 400);
	const duplicateEmail = crypto.randomUUID() + '@example.test';
	await call('/v1/admin/employees', owner.cookie, { ...employeeDraft, email: duplicateEmail }, 409);
	assert.equal(sql(`SELECT count(*) FROM users WHERE email='${duplicateEmail}'`), '0');
	for (const [user, role] of [[employee, 'employee'], [manager, 'manager'], [stranger, 'manager']] as const) {
		sql(`DELETE FROM employee_profiles WHERE user_id='${user.id}';
			DELETE FROM company_memberships WHERE user_id='${user.id}';
			INSERT INTO company_memberships(company_id,user_id,role) VALUES ('${owner.company}','${user.id}','${role}');
			INSERT INTO employee_profiles(company_id,user_id,employee_code) VALUES ('${owner.company}','${user.id}','${user.id}');`);
		sql(`UPDATE sessions SET company_id='${owner.company}' WHERE user_id='${user.id}'`);
	}
	sql(`UPDATE employee_profiles SET manager_user_id='${manager.id}' WHERE user_id='${employee.id}' AND company_id='${owner.company}'`);
	// Sessions resolve current membership permissions, not a stale role at login.
	assert.deepEqual((await call('/v1/auth/session', employee.cookie)).body.capabilities, []);
	assert.deepEqual((await call('/v1/auth/session', manager.cookie)).body.capabilities,
		['requests.approvals.manager', 'requests.approvals.view']);
	for (const cookie of [employee.cookie, manager.cookie]) {
		for (const path of ['/v1/admin/employees', '/v1/admin/shifts']) {
			assert.equal((await call(path, cookie, undefined, 403)).body.error, 'permission denied');
		}
		await call('/v1/admin/shifts', cookie, { name: 'Denied', starts_at: '08:00', ends_at: '17:00', crosses_midnight: false }, 403);
		await call('/v1/admin/shift-assignments', cookie, { user_id: employee.id, shift_id: crypto.randomUUID(), work_date: '2026-11-01' }, 403);
	}
	const body = { kind: 'leave', starts_on: '2026-11-01', ends_on: '2026-11-02', reason: 'Family leave', minutes: null };
	await call('/v1/requests', '', undefined, 401);
	assert.equal((await call('/v1/requests', employee.cookie, body, 403, false)).body.error, 'untrusted request origin');
	await call('/v1/requests', employee.cookie, { ...body, starts_on: '2026-02-30' }, 400);
	await call('/v1/requests', employee.cookie, { ...body, ends_on: '2026-01-01' }, 400);
	await call('/v1/requests',employee.cookie,{...body,minutes:10},400);
	await call('/v1/requests',employee.cookie,{...body,amount_cents:100},400);
	await call('/v1/requests',employee.cookie,{...body,corrected_check_in:'08:00'},400);
	await call('/v1/requests',employee.cookie,{...body,kind:'overtime',starts_on:'2026-11-03',ends_on:'2026-11-03',minutes:1441},400);
	await call('/v1/requests',employee.cookie,{...body,kind:'overtime',starts_on:'2026-11-03',ends_on:'2026-11-04',minutes:2881},400);
	const entry = (await call('/v1/requests', employee.cookie, body)).body;
	const decision = { decision: 'approved', note: 'Verified' };
	await call('/v1/approvals', employee.cookie, undefined, 403);
	assert.equal((await call('/v1/approvals', stranger.cookie)).body.length, 0);
	assert.equal((await call('/v1/requests', foreign.cookie)).body.length, 0);
	await call(`/v1/requests/${entry.id}/manager-decision`, foreign.cookie, decision, 400);
	await call(`/v1/requests/${entry.id}/manager-decision`, stranger.cookie, decision, 400);
	await call(`/v1/requests/${entry.id}/admin-decision`, owner.cookie, decision, 400);
	assert.equal((await call('/v1/approvals', manager.cookie)).body[0].id, entry.id);
	await call(`/v1/requests/${entry.id}/manager-decision`, manager.cookie, decision, 204);
	await call(`/v1/requests/${entry.id}/admin-decision`, manager.cookie, decision, 403);
	await call(`/v1/requests/${entry.id}/admin-decision`, owner.cookie, decision, 204);
	await call(`/v1/requests/${entry.id}/admin-decision`, owner.cookie, decision, 400);
	assert.equal((await call('/v1/requests', employee.cookie)).body[0].status, 'approved');
	assert.equal(sql(`SELECT count(*) FROM request_decisions WHERE request_id='${entry.id}'`), '2');
	assert.equal(sql(`SELECT count(*) FROM audit_events WHERE subject_id='${entry.id}'`), '3');
	assert.equal(sql(`SELECT count(*) FROM notifications WHERE user_id='${employee.id}'`), '2');
	await call('/v1/notifications/unread-count', '', undefined, 401);
	assert.equal((await call('/v1/notifications/unread-count', foreign.cookie)).body.count, 0);
	assert.equal((await call('/v1/notifications/unread-count', employee.cookie)).body.count, 2);
	const inbox = (await call('/v1/notifications', employee.cookie)).body;
	assert.equal(inbox.length, 2);
	await call('/v1/notifications/' + inbox[0].id + '/read', foreign.cookie, {}, 400);
	await call('/v1/notifications/' + inbox[0].id + '/read', employee.cookie, {}, 204);
	assert.equal((await call('/v1/notifications', employee.cookie)).body[0].read, true);
	assert.equal((await call('/v1/notifications/unread-count', employee.cookie)).body.count, 1);
	assert.equal((await call('/v1/attendance/history', foreign.cookie)).body.length, 0);
	assert.equal((await call('/v1/schedule', employee.cookie)).body.length, 0);
	const own = (await call('/v1/requests', owner.cookie, body)).body;
	await call(`/v1/requests/${own.id}/manager-decision`, owner.cookie, decision, 400);
	await call('/v1/requests', employee.cookie, body, 400);
	const nextLeave = { ...body, starts_on: '2026-11-04', ends_on: '2026-11-05' };
	await call('/v1/requests',employee.cookie,{...body,kind:'wfh'},400);
	const remote=(await call('/v1/requests',employee.cookie,{...nextLeave,kind:'wfh'})).body;
	await call('/v1/requests',employee.cookie,nextLeave,400);
	await call('/v1/requests',employee.cookie,{...nextLeave,kind:'wfh'},400);
	await call(`/v1/requests/${remote.id}/cancel`,employee.cookie,{},204);
	const reject = (await call('/v1/requests', employee.cookie, nextLeave)).body;
	await call(`/v1/requests/${reject.id}/manager-decision`, manager.cookie, { decision: 'rejected' }, 204);
	await call(`/v1/requests/${reject.id}/admin-decision`, owner.cookie, decision, 400);
	await call('/v1/auth/logout', login.cookie, {}, 204);
	await call('/v1/auth/session', login.cookie, undefined, 401);
	// Configurable access: isolated company roles, deny precedence and live revocation.
	const view = 'admin.employees.view', manage = 'admin.employees.manage';
	const assignment = { role_id: null as string | null, grants: [] as string[], denies: [] as string[] };
	sql(`UPDATE company_memberships SET role='admin' WHERE company_id='${owner.company}' AND user_id='${stranger.id}'`);
	await call('/v1/admin/employees', stranger.cookie);
	await call('/v1/admin/access', stranger.cookie, undefined, 403);
	assert(!(await call('/v1/auth/session', stranger.cookie)).body.capabilities.includes('admin.access.manage'));
	sql(`UPDATE company_memberships SET role='manager' WHERE company_id='${owner.company}' AND user_id='${stranger.id}'`);
	const scoped = (await call('/v1/requests', employee.cookie, nextLeave)).body;
	await call(`/v1/requests/${scoped.id}/manager-decision`, owner.cookie, decision, 204);
	await call(`/v1/admin/access/members/${manager.id}`, owner.cookie, { ...assignment, grants: ['requests.approvals.admin'] }, 204);
	assert((await call('/v1/approvals', manager.cookie)).body.some((item: { id: string }) => item.id === scoped.id));
	await call(`/v1/requests/${scoped.id}/admin-decision`, manager.cookie, decision, 204);
	await call(`/v1/admin/access/members/${manager.id}`, owner.cookie, assignment, 204);
	await call('/v1/admin/access', employee.cookie, undefined, 403);
	await call('/v1/admin/access/roles', manager.cookie, { name: 'Escalation', permissions: [view] }, 403);
	await call('/v1/admin/access/roles', owner.cookie, { name: 'Escalation', permissions: ['admin.access.manage'] }, 400);
	await call('/v1/admin/access/roles', owner.cookie, { name: 'Unknown', permissions: ['*'] }, 400);
	await call('/v1/admin/access/roles', owner.cookie, { name: 'CSRF', permissions: [view] }, 403, false);
	const customRole = (await call('/v1/admin/access/roles', owner.cookie, { name: 'HR viewer', permissions: [view] })).body;
	await call('/v1/admin/access/roles', owner.cookie, { name: 'hr VIEWER', permissions: [] }, 409);
	await call('/v1/admin/access/roles', foreign.cookie, { id: customRole.id, name: 'Cross tenant', permissions: [] }, 400);
	await call(`/v1/admin/access/members/${employee.id}`, foreign.cookie, { ...assignment, role_id: customRole.id }, 400);
	await call(`/v1/admin/access/members/${foreign.id}`, owner.cookie, assignment, 400);
	await call(`/v1/admin/access/members/${owner.id}`, owner.cookie, assignment, 400);
	const foreignRole = (await call('/v1/admin/access/roles', foreign.cookie, { name: 'Foreign role', permissions: [manage] })).body;
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, { ...assignment, role_id: foreignRole.id }, 400);
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, { ...assignment, grants: ['admin.access.manage'] }, 400);
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, { ...assignment, role_id: customRole.id }, 204);
	await call(`/v1/admin/access/roles/${customRole.id}/delete`, owner.cookie, {}, 409);
	await call(`/v1/admin/access/roles/${customRole.id}/delete`, foreign.cookie, {}, 400);
	assert.deepEqual((await call('/v1/auth/session', employee.cookie)).body.capabilities, [view]);
	await call('/v1/admin/employees', employee.cookie);
	await call('/v1/admin/employees', employee.cookie, employeeDraft, 403);
	await call('/v1/admin/access', employee.cookie, undefined, 403);
	await call('/v1/admin/access/roles', owner.cookie, { id: customRole.id, name: 'HR viewer', permissions: [view, manage] });
	assert((await call('/v1/auth/session', employee.cookie)).body.capabilities.includes(manage));
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, { ...assignment, role_id: customRole.id, grants: [manage], denies: [manage] }, 204);
	assert.deepEqual((await call('/v1/auth/session', employee.cookie)).body.capabilities, [view]);
	await call('/v1/admin/employees', employee.cookie, employeeDraft, 403);
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, { ...assignment, role_id: customRole.id, denies: [view, manage] }, 204);
	await call('/v1/admin/employees', employee.cookie, undefined, 403);
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, assignment, 204);
	assert.deepEqual((await call('/v1/auth/session', employee.cookie)).body.capabilities, []);
	assert.equal(sql(`SELECT count(*) FROM audit_events WHERE company_id='${owner.company}' AND event_type LIKE 'access.%'`), '8');
	assert.equal((await call('/v1/admin/access', owner.cookie)).body.roles.length, 1);
	assert.equal((await call('/v1/admin/access', foreign.cookie)).body.roles.length, 1);
	await call(`/v1/admin/access/roles/${customRole.id}/delete`, employee.cookie, {}, 403);
	await call(`/v1/admin/access/roles/${customRole.id}/delete`, owner.cookie, {}, 204);
	assert.equal((await call('/v1/admin/access', owner.cookie)).body.roles.length, 0);
	const ownerEvents = (await call('/v1/admin/access', owner.cookie)).body.events;
	assert.equal(ownerEvents.length, 9);
	assert.equal(ownerEvents[0].action, 'access.role.deleted');
	assert.equal(ownerEvents[0].changes.before.name, 'HR viewer');
	assert.equal(ownerEvents[0].changes.after, null);
	// Scheduling is independently delegable; its lookup must not expose directory details.
	const delegatedShift = (await call('/v1/admin/shifts', owner.cookie, { name: 'Delegated schedule', starts_at: '07:00', ends_at: '15:00', crosses_midnight: false })).body;
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, { ...assignment, grants: ['admin.schedules.manage'] }, 204);
	const options = (await call('/v1/admin/scheduling-options', employee.cookie)).body;
	assert(options.shifts.some((shift: { id: string }) => shift.id === delegatedShift.id));
	assert(options.members.some((member: { id: string }) => member.id === employee.id));
	assert(!options.members.some((member: { id: string }) => member.id === foreign.id));
	for (const member of options.members) assert.deepEqual(Object.keys(member).sort(), ['employee_code', 'full_name', 'id']);
	await call('/v1/admin/employees', employee.cookie, undefined, 403);
	await call('/v1/admin/shifts', employee.cookie, undefined, 403);
	await call('/v1/admin/shifts', employee.cookie, { name: 'Forbidden shift', starts_at: '07:00', ends_at: '15:00', crosses_midnight: false }, 403);
	await call('/v1/admin/shift-assignments', employee.cookie, { user_id: employee.id, shift_id: delegatedShift.id, work_date: '2026-11-01' }, 204);
	assert((await call(`/v1/admin/shift-assignments?user_id=${employee.id}&month=2026-11`, employee.cookie)).body.some((entry: { shift_id: string }) => entry.shift_id === delegatedShift.id));
	await call('/v1/admin/shift-assignments', employee.cookie, { user_id: foreign.id, shift_id: delegatedShift.id, work_date: '2026-11-01' }, 400);
	await call('/v1/admin/scheduling-options', manager.cookie, undefined, 403);
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, assignment, 204);
	await call('/v1/admin/scheduling-options', employee.cookie, undefined, 403);
	async function pulse(cookie: string) {
		const response = await fetch(base + '/v1/events/stream', { headers: { cookie, ...(serviceKey ? { 'x-paspapan-service-key': serviceKey } : {}) } });
		assert.equal(response.status, 200);
		const reader = response.body!.getReader();
		const { value } = await reader.read();
		await reader.cancel();
		return JSON.parse(new TextDecoder().decode(value).split('\n').find(line => line.startsWith('data: '))!.slice(6));
	}
	const employeePulse = await pulse(employee.cookie);
	assert.deepEqual(Object.keys(employeePulse).sort(), ['latest_notification', 'timestamp', 'unread_notifications']);
	const managerPulse = await pulse(manager.cookie);
	assert.equal(managerPulse.pending_approvals, Number(sql(`SELECT count(*) FROM workforce_requests r JOIN employee_profiles p ON p.company_id=r.company_id AND p.user_id=r.user_id WHERE r.company_id='${owner.company}' AND p.manager_user_id='${manager.id}' AND r.user_id<>'${manager.id}' AND r.status IN ('pending_manager','pending_admin')`)));
	assert(!('pg_active_connections' in managerPulse));
	assert(!('latest_audit_at' in managerPulse));
	assert(!('checked_in_today' in managerPulse));
	const ownerPulse = await pulse(owner.cookie);
	for (const key of ['pending_approvals', 'checked_in_today', 'pg_active_connections', 'latest_audit_at']) assert(key in ownerPulse);
	await call(`/v1/admin/access/members/${employee.id}`, owner.cookie, { ...assignment, grants: ['admin.dashboard.view'] }, 204);
	const dashboardOnly = (await call('/v1/admin/overview', employee.cookie)).body;
	assert.equal(dashboardOnly.attendance_trend.length, 14);
	assert.deepEqual(dashboardOnly.recent_attendances, []);
	assert.deepEqual(dashboardOnly.recent_audit_events, []);
	assert.equal(dashboardOnly.traffic, null);
	const dashboardOwner = (await call('/v1/admin/overview', owner.cookie)).body;
	assert.equal(dashboardOwner.traffic.buckets.length, 24);
	assert(dashboardOwner.traffic.buckets.reduce((n: number,b: {requests:number})=>n+b.requests,0)>0);
	assert.equal(dashboardOwner.attendance_trend.at(-1).date, sql(`SELECT (now() AT TIME ZONE timezone)::date FROM companies WHERE id='${owner.company}'`));
	assert.equal(dashboardOwner.attendance_trend.at(-1).present, Number(sql(`SELECT count(DISTINCT a.user_id) FROM attendances a JOIN companies c ON c.id=a.company_id WHERE a.company_id='${owner.company}' AND a.attendance_date=(now() AT TIME ZONE c.timezone)::date AND a.checked_in_at IS NOT NULL`)));
	const directorySummary=(await call('/v1/admin/employee-directory?status=active',owner.cookie)).body.summary;
	assert.equal(directorySummary.total,Number(sql(`SELECT count(*) FROM company_memberships WHERE company_id='${owner.company}'`)));
	assert.equal(directorySummary.active,Number(sql(`SELECT count(*) FROM company_memberships WHERE company_id='${owner.company}' AND employment_status='active'`)));
	assert.equal((await call('/v1/admin/access', foreign.cookie)).body.events.length, 1);
	assert.equal(sql(`SELECT count(*) FROM audit_events WHERE company_id='${owner.company}' AND event_type='access.role.deleted'`), '1');
	console.log('PASS: QR attendance requires an active company location and coordinates inside its configured radius');
	console.log('PASS: request lifecycle, dates, CSRF, self-approval, manager scope, tenant isolation, audit and notifications');
	console.log('PASS: custom roles, live permission refresh/revocation, deny overrides, owner protection, access audit and cross-tenant denial');
} finally {
	// IDs are generated UUIDs returned by this run only; preserve all other local data.
	for (const id of companies) {
		sql(`DELETE FROM offline_attendance_evidence WHERE company_id='${id}'; DELETE FROM request_decisions WHERE company_id='${id}';
			DELETE FROM member_access WHERE company_id='${id}';
			DELETE FROM access_roles WHERE company_id='${id}';
			DELETE FROM audit_events WHERE company_id='${id}';
			DELETE FROM employee_profiles WHERE company_id='${id}';
			DELETE FROM companies WHERE id='${id}';`);
	}
	for (const id of users) sql(`DELETE FROM users WHERE id='${id}'`);
}
