/**
 * Stops Safari on iPhone and iPad from zooming in on a field smaller than
 * 16px when it's focused. Pinching still zooms there; elsewhere this setting
 * would stop it, so only they get it.
 */
export function keepZoom() {
	const { userAgent, maxTouchPoints } = navigator;
	const iPad = userAgent.includes('Macintosh') && maxTouchPoints > 1;
	if (!iPad && !/iPhone|iPad|iPod/.test(userAgent)) return;
	const viewport = document.querySelector<HTMLMetaElement>('meta[name="viewport"]');
	if (viewport) viewport.content += ', maximum-scale=1';
}
