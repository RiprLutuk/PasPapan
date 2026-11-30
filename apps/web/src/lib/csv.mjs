/**
 * Quote a spreadsheet cell and prevent untrusted text from becoming a formula.
 * @param {string | null | undefined} input
 * @returns {string}
 */
export function csvCell(input) {
	const value = String(input ?? '');
	const dangerous = /^[\t\r\n]/.test(value) || /^[=+@-]/.test(value.trimStart());
	return `"${(dangerous ? "'" : '') + value.replaceAll('"', '""')}"`;
}
