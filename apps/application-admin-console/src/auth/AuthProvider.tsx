import { createContext, type ReactNode, useCallback, useContext, useMemo, useState } from "react";

/** The credentials of a signed-in organizer. */
export interface TokenSet {
  idToken: string;
  accessToken: string;
  refreshToken?: string;
  expiresAt: number;
}

export interface AuthState {
  tokens: TokenSet | null;
  logout: () => void;
  setTokens: (tokens: TokenSet) => void;
}

const AuthContext = createContext<AuthState | null>(null);

/**
 * Who is signed in to this console. The tokens live in memory only: what survives a reload is
 * decided by the mode that signed the organizer in (`local-host-session.ts`, `demo-session.tsx`).
 */
export function AuthProvider({
  children,
  signOut,
}: {
  children: ReactNode;
  /** Ends the session on the server. It runs after this page has forgotten the tokens. */
  signOut: (tokens: TokenSet | null) => Promise<void>;
}) {
  const [tokens, setTokens] = useState<TokenSet | null>(null);
  const logout = useCallback(() => {
    setTokens(null);
    void signOut(tokens);
  }, [tokens, signOut]);
  const value = useMemo<AuthState>(() => ({ tokens, logout, setTokens }), [tokens, logout]);
  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>;
}

export function useAuth(): AuthState {
  const context = useContext(AuthContext);
  if (!context) throw new Error("useAuth must be used inside <AuthProvider>");
  return context;
}
