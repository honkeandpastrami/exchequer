import { describe, expect, it } from 'vitest';
import { agentLookup, places } from './agent-lookup';

const BASE = 'https://example.org/books';
const [oauth, openid, own] = places(BASE);
const page = () => new Response('<h1>Hello</h1>');
const metadata = () => Response.json({ issuer: BASE });

/** A domain answering these addresses, and 404 to the rest. */
const site =
	(answers: Record<string, () => Response>, server = BASE) =>
	async (url: string) => {
		if (url === `${BASE}/.well-known/oauth-protected-resource`)
			return Response.json({ resource: `${server}/mcp`, authorization_servers: [server] });
		return answers[url]?.() ?? new Response('', { status: 404 });
	};
const blockedBy = async (answers: Record<string, () => Response>) =>
	(await agentLookup(BASE, site(answers)))?.blockedBy;

describe('agentLookup', () => {
	it('tries what an agent tries', () => {
		expect(places(BASE)).toEqual([
			'https://example.org/.well-known/oauth-authorization-server/books',
			'https://example.org/.well-known/openid-configuration/books',
			'https://example.org/books/.well-known/openid-configuration'
		]);
		expect(places('https://books.example.org')[0]).toBe(
			'https://books.example.org/.well-known/oauth-authorization-server'
		);
	});

	it('works when the root has nothing there, or passes it on', async () => {
		expect(await agentLookup(BASE, site({ [own]: metadata }))).toEqual({
			mcp: `${BASE}/mcp`,
			blockedBy: null
		});
		expect(await blockedBy({ [oauth]: metadata, [openid]: page })).toBeNull();
	});

	it('names the address that answers wrongly', async () => {
		expect(await blockedBy({ [oauth]: page, [own]: metadata })).toBe(oauth);
		expect(await blockedBy({ [openid]: page, [own]: metadata })).toBe(openid);
		const down = () => new Response('', { status: 502 });
		expect(await blockedBy({ [oauth]: down, [own]: metadata })).toBe(oauth);
		const elsewhere = () => {
			throw new TypeError('redirected to another site');
		};
		expect(await blockedBy({ [oauth]: elsewhere, [own]: metadata })).toBe(oauth);
		expect(await blockedBy({})).toBe(own);
	});

	it('says nothing without agents, or from another domain', async () => {
		expect(await agentLookup(BASE, async () => new Response('', { status: 404 }))).toBeNull();
		expect(await agentLookup(BASE, site({}, 'https://other.example'))).toBeNull();
	});
});
