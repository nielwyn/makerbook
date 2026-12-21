// String-only decimal formatting (01 §2/§7): money is never converted to a JS number.
import type { Decimal } from './types';

interface ParsedDecimal {
	neg: boolean;
	int: string; // digits, no leading zeros except a single "0"
	frac: string; // digits, may be empty
}

const DECIMAL_RE = /^([+-])?(\d*)(?:\.(\d*))?$/;

/** Parses a plain decimal string ("-12.50", "+3", ".5"). Null when it is not one. */
export function parseDecimal(s: Decimal): ParsedDecimal | null {
	const m = DECIMAL_RE.exec(s.trim());
	if (!m) return null;
	const intRaw = m[2] ?? '';
	const fracRaw = m[3] ?? '';
	if (intRaw === '' && fracRaw === '') return null;
	const int = intRaw.replace(/^0+/, '') || '0';
	return { neg: m[1] === '-', int, frac: fracRaw };
}

/** Adds one to a string of decimal digits ("199" → "200", "9" → "10"). */
function incrementDigits(d: string): string {
	const out = d.split('');
	let i = out.length - 1;
	while (i >= 0) {
		if (out[i] === '9') {
			out[i] = '0';
			i--;
		} else {
			out[i] = String.fromCharCode((out[i] ?? '0').charCodeAt(0) + 1);
			return out.join('');
		}
	}
	return '1' + out.join('');
}

function groupThousands(int: string): string {
	return int.replace(/\B(?=(\d{3})+(?!\d))/g, ',');
}

/**
 * Formats a decimal string with exactly `dp` fraction digits, rounding half away from zero,
 * with thousands separators. "-0" (after rounding) becomes "0". Non-decimal input is returned as is.
 */
export function fmtDecimal(s: Decimal, dp: number): string {
	const p = parseDecimal(s);
	if (!p) return s;
	const places = Math.max(0, Math.floor(dp));
	let digits = p.int + p.frac.padEnd(places, '0').slice(0, places);
	const next = p.frac.charAt(places);
	if (next !== '' && next >= '5') digits = incrementDigits(digits);
	const intLen = digits.length - places;
	const int = digits.slice(0, intLen).replace(/^0+/, '') || '0';
	const frac = digits.slice(intLen);
	const isZero = /^0*$/.test(int + frac);
	const sign = p.neg && !isZero ? '-' : '';
	return sign + groupThousands(int) + (places > 0 ? '.' + frac : '');
}

/** Percent value ("12.5" = 12.5%) → "12.50%". */
export function fmtPct(s: Decimal, dp = 2): string {
	const out = fmtDecimal(s, dp);
	return parseDecimal(s) ? out + '%' : out;
}

function pad2(n: number): string {
	return String(n).padStart(2, '0');
}

/** UTC "YYYY-MM-DD HH:mm:ss". */
export function fmtTime(ms: number): string {
	const d = new Date(ms);
	if (isNaN(d.getTime())) return '';
	return (
		`${d.getUTCFullYear()}-${pad2(d.getUTCMonth() + 1)}-${pad2(d.getUTCDate())} ` +
		`${pad2(d.getUTCHours())}:${pad2(d.getUTCMinutes())}:${pad2(d.getUTCSeconds())}`
	);
}

function cmpDigits(a: string, b: string): -1 | 0 | 1 {
	if (a.length !== b.length) return a.length < b.length ? -1 : 1;
	if (a === b) return 0;
	return a < b ? -1 : 1;
}

/** Compares two decimal strings numerically without converting them. Invalid sorts first. */
export function cmpDecimal(a: Decimal, b: Decimal): -1 | 0 | 1 {
	const pa = parseDecimal(a);
	const pb = parseDecimal(b);
	if (!pa || !pb) return !pa && !pb ? 0 : !pa ? -1 : 1;
	const fl = Math.max(pa.frac.length, pb.frac.length);
	const fa = pa.frac.padEnd(fl, '0');
	const fb = pb.frac.padEnd(fl, '0');
	const zeroA = /^0*$/.test(pa.int + fa);
	const zeroB = /^0*$/.test(pb.int + fb);
	const negA = pa.neg && !zeroA;
	const negB = pb.neg && !zeroB;
	if (negA !== negB) return negA ? -1 : 1;
	let c = cmpDigits(pa.int, pb.int);
	if (c === 0) c = fa === fb ? 0 : fa < fb ? -1 : 1;
	return negA ? ((-c || 0) as -1 | 0 | 1) : c;
}

/** Sign of a decimal string: -1, 0 or 1 (0 for invalid). */
export function signDecimal(s: Decimal): -1 | 0 | 1 {
	return parseDecimal(s) ? cmpDecimal(s, '0') : 0;
}

/** Coin amount: up to `maxDp` decimals, trailing zeros trimmed ("0.01500000" → "0.015"). */
export function fmtQty(s: Decimal, maxDp = 8): string {
	const out = fmtDecimal(s, maxDp);
	if (!parseDecimal(s) || !out.includes('.')) return out;
	return out.replace(/0+$/, '').replace(/\.$/, '');
}
