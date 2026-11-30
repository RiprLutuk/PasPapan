import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatCents } from '../src/lib/cents.mjs';

test('formats exact cents beyond JavaScript safe integers', () => {
  assert.equal(formatCents('9007199254741093'), 'Rp 90.071.992.547.410,93');
  assert.equal(formatCents('-123'), '-Rp 1,23');
  assert.equal(formatCents('0'), 'Rp 0');
  assert.equal(formatCents('-000'), 'Rp 0');
  assert.equal(formatCents('12.5'), '—');
});
