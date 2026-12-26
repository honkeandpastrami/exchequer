// Where agents connect, and whether they can find the sign-in from there. An
// agent knows only the MCP address: it looks for the sign-in at the domain's
// root first, which the reverse proxy may answer itself. This looks in the
// same places, in the same order (MCP, "Authorization Server Discovery").

type Fetch = (url: string, init: RequestInit) => Promise<Response>;

export interface AgentLookup {
	/** The address to give an agent. */
	mcp: string;
	/** The address whose answer stops the lookup; null when it works. */
	blockedBy: string | null;
}

/** The addresses an agent tries for a server, in order. */
export function places(server: string): string[] {
	const { origin, pathname } = new URL(server);
	const path = pathname.replace(/\/$/, '');
	const at = (p: string) => `${origin}${p}`;
	const [oauth, openid] = [
		'/.well-known/oauth-authorization-server',
		'/.well-known/openid-configuration'
	];
	return path ? [at(oauth + path), at(openid + path), at(path + openid)] : [at(oauth), at(openid)];
}

const get = async (fetch: Fetch, url: string) =>
	fetch(url, { headers: { Accept: 'application/json' }, cache: 'no-store' });

/**
 * Looks from the web app's address, `base`; null if the server takes no
 * agents, or is known by another domain than this one, which can't be read
 * from here.
 */
export async function agentLookup(base: string, fetch: Fetch): Promise<AgentLookup | null> {
	const described = await get(fetch, `${base}/.well-known/oauth-protected-resource`);
	if (!described.ok) return null;
	const { resource, authorization_servers } = await described.json();
	const server: string = authorization_servers[0];
	if (new URL(server).origin !== new URL(base).origin) return null;

	const tried = places(server);
	for (const url of tried) {
		try {
			const r = await get(fetch, url);
			if (r.ok) {
				const found = (await r.json()).issuer === server;
				return { mcp: resource, blockedBy: found ? null : url };
			}
			if (r.status >= 500) return { mcp: resource, blockedBy: url };
		} catch {
			// Not JSON, or a redirect to another site.
			return { mcp: resource, blockedBy: url };
		}
	}
	return { mcp: resource, blockedBy: tried[tried.length - 1] };
}
