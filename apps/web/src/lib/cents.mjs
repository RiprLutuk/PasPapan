/** Format exact integer cents without converting through a JavaScript number.
 * @param {unknown} value
 */
export function formatCents(value) {
  if (typeof value !== 'string' || !/^-?\d+$/.test(value)) return '—';
  const negative = value.startsWith('-');
  const digits = (negative ? value.slice(1) : value).replace(/^0+(?=\d)/, '').padStart(3, '0');
  const whole = digits.slice(0, -2).replace(/\B(?=(\d{3})+(?!\d))/g, '.');
  const fraction = digits.slice(-2);
  return `${negative && !/^0+$/.test(digits) ? '-' : ''}Rp ${whole}${fraction === '00' ? '' : ',' + fraction}`;
}

/** @param {string} value @returns {number | null} */
export function rupiahToCents(value) {
  if (value.length > 32) return null;
  const match = /^(\d+)(?:[.,](\d{1,2}))?$/.exec(value.trim());
  if (!match) return null;
  const result = BigInt(match[1]) * 100n + BigInt((match[2] ?? '').padEnd(2, '0'));
  return result <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(result) : null;
}

/** @param {number} value @returns {string} */
export function centsToRupiahInput(value) {
  if (!Number.isSafeInteger(value) || value < 0) return '';
  const digits = String(value).padStart(3, '0');
  return `${digits.slice(0, -2)}.${digits.slice(-2)}`;
}

/** @param {string} value @returns {number | null} */
export function signedRupiahToCents(value) {
  const trimmed = value.trim();
  const negative = trimmed.startsWith('-');
  const amount = rupiahToCents(negative ? trimmed.slice(1) : trimmed);
  return amount === null ? null : negative && amount !== 0 ? -amount : amount;
}
