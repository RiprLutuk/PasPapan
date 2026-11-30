import { ApiError, request, type CurrentSession } from './api';

type Device = { id: string; owner: string; kind: 'device'; device_key: string; credential: string; expires_at: number; user_name?: string; company_name?: string };
export type OfflineScan = { id: string; owner: string; kind: 'scan'; action: 'check_in' | 'check_out'; captured_at: string; latitude: number; longitude: number; accuracy_meters: number; qr_token: string; device_key: string; credential: string; error?: string };
type Row = Device | OfflineScan;
const ownerKey = (s: CurrentSession) => `${s.company.id}:${s.user.id}`;
function openDb(): Promise<IDBDatabase> {
 return new Promise((resolve,reject)=>{const req=indexedDB.open('paspapan-offline-attendance',1);req.onupgradeneeded=()=>{const store=req.result.createObjectStore('items',{keyPath:'id'});store.createIndex('owner','owner');};req.onsuccess=()=>resolve(req.result);req.onerror=()=>reject(req.error);req.onblocked=()=>reject(new Error('Penyimpanan offline sedang digunakan tab lain.'));});
}
async function readRows(owner:string): Promise<Row[]> {
 const db=await openDb();try{return await new Promise((resolve,reject)=>{const tx=db.transaction('items','readonly');const req=tx.objectStore('items').index('owner').getAll(owner);req.onsuccess=()=>resolve(req.result as Row[]);req.onerror=()=>reject(req.error);});}finally{db.close();}
}
async function put(row:Row):Promise<void>{const db=await openDb();try{await new Promise<void>((resolve,reject)=>{const tx=db.transaction('items','readwrite');tx.objectStore('items').put(row);tx.oncomplete=()=>resolve();tx.onerror=()=>reject(tx.error);tx.onabort=()=>reject(tx.error);});}finally{db.close();}}
async function remove(id:string):Promise<void>{const db=await openDb();try{await new Promise<void>((resolve,reject)=>{const tx=db.transaction('items','readwrite');tx.objectStore('items').delete(id);tx.oncomplete=()=>resolve();tx.onerror=()=>reject(tx.error);tx.onabort=()=>reject(tx.error);});}finally{db.close();}}
// Update an existing queue entry only; a late error from another tab must not resurrect an acknowledged scan.
async function markError(id:string,owner:string,error:string):Promise<void>{
 const db=await openDb();try{await new Promise<void>((resolve,reject)=>{const tx=db.transaction('items','readwrite'),store=tx.objectStore('items'),req=store.get(id);req.onsuccess=()=>{const row=req.result as Row|undefined;if(row?.kind==='scan'&&row.owner===owner)store.put({...row,error});};tx.oncomplete=()=>resolve();tx.onerror=()=>reject(tx.error);tx.onabort=()=>reject(tx.error);});}finally{db.close();}
}
async function queueAtomically(owner:string, scan:{action:'check_in'|'check_out';captured_at:string;latitude:number;longitude:number;accuracy_meters:number;qr_token:string}):Promise<void>{
 const db=await openDb();try{await new Promise<void>((resolve,reject)=>{let failure='Bukti tidak dapat disimpan.';const tx=db.transaction('items','readwrite'),store=tx.objectStore('items'),req=store.index('owner').getAll(owner);req.onsuccess=()=>{const rows=req.result as Row[],device=rows.find((r):r is Device=>r.kind==='device');if(!device||device.expires_at<=Date.now()){failure='Perangkat belum disiapkan atau kedaluwarsa. Sambungkan internet untuk menyiapkannya.';tx.abort();return;}if(rows.filter(r=>r.kind==='scan').length>=50){failure='Antrean penuh. Sinkronkan sebelum menambah bukti.';tx.abort();return;}store.add({id:crypto.randomUUID(),owner,kind:'scan',...scan,device_key:device.device_key,credential:device.credential} satisfies OfflineScan);};tx.oncomplete=()=>resolve();tx.onerror=()=>reject(tx.error??new Error(failure));tx.onabort=()=>reject(new Error(failure));});}finally{db.close();}
}
async function replaceDevice(device:Device):Promise<void>{
 const db=await openDb();try{await new Promise<void>((resolve,reject)=>{const tx=db.transaction('items','readwrite');const store=tx.objectStore('items');const cursor=store.index('owner').openCursor(IDBKeyRange.only(device.owner));cursor.onsuccess=()=>{const current=cursor.result;if(!current)return;const row=current.value as Row;if(row.kind==='scan' && row.device_key===device.device_key)current.update({...row,credential:device.credential});current.continue();};store.put(device);tx.oncomplete=()=>resolve();tx.onerror=()=>reject(tx.error);tx.onabort=()=>reject(tx.error);});}finally{db.close();}
}
async function prepareDeviceUnlocked(session:CurrentSession):Promise<void>{
 const owner=ownerKey(session);const rows=await readRows(owner);const old=rows.find((r):r is Device=>r.kind==='device');
 if(old && old.expires_at>Date.now()+86400000){if(old.user_name!==session.user.full_name || old.company_name!==session.company.name)await put({...old,user_name:session.user.full_name,company_name:session.company.name});return;}
 const device_key=old?.device_key??`web-${crypto.randomUUID()}-${crypto.randomUUID()}`;
 const response=await request<{credential:string;credential_expires_in_days:number}>('/v1/devices/sync/register',{method:'POST',body:JSON.stringify({device_key,label:'Browser presensi',platform:'web'})});
 await replaceDevice({id:`device:${owner}`,owner,kind:'device',device_key,credential:response.credential,expires_at:Date.now()+response.credential_expires_in_days*86400000,user_name:session.user.full_name,company_name:session.company.name});
}
export async function prepareOfflineDevice(session:CurrentSession):Promise<void>{
 const owner=ownerKey(session);
 if(navigator.locks)await navigator.locks.request(`paspapan-offline-device:${owner}`,()=>prepareDeviceUnlocked(session));
 else await prepareDeviceUnlocked(session);
}
export async function pendingOfflineScans(session:CurrentSession):Promise<OfflineScan[]>{return (await readRows(ownerKey(session))).filter((r):r is OfflineScan=>r.kind==='scan').sort((a,b)=>a.captured_at.localeCompare(b.captured_at));}
export async function saveOfflineScan(session:CurrentSession, scan:{action:'check_in'|'check_out';captured_at:string;latitude:number;longitude:number;accuracy_meters:number;qr_token:string}):Promise<void>{
 await queueAtomically(ownerKey(session),scan);
}
export async function discardOfflineScan(session:CurrentSession,id:string):Promise<void>{const items=await pendingOfflineScans(session);if(items.some(item=>item.id===id))await remove(id);}
export async function syncOfflineScans(session:CurrentSession,stillCurrent:()=>boolean):Promise<void>{
 for(const item of await pendingOfflineScans(session)){
  if(!stillCurrent())return;
  if(item.error)continue;
  try{
   const response=await request<{id:string;status:string}>('/v1/devices/sync/offline-attendance',{method:'POST',body:JSON.stringify({device_key:item.device_key,credential:item.credential,idempotency_key:item.id,action:item.action,captured_at:item.captured_at,latitude:item.latitude,longitude:item.longitude,accuracy_meters:item.accuracy_meters,qr_token:item.qr_token})});
   if(!response.id || !['pending_review','accepted','rejected'].includes(response.status))throw new Error('Respons sinkronisasi tidak valid.');
   await remove(item.id);
  }catch(cause){if(cause instanceof ApiError && [400,409].includes(cause.status)){await markError(item.id,item.owner,cause.message);continue;}throw cause;}
 }
}
