import prettier from 'eslint-config-prettier';
import path from 'node:path';
import js from '@eslint/js';
import svelte from 'eslint-plugin-svelte';
import { defineConfig, includeIgnoreFile } from 'eslint/config';
import globals from 'globals';
import ts from 'typescript-eslint';

const gitignorePath = path.resolve(import.meta.dirname, '.gitignore');

// One date system: a page never adds a date control of its own.
const noDates = {
	selector:
		"SvelteAttribute[key.name='type'] > SvelteLiteral[value=/^(date|month|week|datetime-local|time)$/]",
	message: 'Use DateStepper, MonthRange or DateField from src/lib/components/dates/.'
};

// One look for buttons: a page never draws its own.
const noButtons = [
	"SvelteElement[name.name='button']",
	"SvelteElement[name.name='input'] SvelteAttribute[key.name='type'] > SvelteLiteral[value=/^(button|submit|reset)$/]",
	"SvelteAttribute[key.name='role'] > SvelteLiteral[value='button']"
].map((selector) => ({ selector, message: 'Use Button from src/lib/components/Button.svelte.' }));

export default defineConfig(
	includeIgnoreFile(gitignorePath),
	js.configs.recommended,
	ts.configs.recommended,
	svelte.configs.recommended,
	prettier,
	svelte.configs.prettier,
	{
		languageOptions: { globals: { ...globals.browser, ...globals.node } },
		rules: {
			// typescript-eslint strongly recommend that you do not use the no-undef lint rule on TypeScript projects.
			// see: https://typescript-eslint.io/troubleshooting/faqs/eslint/#i-get-errors-from-the-no-undef-rule-about-global-variables-not-being-defined-even-though-there-are-no-typescript-errors
			'no-undef': 'off'
		}
	},
	{
		files: ['**/*.svelte', '**/*.svelte.ts', '**/*.svelte.js'],
		languageOptions: {
			parserOptions: {
				projectService: true,
				extraFileExtensions: ['.svelte'],
				parser: ts.parser
			}
		}
	},
	{
		rules: {
			// No floats near money: amounts stay decimal strings,
			// and arithmetic goes through src/lib/money.ts.
			'no-restricted-globals': [
				'error',
				{ name: 'parseFloat', message: 'Amounts stay strings: use src/lib/money.ts.' },
				{ name: 'Number', message: 'Amounts stay strings: use src/lib/money.ts.' }
			]
		}
	},
	{
		files: ['**/*.svelte'],
		rules: {
			'no-restricted-syntax': ['error', noDates, ...noButtons]
		}
	},
	{
		// What draws its own: Button itself, and controls you pick a value with.
		files: [
			'src/lib/components/{Button,FilterChip,StateCounts,SuggestionBadge,Tags}.svelte',
			'src/lib/components/dates/Calendar.svelte'
		],
		rules: { 'no-restricted-syntax': ['error', noDates] }
	}
);
