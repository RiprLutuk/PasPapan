import { test } from 'node:test';
import assert from 'node:assert/strict';
import { csvCell } from '../src/lib/csv.mjs';

test('CSV cells quote content and neutralize spreadsheet formulas after whitespace', () => {
	assert.equal(csvCell('001234'), '"001234"');
	assert.equal(csvCell('=1+1'), '"\'=1+1"');
	assert.equal(csvCell('  @SUM(1)'), '"\'  @SUM(1)"');
	assert.equal(csvCell('\ttext'), '"\'\ttext"');
	assert.equal(csvCell('\n=1+1'), '"\'\n=1+1"');
	assert.equal(csvCell('a,"b"'), '"a,""b"""');
});
