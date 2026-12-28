// Passkeys: the server's ceremony options carry binary fields as
// base64url strings; `navigator.credentials` wants ArrayBuffers, and its
// answer goes back to the server as JSON the same way.

type Json = Record<string, unknown>;

export function toBytes(base64url: string): ArrayBuffer {
	const base64 = base64url.replace(/-/g, '+').replace(/_/g, '/');
	const binary = atob(base64.padEnd(base64.length + ((4 - (base64.length % 4)) % 4), '='));
	const bytes = new Uint8Array(binary.length);
	for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
	return bytes.buffer;
}

export function toBase64url(buffer: ArrayBuffer): string {
	let binary = '';
	for (const b of new Uint8Array(buffer)) binary += String.fromCharCode(b);
	return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

/**
 * Asks the passkey for a secret (the PRF extension): the same one each time,
 * for this site only. Backups in the cloud are locked with it.
 */
const PRF = { prf: { eval: { first: new TextEncoder().encode('exchequer backups') } } };

/** The secret the passkey gave, as base64url; `null` if it or the browser can't. */
export function secretOf(c: PublicKeyCredential): string | null {
	const first = c.getClientExtensionResults().prf?.results?.first;
	if (!first) return null;
	return toBase64url(first as ArrayBuffer);
}

/** Asks for any passkey of this site, only for its secret. */
export function secretOptions(): CredentialRequestOptions {
	return {
		publicKey: {
			challenge: crypto.getRandomValues(new Uint8Array(32)),
			userVerification: 'required',
			extensions: PRF
		}
	};
}

/** The server's `{ publicKey }` for `navigator.credentials.create`. */
export function creationOptions(options: Json): CredentialCreationOptions {
	const o = options.publicKey as Json;
	const user = o.user as Json;
	return {
		publicKey: {
			...(o as unknown as PublicKeyCredentialCreationOptions),
			challenge: toBytes(o.challenge as string),
			user: {
				...(user as unknown as PublicKeyCredentialUserEntity),
				id: toBytes(user.id as string)
			},
			excludeCredentials: ((o.excludeCredentials as Json[] | undefined) ?? []).map((c) => ({
				...(c as unknown as PublicKeyCredentialDescriptor),
				id: toBytes(c.id as string)
			})),
			extensions: { ...(o.extensions as object | undefined), ...PRF }
		}
	};
}

/** The server's `{ publicKey }` for `navigator.credentials.get`. */
export function requestOptions(options: Json): CredentialRequestOptions {
	const o = options.publicKey as Json;
	return {
		publicKey: {
			...(o as unknown as PublicKeyCredentialRequestOptions),
			challenge: toBytes(o.challenge as string),
			allowCredentials: ((o.allowCredentials as Json[] | undefined) ?? []).map((c) => ({
				...(c as unknown as PublicKeyCredentialDescriptor),
				id: toBytes(c.id as string)
			})),
			extensions: { ...(o.extensions as object | undefined), ...PRF }
		}
	};
}

/** The browser's answer, as the server reads it. */
export function credentialJson(c: PublicKeyCredential): Json {
	const r = c.response;
	const response: Json = { clientDataJSON: toBase64url(r.clientDataJSON) };
	if (r instanceof AuthenticatorAttestationResponse) {
		response.attestationObject = toBase64url(r.attestationObject);
		response.transports = r.getTransports?.() ?? [];
	} else if (r instanceof AuthenticatorAssertionResponse) {
		response.authenticatorData = toBase64url(r.authenticatorData);
		response.signature = toBase64url(r.signature);
		response.userHandle = r.userHandle ? toBase64url(r.userHandle) : null;
	}
	// The secret goes apart, if at all.
	const extensions = { ...c.getClientExtensionResults() };
	delete extensions.prf;
	return {
		id: c.id,
		rawId: toBase64url(c.rawId),
		type: c.type,
		response,
		extensions
	};
}

/** What to call a passkey made on this device: `iPhone`, `Mac`… */
export function deviceName(userAgent: string): string {
	for (const [needle, name] of [
		['iPhone', 'iPhone'],
		['iPad', 'iPad'],
		['Android', 'Android'],
		['Macintosh', 'Mac'],
		['Windows', 'Windows'],
		['Linux', 'Linux']
	] as const) {
		if (userAgent.includes(needle)) return name;
	}
	return 'Passkey';
}
