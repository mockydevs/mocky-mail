import { createContext, use, type ReactNode } from 'react';

import type { WebAuth, WebUser } from './webAuth';

/** The browser version's own sign-in, for Settings (absent elsewhere). */
export interface WebAuthValue {
  auth: WebAuth;
  user: WebUser;
  /** Sign out of the browser version. */
  signOut: () => void;
  /** Read the user again (after turning two-step sign-in on or off). */
  refresh: () => Promise<void>;
}

const WebAuthContext = createContext<WebAuthValue | null>(null);

export function WebAuthProvider({ value, children }: { value: WebAuthValue; children: ReactNode }) {
  return <WebAuthContext value={value}>{children}</WebAuthContext>;
}

/** Null outside the browser version. */
export function useWebAuth(): WebAuthValue | null {
  return use(WebAuthContext);
}
