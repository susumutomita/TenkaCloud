import "@cloudscape-design/global-styles/index.css";
import { isCookieSession, signOutOfOrganization } from "@tenkacloud/web-kit";
import { useCallback, useEffect, useRef } from "react";
import { Navigate, Route, Routes, useLocation } from "react-router";
import { AuthProvider, type TokenSet, useAuth } from "./auth/AuthProvider";
import { DemoSessionBootstrap } from "./auth/demo-session";
import { clearLocalHostSession, saveLocalHostSession } from "./auth/local-host-session";
import { buildLoginReturnPath, readLoginReturnPathState } from "./auth/login-return-path";
import { ShellLayout } from "./components/AppLayout";
import { type AppConfig, isLocalHost } from "./config";
import { useEffectiveFeatures } from "./hooks/useEffectiveFeatures";
import { CompetitorAccountsPage } from "./pages/CompetitorAccounts";
import { EventCreatePage } from "./pages/EventCreate";
import { EventDetailPage } from "./pages/EventDetail";
import { EventListPage } from "./pages/EventList";
import { EventReportPage } from "./pages/EventReport";
import { HomePage } from "./pages/Home";
import { LocalHostCatalogPage } from "./pages/LocalHostCatalog";
import { LocalHostLoginPage } from "./pages/LocalHostLogin";
import { LocalHostUnavailablePage } from "./pages/LocalHostUnavailable";
import { MembersPage } from "./pages/Members";
import { ProblemDetailPage } from "./pages/ProblemDetail";
import { ProblemsPage } from "./pages/Problems";

function RequireAuth({ children }: { children: React.ReactNode }) {
  const auth = useAuth();
  const location = useLocation();
  if (!auth.tokens) {
    return <Navigate to="/login" replace state={{ returnPath: buildLoginReturnPath(location) }} />;
  }
  return <>{children}</>;
}

function guarded(element: React.ReactNode, config: AppConfig) {
  return (
    <RequireAuth>
      <ShellLayout
        demoMode={!isLocalHost(config)}
        hostAwsEnabled={Boolean(config.hostAwsRegion)}
        organizations={config.organizations !== undefined}
        // The banner only renders the link when demoMode is true, so passing the URL
        // unconditionally is safe (and avoids an untested non-demo ternary branch).
        demoParticipantUrl={config.participantPortalUrl}
      >
        {element}
      </ShellLayout>
    </RequireAuth>
  );
}

function LoginRoute({ config }: { config: AppConfig }) {
  const location = useLocation();
  const { tokens } = useAuth();
  const returnPath = readLoginReturnPathState(location.state);
  // Local hosting exchanges the organizer key for a session kept only in this tab.
  if (isLocalHost(config)) return <LocalHostLoginPage config={config} returnPath={returnPath} />;
  // Nobody signs in to the demo: `DemoSessionBootstrap` provides its session.
  return tokens ? <Navigate to={returnPath ?? "/"} replace /> : null;
}

/**
 * A local host session lasts at most eight hours, including time spent in other tabs.
 * Sign out when it ends instead of letting every later
 * request fail with 401; the event and its results are unaffected.
 */
function LocalHostSessionExpiry() {
  const auth = useAuth();
  const expiresAt = auth.tokens?.expiresAt;
  const { logout } = auth;
  useEffect(() => {
    if (expiresAt === undefined) return;
    const timer = setTimeout(logout, Math.max(0, expiresAt - Date.now()));
    return () => clearTimeout(timer);
  }, [expiresAt, logout]);
  return null;
}

/**
 * Keeps the local host session for a reload of this tab (`LocalHostLoginPage` restores it).
 * Logout and expiry clear the tokens, and with them the saved copy.
 */
function LocalHostSessionReload() {
  const { tokens } = useAuth();
  const signedIn = useRef(false);
  useEffect(() => {
    // A cookie outlives the reload by itself.
    if (tokens && !isCookieSession(tokens.idToken)) saveLocalHostSession(tokens);
    else if (!tokens && signedIn.current) clearLocalHostSession();
    signedIn.current = tokens !== null;
  }, [tokens]);
  return null;
}

