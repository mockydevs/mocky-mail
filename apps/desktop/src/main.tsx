import '@fontsource/inter/400.css';
import '@fontsource/inter/500.css';
import '@fontsource/inter/600.css';
import '@fontsource/inter/700.css';
import '@fontsource/fraunces/600.css';
import './theme/tokens.css';
import './app/app.css';
import './app/planner.css';

import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import { MOCK_MESSAGES } from './api/mock/mockData';
import { createMockMailApi } from './api/mock/mockMailApi';
import { MOCK_SECURITY_MESSAGES } from './api/mock/mockSecurity';
import { createTauriMailApi } from './api/tauriMailApi';
import { App } from './app/App';
import { composeWindowKey } from './features/compose/ComposeWindow';
import { messageWindowId } from './features/reader/MessageWindow';

const root = document.getElementById('root');
if (!root) throw new Error('Missing #root element');

if (import.meta.env.VITE_MOCKY_TARGET === 'web') {
  // The browser version (`npm run build:web`): its own sign-in, then the
  // app over HTTP to mocky-mail-server.
  const { startWeb } = await import('./web/startWeb');
  startWeb(root);
} else {
  // Inside the desktop app talk to the Rust backend; in a plain browser
  // (vite dev) use the in-memory mock so the interface can be worked on alone.
  const api =
    '__TAURI_INTERNALS__' in window
      ? createTauriMailApi()
      : createMockMailApi({
          now: () => Math.floor(Date.now() / 1000),
          simulateDelivery: true,
          reminders: true,
          // Signed and encrypted samples, so every security state can be seen.
          messages: [...MOCK_MESSAGES, ...MOCK_SECURITY_MESSAGES],
        });

  createRoot(root).render(
    <StrictMode>
      <App api={api} messageId={messageWindowId(window.location.search)} composeKey={composeWindowKey(window.location.search)} />
    </StrictMode>,
  );
}
