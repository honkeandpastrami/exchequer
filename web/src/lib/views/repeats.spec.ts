import { describe, expect, it } from 'vitest';
import { ruleOf, scheduleName, textOf } from './repeats';

/** A rule's parts, whatever their order. */
const parts = (rule: string | undefined) => rule?.replaceAll('+', '').split(';').sort().join(';');

describe('how often something repeats', () => {
	it.each([
		['every month', 'FREQ=MONTHLY'],
		['Every 2 weeks', 'FREQ=WEEKLY;INTERVAL=2'],
		['every other week', 'FREQ=WEEKLY;INTERVAL=2'],
		['every 10 days', 'FREQ=DAILY;INTERVAL=10'],
		['monthly', 'FREQ=MONTHLY'],
		['quarterly', 'FREQ=MONTHLY;INTERVAL=3'],
		['every friday', 'FREQ=WEEKLY;BYDAY=FR'],
		['every year in February', 'FREQ=YEARLY;BYMONTH=2'],
		['every February', 'FREQ=YEARLY;BYMONTH=2'],
		['every year on Feb 10', 'FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=10'],
		['every February 10th', 'FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=10'],
		['every 2 months on the first Friday', 'FREQ=MONTHLY;INTERVAL=2;BYDAY=1FR'],
		['first Friday of every other month', 'FREQ=MONTHLY;INTERVAL=2;BYDAY=1FR'],
		['every month on the last Friday', 'FREQ=MONTHLY;BYDAY=-1FR'],
		['every month on the last day', 'FREQ=MONTHLY;BYMONTHDAY=-1'],
		['last day of the month', 'FREQ=MONTHLY;BYMONTHDAY=-1'],
		['every month on the 15th and last day', 'FREQ=MONTHLY;BYMONTHDAY=15,-1'],
		['the 1st and 15th of every month', 'FREQ=MONTHLY;BYMONTHDAY=1,15'],
		['every month on 1 and 15', 'FREQ=MONTHLY;BYMONTHDAY=1,15'],
		['every month on the last weekday', 'FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1'],
		['last weekday of every month', 'FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1'],
		[
			'every January, April, June and September on the 15th',
			'FREQ=YEARLY;BYMONTH=1,4,6,9;BYMONTHDAY=15'
		],
		['FREQ=YEARLY;BYWEEKNO=3', 'FREQ=YEARLY;BYWEEKNO=3']
	])('reads %s', (text, rule) => {
		expect(parts(ruleOf(text))).toBe(parts(rule));
	});

	it.each([
		'',
		'every',
		'bananas',
		'every bananas',
		'every month on the 15th blah',
		'every month on the 1st and 3rd Friday',
		'every week on Tuesday at 5',
		'every year on the last weekday'
	])('does not guess at %s', (text) => {
		expect(ruleOf(text)).toBeUndefined();
	});

	it.each([
		['FREQ=MONTHLY', 'every month'],
		['FREQ=MONTHLY;INTERVAL=2;BYDAY=1FR', 'every 2 months on the 1st Friday'],
		['FREQ=MONTHLY;BYMONTHDAY=15,-1', 'every month on the 15th and last day'],
		['FREQ=YEARLY;INTERVAL=2;BYMONTH=2', 'every 2 years in February'],
		['FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1', 'every month on the last weekday'],
		['FREQ=WEEKLY;BYDAY=FR', 'every Friday'],
		['FREQ=YEARLY;BYWEEKNO=3', 'FREQ=YEARLY;BYWEEKNO=3'],
		['FREQ=MONTHLY;BYDAY=MO,WE;BYSETPOS=1', 'FREQ=MONTHLY;BYDAY=MO,WE;BYSETPOS=1']
	])('writes %s so that it reads back the same', (rule, text) => {
		expect(textOf(rule)).toBe(text);
		expect(parts(ruleOf(text))).toBe(parts(rule));
	});

	it('names the day the first due date gives it', () => {
		const at = (rule: string, first_due: string) => scheduleName({ rule, first_due });
		expect(at('FREQ=MONTHLY', '2026-01-01')).toBe('Every month on the 1st');
		expect(at('FREQ=MONTHLY;INTERVAL=3', '2026-01-23')).toBe('Every 3 months on the 23rd');
		expect(at('FREQ=WEEKLY;INTERVAL=2', '2026-01-02')).toBe('Every 2 weeks on Friday');
		expect(at('FREQ=YEARLY', '2026-04-15')).toBe('Every year on Apr 15');
		expect(at('FREQ=YEARLY;BYMONTH=2', '2026-01-10')).toBe('Every February on the 10th');
		expect(at('FREQ=DAILY;INTERVAL=10', '2026-04-15')).toBe('Every 10 days');
		expect(at('FREQ=MONTHLY;BYDAY=1FR', '2026-04-15')).toBe('Every month on the 1st Friday');
	});
});
