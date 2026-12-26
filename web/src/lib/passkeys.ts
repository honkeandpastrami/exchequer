// Signing in with a passkey, and registering one.

import { api, done, ok } from './api/client';
import { signIn } from './session.svelte';
import { backups } from './backups.svelte';
import {
	creationOptions,
	credentialJson,
	deviceName,
	requestOptions,
	secretOf,
	secretOptions
} from './webauthn';

type Json = Record<string, unknown>;

/** The browser's error, said plainly. */
function cancelled(e: unknown): never {
	if (e instanceof DOMException && e.name === 'NotAllowedError')
		throw new Error('Cancelled, or no passkey for this site on this device.');
	throw e;
}

/** Registers a passkey on this device with an invite, and signs in as its user. */
export async function register(invite: string): Promise<void> {
	const start = ok(await api.POST('/api/v1/auth/register', { body: { invite } }));
	const credential = (await navigator.credentials
		.create(creationOptions(start.options as Json))
		.catch(cancelled)) as PublicKeyCredential;
	const session = ok(
		await api.POST('/api/v1/auth/register/{id}', {
			params: { path: { id: start.id } },
			body: {
				credential: credentialJson(credential),
				name: deviceName(navigator.userAgent),
				backup_secret: secretOf(credential)
			}
		})
	);
	signIn(session.token);
}

/** Signs in with a passkey this device holds for the server. */
export async function signInWithPasskey(): Promise<void> {
	const start = ok(await api.POST('/api/v1/auth/sign-in'));
	const credential = (await navigator.credentials
		.get(requestOptions(start.options as Json))
		.catch(cancelled)) as PublicKeyCredential;
	const session = ok(
		await api.POST('/api/v1/auth/sign-in/{id}', {
			params: { path: { id: start.id } },
			body: { credential: credentialJson(credential), backup_secret: secretOf(credential) }
		})
	);
	signIn(session.token);
}

/** A passkey's secret, for backups in the cloud. */
async function askSecret(): Promise<{ id: string; secret: string }> {
	const credential = (await navigator.credentials
		.get(secretOptions())
		.catch(cancelled)) as PublicKeyCredential;
	const secret = secretOf(credential);
	if (!secret) throw new Error('This passkey can’t lock or open backups in this browser.');
	return { id: credential.id, secret };
}

/** Lets a passkey of yours open the backups in the cloud from now on. */
export async function lockBackups(): Promise<void> {
	const { id, secret } = await askSecret();
	backups.status = ok(
		await api.POST('/api/v1/backups/passkey', {
			body: { credential_id: id, backup_secret: secret }
		})
	);
}

/** Opens the backup that the restore with this code waits for. */
export async function openBackup(code: string): Promise<void> {
	const { secret } = await askSecret();
	done(await api.POST('/api/v1/auth/open-backup', { body: { code, backup_secret: secret } }));
}
