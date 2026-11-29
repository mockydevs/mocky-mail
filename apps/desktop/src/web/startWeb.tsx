import './web.css';

import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import { WebApp } from './WebApp';
import { createWebAuth } from './webAuth';

/** The browser version's entry point (`npm run build:web`). */
export function startWeb(root: HTMLElement): void {
  createRoot(root).render(
    <StrictMode>
      <WebApp auth={createWebAuth()} search={window.location.search} hash={window.location.hash} />
    </StrictMode>,
  );
}
