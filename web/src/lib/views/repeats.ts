// How often something repeats, as people type it ("every 2 months on the first
// Friday") and as the server keeps it: an iCalendar recurrence rule. The server
// works out the dates.

import { RRule } from 'rrule';

/** The last Monday to Friday of the month: the library has no words for it. */
const LAST_WEEKDAY = 'BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1';

const ORDINALS: Record<string, string> = {
	first: '1st',
	second: '2nd',
	third: '3rd',
	fourth: '4th',
	fifth: '5th'
};

/** As the library reads it. */
function reworded(text: string): string {
	let t = text.trim().toLowerCase().replace(/\s+/g, ' ').replace(/\.$/, '');
	for (const [word, n] of Object.entries(ORDINALS))
		t = t.replaceAll(new RegExp(`\\b${word}\\b`, 'g'), n);
	t = t
		.replace(/^(daily|weekly|monthly|yearly|quarterly)\b/, (w) =>
			w === 'daily' ? 'every day' : w === 'quarterly' ? 'every 3 months' : `every ${w.slice(0, -2)}`
		)
		.replace(/\bevery other\b/, 'every 2')
		.replace(/\bquarter\b/, '3 months')
		// "The 1st Friday of every month".
		.replace(/^(?:on )?(?:the )?(.+) of (every .+)$/, '$2 on the $1')
		.replace(/^(?:on )?(?:the )?(.+) of the month$/, 'every month on the $1')
		// "Every year on February 10", "every February 10".
		.replace(/^every year (?:on|in) /, 'every ')
		.replace(
			/\b(?:on )?([a-z]{3,}) (\d{1,2})(?:st|nd|rd|th)?$/,
			(all, word: string, day: string) => (MONTH.test(word) ? `${word} on the ${day}` : all)
		)
		.replace(/\b(\d{1,2})(?= and |, |$)/g, (n) => nth(parseInt(n, 10)));
	return t.startsWith('every ') ? t : `every ${t}`;
}

const MONTH = /^(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*$/;

const nth = (n: number) => {
	const teen = n % 100 >= 11 && n % 100 <= 13;
	return `${n}${teen ? 'th' : (['th', 'st', 'nd', 'rd'][n % 10] ?? 'th')}`;
};

/** The words that say something, alike however they're written. */
const said = (text: string) =>
	text
		.toLowerCase()
		.split(/[^a-z0-9]+/)
		.filter((w) => w && !/^(every|on|the|and|in|of|days?|years?|weeks?|months?)$/.test(w))
		.map((w) => (/^\d/.test(w) ? w : w.replace(/s$/, '').slice(0, 3)))
		.sort()
		.join(' ');

const parsed = (text: string): RRule | undefined => {
	try {
		const options = RRule.parseText(text);
		return options ? new RRule(options) : undefined;
	} catch {
		return undefined;
	}
};

const bare = (r: RRule) => RRule.optionsToString(r.origOptions).replace(/^RRULE:/, '');

/** A rule's parts, alike whatever their order. */
const parts = (rule = '') =>
	rule
		.replace(/^RRULE:/i, '')
		.replaceAll('+', '')
		.split(';')
		.filter((p) => p !== 'INTERVAL=1')
		.map((p) => p.split(/[=,]/).sort().join())
		.sort()
		.join(';');

/** The rule `text` says, unless it can't be read whole. A rule is itself. */
export function ruleOf(text: string): string | undefined {
	if (/^(rrule:)?freq=/i.test(text.trim())) return text.trim();
	const t = reworded(text);
	const weekday = t.replace(/ on (?:the )?last (?:week|work|working |business )day$/, '');
	const r = parsed(weekday);
	if (!r) return undefined;
	// What it doesn't know it skips: nothing said may be missing.
	if (said(words(r)) !== said(weekday)) return undefined;
	if (weekday === t) return bare(r);
	const plain = !r.origOptions.byweekday && !r.origOptions.bymonthday;
	return plain && r.options.freq === RRule.MONTHLY ? `${bare(r)};${LAST_WEEKDAY}` : undefined;
}

/** The library's own words, as they'd be typed. */
const words = (r: RRule) =>
	r
		.toText()
		.replace(/^every week on (\w+)$/, 'every $1')
		.replace(/^(every \d+ years) (?=[A-Z])/, '$1 in ')
		.replace(/\blast$/, 'last day');

/** `every 2 months on the 1st Friday`: what `ruleOf` reads back; one it has no
 * words for, as it is. */
export function textOf(rule: string): string {
	try {
		const last = rule.includes(LAST_WEEKDAY);
		const r = RRule.fromString(last ? rule.replace(`;${LAST_WEEKDAY}`, '') : rule);
		const text = words(r) + (last ? ' on the last weekday' : '');
		return parts(ruleOf(text)) === parts(rule) ? text : rule;
	} catch {
		return rule;
	}
}

const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const MONTHS = 'Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec'.split(' ');

/** `Every month on the 1st`: with the day its first due date gives it, if the
 * rule names none. */
export function scheduleName({ rule, first_due }: { rule: string; first_due: string }): string {
	const text = textOf(rule);
	const [y, m, d] = first_due.split('-').map((x) => parseInt(x, 10));
	const day = () => {
		if (text === rule || / on | on$/.test(text)) return '';
		if (/^every (week|\d+ weeks)$/.test(text))
			return ` on ${WEEKDAYS[new Date(Date.UTC(y, m - 1, d)).getUTCDay()]}`;
		if (/^every (year|\d+ years)$/.test(text)) return ` on ${MONTHS[m - 1]} ${d}`;
		return / (month|months)$/.test(text) || rule.includes('BYMONTH=') ? ` on the ${nth(d)}` : '';
	};
	return text.charAt(0).toUpperCase() + text.slice(1) + day();
}
