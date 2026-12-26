import { describe, expect, it, vi } from 'vitest';
import {
	creationOptions,
	credentialJson,
	deviceName,
	requestOptions,
	secretOf,
	toBase64url,
	toBytes
} from './webauthn';

const bytes = (b: ArrayBuffer | BufferSource) => [...new Uint8Array(b as ArrayBuffer)];

describe('base64url', () => {
	it('round-trips any bytes, without padding', () => {
		for (const raw of [[], [0], [251, 255], [1, 2, 3, 4, 5], [...Array(256).keys()]]) {
			const text = toBase64url(new Uint8Array(raw).buffer);
			expect(text).not.toMatch(/[+/=]/);
			expect(bytes(toBytes(text))).toEqual(raw);
		}
	});
});

describe('ceremony options', () => {
	it('turn base64url fields into bytes for the browser', () => {
		const create = creationOptions({
			publicKey: {
				challenge: 'AQID',
				rp: { id: 'books.example.org', name: 'Exchequer' },
				user: { id: '-_8', name: 'Alex', displayName: 'Alex' },
				excludeCredentials: [{ type: 'public-key', id: 'BAU' }]
			}
		}).publicKey!;
		expect(bytes(create.challenge)).toEqual([1, 2, 3]);
		expect(bytes(create.user.id)).toEqual([251, 255]);
		expect(create.user.name).toBe('Alex');
		expect(bytes(create.excludeCredentials![0].id)).toEqual([4, 5]);

		const get = requestOptions({
			publicKey: { challenge: 'AQID', rpId: 'books.example.org' }
		}).publicKey!;
		expect(bytes(get.challenge)).toEqual([1, 2, 3]);
		expect(get.allowCredentials).toEqual([]);
		expect(get.rpId).toBe('books.example.org');
	});
});

describe('deviceName', () => {
	it('names the device from its user agent', () => {
		expect(deviceName('Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X)')).toBe('iPhone');
		expect(deviceName('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)')).toBe('Mac');
		expect(deviceName('curl/8')).toBe('Passkey');
	});
});

describe('the secret for backups', () => {
	const answer = (prf?: object) =>
		({
			id: 'x',
			rawId: new ArrayBuffer(1),
			type: 'public-key',
			response: { clientDataJSON: new ArrayBuffer(1) },
			getClientExtensionResults: () => ({ prf, credProps: { rk: true } })
		}) as unknown as PublicKeyCredential;

	it('is read apart from the answer', () => {
		vi.stubGlobal('AuthenticatorAttestationResponse', class {});
		vi.stubGlobal('AuthenticatorAssertionResponse', class {});
		const c = answer({ results: { first: new Uint8Array([1, 2, 3]).buffer } });
		expect(secretOf(c)).toBe('AQID');
		expect(credentialJson(c).extensions).toEqual({ credProps: { rk: true } });
		vi.unstubAllGlobals();
	});

	it('may be missing', () => {
		expect(secretOf(answer())).toBe(null);
		expect(secretOf(answer({ enabled: true }))).toBe(null);
	});
});
