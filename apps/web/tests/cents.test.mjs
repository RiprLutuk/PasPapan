import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatCents, rupiahToCents, centsToRupiahInput, signedRupiahToCents } from '../src/lib/cents.mjs';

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

test('preserves exact cents when editing a price', () => {
  for (const value of [0, 1, 101, 1005, Number.MAX_SAFE_INTEGER]) {
    assert.equal(rupiahToCents(centsToRupiahInput(value)), value);
  }
  assert.equal(centsToRupiahInput(-1), '');
});

test('parses signed bank balances without rounding', () => {
  assert.equal(signedRupiahToCents('-1,01'), -101);
  assert.equal(signedRupiahToCents('-0.00'), 0);
  assert.equal(signedRupiahToCents('-1.005'), null);
});