async function signOut(config: AppConfig, tokens: TokenSet | null): Promise<void> {
  // The demo has no session on a server. `DemoSessionBootstrap` opens it again.
  if (!isLocalHost(config)) return;
  if (tokens && isCookieSession(tokens.idToken)) {
    await signOutOfOrganization(config.apiBaseUrl, "host").then(
      () => window.location.assign("/login"),
      () => window.location.assign("/login?sign-in=sign_out_failed"),
    );
    return;
  }
  if (tokens?.refreshToken) {
    try {
      await fetch(`${config.apiBaseUrl}/host/oauth2/revoke`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ token: tokens.refreshToken }),
      });
    } catch {
      // The host did not answer. This tab has forgotten the session, which ends by itself.
    }
  }
  window.location.assign(`${config.apiBaseUrl}/host/logout`);
}

export function App({ config }: { config: AppConfig }) {
  const endSession = useCallback((tokens: TokenSet | null) => signOut(config, tokens), [config]);
  return (
    <AuthProvider signOut={endSession}>
      {/* Issue #1954: demo mode は mock session を注入する。 */}
      <DemoSessionBootstrap config={config} />
      {isLocalHost(config) && <LocalHostSessionExpiry />}
      {isLocalHost(config) && <LocalHostSessionReload />}
      <AppRoutes baseConfig={config} />
    </AuthProvider>
  );
}

/**
 * Issue #2231: `useEffectiveFeatures` must run inside `<AuthProvider>` (it calls
 * `useApiClient` → `useAuth`), so the route tree — and the `config` object every page
 * reads `config.features` from — is split into this child component rather than living
 * directly in `App`.
 */
function AppRoutes({ baseConfig }: { baseConfig: AppConfig }) {
  const features = useEffectiveFeatures(baseConfig);
  const config: AppConfig = { ...baseConfig, features };

  if (isLocalHost(config)) return <LocalHostRoutes config={config} />;
  return (
    <Routes>
      <Route path="/login" element={<LoginRoute config={config} />} />
      <Route path="/" element={guarded(<HomePage />, config)} />
      <Route path="/problems" element={guarded(<ProblemsPage />, config)} />
      <Route
        path="/problems/:problemId"
        element={guarded(<ProblemDetailPage config={config} />, config)}
      />
      <Route
        path="/competitor-accounts"
        element={guarded(<CompetitorAccountsPage config={config} />, config)}
      />
      <Route path="/events" element={guarded(<EventListPage config={config} />, config)} />
      <Route path="/events/new" element={guarded(<EventCreatePage config={config} />, config)} />
      <Route
        path="/events/:eventId"
        element={guarded(<EventDetailPage config={config} />, config)}
      />
      {/* PR-1191: print-friendly Event Report deliverable for Hosted / Annual Arena. */}
      <Route
        path="/events/:eventId/report"
        element={guarded(<EventReportPage config={config} />, config)}
      />
      <Route path="*" element={<Navigate to="/" replace />} />
    </Routes>
  );
}

/**
 * Issue #3226: the local competition host serves the normal event pages against its own API.
 * Screens that need cloud infrastructure explain that instead of calling an API that does not exist.
 */
function LocalHostRoutes({ config }: { config: AppConfig }) {
  return (
    <Routes>
      <Route path="/login" element={<LoginRoute config={config} />} />
      <Route path="/" element={<Navigate to="/events" replace />} />
      <Route path="/events" element={guarded(<EventListPage config={config} />, config)} />
      <Route path="/events/new" element={guarded(<EventCreatePage config={config} />, config)} />
      <Route path="/problems" element={guarded(<LocalHostCatalogPage config={config} />, config)} />
      <Route
        path="/problems/:problemId"
        element={guarded(<LocalHostCatalogPage config={config} detail />, config)}
      />
      {config.hostAwsRegion && (
        <Route
          path="/competitor-accounts"
          element={guarded(<CompetitorAccountsPage config={config} />, config)}
        />
      )}
      <Route
        path="/events/:eventId"
        element={guarded(<EventDetailPage config={config} />, config)}
      />
      <Route
        path="/events/:eventId/report"
        element={guarded(<EventReportPage config={config} />, config)}
      />
      {config.organizations && (
        <Route path="/members" element={guarded(<MembersPage config={config} />, config)} />
      )}
      <Route path="*" element={guarded(<LocalHostUnavailablePage />, config)} />
    </Routes>
  );
}
