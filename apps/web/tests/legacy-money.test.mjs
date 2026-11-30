import { test } from 'node:test';
import assert from 'node:assert/strict';
import { legacyMoney } from '../src/lib/legacy-money.mjs';
test('formats historical decimals without converting to floating point', () => {
  assert.equal(legacyMoney('12345678901234567890.123456789', 'id-ID'), 'Rp 12.345.678.901.234.567.890,123456789');
  assert.equal(legacyMoney('-1234.50', 'en-US'), '-Rp 1,234.50');
  assert.equal(legacyMoney(null), '—');
  assert.equal(legacyMoney('1e3'), '—');
});
