// Decimal strings from archived payroll must never pass through a JavaScript Number.
/** @param {string | null} value @param {string} locale */
export function legacyMoney(value, locale = 'id-ID') {
  if (typeof value !== 'string' || !/^-?\d+(\.\d+)?$/.test(value)) return '—';
  const negative = value.startsWith('-');
  const [whole, fraction] = (negative ? value.slice(1) : value).split('.');
  const indonesian = locale.toLowerCase().startsWith('id');
  const grouped = whole.replace(/\B(?=(\d{3})+(?!\d))/g, indonesian ? '.' : ',');
  return `${negative ? '-' : ''}Rp ${grouped}${fraction === undefined ? '' : (indonesian ? ',' : '.') + fraction}`;
}
