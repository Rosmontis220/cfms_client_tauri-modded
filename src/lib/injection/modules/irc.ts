import type { CustomModule } from '../types';

/**
 * Libera Chat client.
 *
 * The session lives in Rust (`src-tauri/src/irc.rs`) and talks to IRC over its
 * own TCP/TLS socket, so this page works whether or not a CFMS server is
 * connected. It is listed above the server chat room, matching the original
 * sidebar placement.
 */
export const irc: CustomModule = {
  id: 'irc',
  navigationItems: [
    {
      id: 'irc',
      labelKey: 'irc.title',
      href: '/home/irc',
      icon: 'groups',
      exact: true,
      slot: 'belowFavorites',
    },
  ],
  routeTitles: [{ path: '/home/irc', titleKey: 'irc.title' }],
  async startup() {
    // IRC traffic is captured app-wide so the transcript survives navigation.
    const { startIrcEvents } = await import('#lib/irc/store.svelte.ts');
    await startIrcEvents();
  },
};
