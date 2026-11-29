/**
 * Which program the interface is built for: the desktop and Android app
 * (Tauri, or the mock in a plain browser) or the browser version, served
 * by mocky-mail-server (`npm run build:web`).
 */
export function isWeb(): boolean {
  return import.meta.env.VITE_MOCKY_TARGET === 'web';
}
