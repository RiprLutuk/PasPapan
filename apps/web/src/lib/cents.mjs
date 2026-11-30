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
