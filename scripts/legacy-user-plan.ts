// Read-only account mapping. The report contains IDs and counts, never names or emails.
import { spawnSync } from 'bun';
import { companyArgument, connectionEnvironment } from './legacy-preflight';

type SourceUser = { id:string; email:string|null; nip:string|null; name:string|null };
type TargetUser = { id:string; email:string; employee_code:string|null; in_tenant:boolean };
const emailKey = (value:string|null) => (value ?? '').trim().toLowerCase();
const codeKey = (value:string|null) => (value ?? '').trim();

export function planUsers(source:SourceUser[], target:TargetUser[]) {
  const emails = new Map<string,number>(), codes = new Map<string,number>(), ids = new Map<string,number>();
  const targetEmails=new Map<string,TargetUser[]>(), targetCodes=new Map<string,TargetUser[]>();
  for(const user of target) {
    const email=emailKey(user.email), code=codeKey(user.employee_code);
    targetEmails.set(email,[...(targetEmails.get(email)??[]),user]);
    if(user.in_tenant && code) targetCodes.set(code,[...(targetCodes.get(code)??[]),user]);
  }
  for (const user of source) {
    const email=emailKey(user.email), code=codeKey(user.nip);
    emails.set(email,(emails.get(email)??0)+1);
    if(code) codes.set(code,(codes.get(code)??0)+1);
    ids.set(user.id,(ids.get(user.id)??0)+1);
  }
  const mappings:{source_id:string;target_id:string}[]=[];
  const counts={matched:0,new_users:0,conflicting:0};
  for (const user of source) {
    const email=emailKey(user.email), code=codeKey(user.nip);
    const sameEmail=targetEmails.get(email)??[];
    const sameCode=targetCodes.get(code)??[];
    const valid=!!user.id && ids.get(user.id)===1 && !!user.name?.trim() && user.name.trim().length<=200 && /^[^\s@]+@[^\s@]+$/.test(email) && email.length<=254 && !!code && code.length<=80 && emails.get(email)===1 && codes.get(code)===1;
    if(!valid || sameEmail.length>1 || sameCode.length>1) {counts.conflicting++;continue;}
    if(sameEmail.length===0 && sameCode.length===0) {counts.new_users++;continue;}
    if(sameEmail.length===1 && sameEmail[0].in_tenant && sameEmail[0].employee_code===code && sameCode.length===1 && sameCode[0].id===sameEmail[0].id) {
      mappings.push({source_id:user.id,target_id:sameEmail[0].id});counts.matched++;continue;
    }
    counts.conflicting++;
  }
  return {mappings,counts};
}

function query<T>(env:Record<string,string>, sql:string):T {
  const result=spawnSync(['psql','-X','-q','-At','-v','ON_ERROR_STOP=1','-c','BEGIN READ ONLY','-c',sql,'-c','ROLLBACK'],{env:{...process.env,...env},stdout:'pipe',stderr:'pipe'});
  if(result.exitCode!==0) throw new Error('Read-only query failed; verify connectivity, permissions, and schema.');
  return JSON.parse(result.stdout.toString().trim()) as T;
}

if(import.meta.main) {
  try {
    const args=process.argv.slice(2);
    if(args.length!==4 || args[0]!=='--company-id' || args[2]!=='--target-company-id' || !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(args[3])) throw new Error('Usage: migration:plan-users --company-id <legacy ID> --target-company-id <UUID>');
    const company=companyArgument(args.slice(0,2)), tenant=args[3];
    const source=connectionEnvironment(process.env.LEGACY_DATABASE_URL);
    const target=connectionEnvironment(process.env.MIGRATION_TARGET_DATABASE_URL);
    if(source.PGHOST===target.PGHOST && source.PGPORT===target.PGPORT && source.PGDATABASE===target.PGDATABASE) throw new Error('Source and target must be separate databases.');
    const exists=query<boolean>(target,`SELECT to_json(EXISTS(SELECT 1 FROM companies WHERE id='${tenant}'::uuid))`);
    if(!exists) throw new Error('Target tenant not found.');
    const sourceExists=query<boolean>(source,`SELECT to_json(EXISTS(SELECT 1 FROM companies WHERE id=${company}))`);
    if(!sourceExists) throw new Error('Source company not found.');
    const users=query<SourceUser[]>(source,`SELECT COALESCE(json_agg(json_build_object('id',id::text,'email',email,'nip',nip,'name',name)),'[]'::json) FROM users WHERE company_id=${company}`);
    const targets=query<TargetUser[]>(target,`SELECT COALESCE(json_agg(json_build_object('id',u.id::text,'email',u.email,'in_tenant',m.user_id IS NOT NULL,'employee_code',p.employee_code)),'[]'::json) FROM users u LEFT JOIN company_memberships m ON m.user_id=u.id AND m.company_id='${tenant}'::uuid LEFT JOIN employee_profiles p ON p.user_id=u.id AND p.company_id=m.company_id`);
    const plan=planUsers(users,targets);
    console.log(JSON.stringify({format_version:1,mode:'read-only user mapping',source_company_id:company,target_company_id:tenant,...plan,source_modified:false,target_modified:false,notes:['Existing matches are candidates only; review before use.','New users require explicit owner and role policy and a password-reset plan.','Attendance, payroll, attachments and other domains are not covered.']},null,2));
  } catch(error) { console.error(error instanceof Error?error.message:'Planning failed.');process.exitCode=1; }
}
