import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatCents, rupiahToCents } from '../src/lib/cents.mjs';

test('formats exact cents beyond JavaScript safe integers', () => {
  assert.equal(formatCents('9007199254741093'), 'Rp 90.071.992.547.410,93');
  assert.equal(formatCents('-123'), '-Rp 1,23');
  assert.equal(formatCents('0'), 'Rp 0');
  assert.equal(formatCents('-000'), 'Rp 0');
  assert.equal(formatCents('12.5'), '—');
});

test('parses decimal rupiah exactly and rejects unsafe or ambiguous amounts', () => {
  assert.equal(rupiahToCents('1.01'), 101);
  assert.equal(rupiahToCents('1,1'), 110);
  assert.equal(rupiahToCents('0.01'), 1);
  assert.equal(rupiahToCents('1.005'), null);
  assert.equal(rupiahToCents('90071992547409.92'), null);
  assert.equal(rupiahToCents('-1'), null);
  assert.equal(rupiahToCents(''), null);
});
