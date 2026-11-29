import { expect, test } from 'bun:test';
import { planUsers } from './legacy-user-plan';

test('maps only unambiguous users already in the selected tenant', () => {
  const result = planUsers([
    {id:'legacy-1', email:' ALICE@example.test ', nip:'A1', name:'Alice'},
    {id:'legacy-2', email:'bob@example.test', nip:'B1', name:'Bob'},
    {id:'legacy-3', email:'outside@example.test', nip:'C1', name:'Other'},
    {id:'legacy-4', email:'new@example.test', nip:'D1', name:'New'},
  ], [
    {id:'target-1', email:'alice@example.test', employee_code:'A1', in_tenant:true},
    {id:'target-2', email:'bob@example.test', employee_code:'different', in_tenant:true},
    {id:'target-3', email:'outside@example.test', employee_code:null, in_tenant:false},
  ]);
  expect(result.mappings).toEqual([{source_id:'legacy-1',target_id:'target-1'}]);
  expect(result.counts).toEqual({matched:1, new_users:1, conflicting:2});
});

test('duplicates and missing identifiers block automatic mapping', () => {
  const result=planUsers([
    {id:'1',email:'same@example.test',nip:'A',name:'One'},
    {id:'2',email:'SAME@example.test',nip:'B',name:'Two'},
    {id:'3',email:'third@example.test',nip:'A',name:'Three'},
    {id:'4',email:'invalid',nip:null,name:''},
  ], []);
  expect(result.mappings).toEqual([]);
  expect(result.counts).toEqual({matched:0,new_users:0,conflicting:4});
});

test('a new email cannot claim an existing employee code', () => {
  const result=planUsers([{id:'1',email:'new@example.test',nip:'A',name:'New'}],
    [{id:'existing',email:'existing@example.test',employee_code:'A',in_tenant:true}]);
  expect(result.counts.conflicting).toBe(1);
  expect(result.mappings).toEqual([]);
});
