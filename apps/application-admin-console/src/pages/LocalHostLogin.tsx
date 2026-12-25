import {
  ConsoleAuthShell,
  cookieSession,
  isInvitation,
  OrganizationSignInForm,
  toErrorMessage,
} from "@tenkacloud/web-kit";
import { useEffect, useState } from "react";
import { Navigate, useNavigate } from "react-router";
import { type TokenSet, useAuth } from "../auth/AuthProvider";
import { clearLocalHostSession, loadLocalHostSession } from "../auth/local-host-session";
import type { AppConfig } from "../config";
import { type LocaleCode, useI18n, useT } from "../i18n";
import { takeInviteFromAddress } from "../lib/invite-link";

type SessionResponse = Partial<TokenSet> & { message?: unknown };

function isSession(value: SessionResponse): value is TokenSet & { refreshToken: string } {
  return (
    typeof value.idToken === "string" &&
    typeof value.accessToken === "string" &&
    typeof value.refreshToken === "string" &&
    typeof value.expiresAt === "number"
  );
}

async function exchangeCredentials(
  apiBaseUrl: string,
  path: string,
  body: unknown,
): Promise<TokenSet> {
  const response = await fetch(`${apiBaseUrl}${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  let parsed: unknown;
  try {
    parsed = await response.json();
  } catch {
    throw new Error("Host sign-in failed.");
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed))
    throw new Error("Host sign-in failed.");
  const value = parsed as SessionResponse;
  if (!response.ok || !isSession(value))
    throw new Error(typeof value.message === "string" ? value.message : "Host sign-in failed.");
  return {
    idToken: value.idToken,
    accessToken: value.accessToken,
    refreshToken: value.refreshToken,
    expiresAt: value.expiresAt,
  };
}

/** An organizer's session on the service lasts this long; it does not tell when it ends. */
const COOKIE_SESSION_MS = 8 * 60 * 60_000;

interface Identity {
  readonly role?: unknown;
  readonly authMethod?: unknown;
  readonly memberId?: unknown;
  readonly organization?: unknown;
  readonly teamKeys?: unknown;
}

/** The session of whoever a cookie signs in, or null. Only for display: the cookie proves it. */
async function readCookieSession(apiBaseUrl: string): Promise<TokenSet | null> {
  const response = await fetch(`${apiBaseUrl}/host/me`, { cache: "no-store" });
  if (!response.ok) return null;
  const who = (await response.json()) as Identity;
  if (who.authMethod !== "oidc" || typeof who.role !== "string") return null;
  const token = cookieSession({
    sub: who.memberId,
    "custom:tenantId": who.organization,
    "custom:tenantName": who.organization,
    "custom:organizerRole": who.role,
    "custom:userRole": who.role === "Viewer" ? "TenantViewer" : "TenantAdmin",
    "custom:teamKeys": who.teamKeys !== false,
  });
  return { idToken: token, accessToken: token, expiresAt: Date.now() + COOKIE_SESSION_MS };
}

function ArrowIcon() {
  return (
    <svg
      className="arrow"
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
    >
      <path
        d="M9 6l6 6-6 6"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function LocalHostLoginPage({
  config,
  returnPath,
}: {
  readonly config: AppConfig;
  readonly returnPath?: string;
}) {
  const auth = useAuth();
  const navigate = useNavigate();
  const t = useT();
  const { locale, setLocale } = useI18n();
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  // A reload keeps this tab's session; confirm it with the host before trusting it.
  const [saved, setSaved] = useState(() => loadLocalHostSession());
  const { tokens, setTokens } = auth;
  const { organizations } = config;
  const [asked, setAsked] = useState(organizations === undefined);
  const [invitation, setInvitation] = useState<string | null>(null);
  useEffect(() => {
    if (!organizations) return;
    const take = () => {
      const invited = takeInviteFromAddress();
      if (invited && isInvitation(invited)) setInvitation(invited);
    };
    take();
    window.addEventListener("hashchange", take);
    return () => window.removeEventListener("hashchange", take);
  }, [organizations]);
  useEffect(() => {
    if (asked || saved || tokens) return;
    let active = true;
    void readCookieSession(config.apiBaseUrl)
      .catch(() => null)
      .then((session) => {
        if (!active) return;
        if (session) setTokens(session);
        setAsked(true);
      });
    return () => {
      active = false;
    };
  }, [asked, config.apiBaseUrl, saved, setTokens, tokens]);
  useEffect(() => {
    if (!saved || tokens) return;
    let active = true;
    void fetch(`${config.apiBaseUrl}/host/me`, {
      headers: { authorization: `Bearer ${saved.idToken}` },
    })
      .then((response) => {
        if (!active) return;
        if (response.ok) {
          setTokens(saved);
          return;
        }
        clearLocalHostSession();
        setSaved(null);
      })
      .catch(() => {
        if (active) setSaved(null);
      });
    return () => {
      active = false;
    };
  }, [config.apiBaseUrl, saved, setTokens, tokens]);

  if (tokens) return <Navigate to={returnPath ?? "/events"} replace />;
  if (saved || !asked) return null;

  const signIn = async (event: React.FormEvent) => {
    event.preventDefault();
    if (busy || !key) return;
    setBusy(true);
    setError(undefined);
    // Keep the organizer key only for this request, including failed attempts.
    setKey("");
    try {
      const tokens = await exchangeCredentials(config.apiBaseUrl, "/host/login", { key });
      auth.setTokens(tokens);
      navigate(returnPath ?? "/events", { replace: true });
    } catch (cause) {
      setError(toErrorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <ConsoleAuthShell
      copy={{
        planeLabel: t(organizations ? "login.plane_label" : "login.local_plane_label"),
        eyebrow: t(organizations ? "login.stage_eyebrow" : "login.local_stage_eyebrow"),
        headlineLead: t("login.stage_h1_lead"),
        headlineEm: t("login.stage_h1_em"),
        lede: t("login.stage_lede"),
        kicker: t("login.kicker"),
        title: t(organizations ? "members.login_title" : "local_host.login_title"),
        subtitle: t(organizations ? "members.login_subtitle" : "local_host.login_subtitle"),
        footEvent: t("login.foot_event"),
      }}
      locale={locale}
      onLocale={(code) => setLocale(code as LocaleCode)}
    >
      {error && (
        <div className="error-line" role="alert">
          <span className="x">!</span>
          {error}
        </div>
      )}
      {organizations && (
        <OrganizationSignInForm
          apiBaseUrl={config.apiBaseUrl}
          door="host"
          invitation={invitation}
          t={t}
          buttonClassName="sso"
          icon={<ArrowIcon />}
        />
      )}
      {organizations?.keys && <div className="or">{t("organization_sign_in.or")}</div>}
      {organizations?.keys !== false && (
        <form onSubmit={(event) => void signIn(event)} noValidate>
          <div className="field">
            <label className="label" htmlFor="local-host-key">
              {t("local_host.login_key_label")}
            </label>
            <div className="input">
              <input
                id="local-host-key"
                type="password"
                value={key}
                autoComplete="off"
                aria-describedby="local-host-key-reset"
                disabled={busy}
                onChange={(event) => setKey(event.target.value)}
              />
            </div>
          </div>
          <button type="submit" className="sso" disabled={busy || !key}>
            {busy ? t("local_host.login_signing_in") : t("local_host.login_submit")}
            <ArrowIcon />
          </button>
          <div className="note">
            <span className="ic">i</span>
            <p id="local-host-key-reset">
              <b>{t("local_host.login_reset_lead")}</b>{" "}
              {t(organizations ? "members.login_reset_body" : "local_host.login_reset_body")}
            </p>
          </div>
        </form>
      )}
    </ConsoleAuthShell>
  );
}
