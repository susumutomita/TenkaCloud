import { signOutOfOrganization } from "@tenkacloud/web-kit";
import { authorizationHeader } from "@tenkacloud/web-kit/cookie-session";
import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  chooseMemberTeam,
  createPortalSession,
  getMemberSession,
  getPortalMe,
  MEMBER_SESSION,
  type MemberSession,
  type MemberTeam,
  PortalAuthError,
} from "../api/portal-client";
import type { AppConfig } from "../config";
import { toAsciiSlug } from "../lib/slug";
import { isDemoAutoLoginRequested } from "./demo-login";
import { clearSession, type ParticipantSession, restoreSession, saveSession } from "./storage";

/**
 * Issue #859: participant portal の idle session 自動ログアウト。
 *
 * **6 hours** で auto logout する。 admin console の 15 min より長い理由:
 *   - 競技中 (= 90 min ~ 4 h) は participant が席を離れる時間も含めて session 維持が必要
 *   - admin operator は監視業務で 15 min 周期で操作するが、 participant は問題に集中する
 *     ため操作頻度が低い (= 解析 / 思考時間で 30 min 以上 idle になる)
 *   - 競技時間上限 (= TenkaCloud Battle 仕様で最大 6 h 想定) 後に自動 logout で安全弁
 */
const PARTICIPANT_IDLE_TIMEOUT_MS = 6 * 60 * 60 * 1000;
const IDLE_EVENTS = ["mousedown", "keydown", "touchstart", "focus", "scroll"] as const;

/**
 * サーバーは期限を過ぎた token を受け付けない。公開 Web の失効要求がまだ通るうちに終えるため、
 * 期限の少し前にログアウトする。
 */
const SESSION_END_MARGIN_MS = 5_000;

const DEFAULT_DEV_TTL_MS = 4 * 60 * 60 * 1000;
// Phase 1 以前 (jobId-based) の deployment は eventId / teamId を持たない。
// session には何かしら値を入れる必要がある (UI が表示するため) ので、
// "(unknown)" placeholder を使う。Phase 4 で旧 deployment 行が消えれば削除可能。
const UNKNOWN_PLACEHOLDER = "(unknown)";

async function signedInSession(
  config: AppConfig,
  sessionToken: string,
  expiresAt: number,
): Promise<ParticipantSession> {
  const { team } = await getPortalMe(config.apiBaseUrl, sessionToken);
  return {
    sessionToken,
    teamId: team.teamId ?? UNKNOWN_PLACEHOLDER,
    teamName: team.teamName,
    eventId: team.eventId ?? UNKNOWN_PLACEHOLDER,
    issuedAt: Date.now(),
    expiresAt,
    teamNameSetByCompetitor: team.teamNameSetByCompetitor,
  };
}

/** The team that somebody plays for. Whoever has a single one need not choose. */
async function currentTeam(config: AppConfig, who: MemberSession): Promise<string | undefined> {
  const [only, ...others] = who.teams;
  if (who.teamId || !only || others.length > 0) return who.teamId;
  await chooseMemberTeam(config.apiBaseUrl, only.teamId);
  return only.teamId;
}

/** Whoever the browser's cookie signs in, or null. */
async function resumeMember(config: AppConfig): Promise<MemberSession | null> {
  try {
    return await getMemberSession(config.apiBaseUrl);
  } catch (err) {
    if (!(err instanceof PortalAuthError))
      console.warn("The sign-in of this browser could not be read.");
    return null;
  }
}

async function exchangeKeyForSession(
  config: AppConfig,
  teamLoginKey: string,
): Promise<ParticipantSession> {
  const trimmed = teamLoginKey.trim();
  if (trimmed.length === 0) {
    throw new Error("EMPTY_TEAM_LOGIN_KEY");
  }

  if (config.mode === "backend") {
    // Issue #3529: teamLoginKey は長期間有効なので、交換に 1 度使うだけでブラウザーに残さない。
    // 以降の request と localStorage は、サーバーが発行した期限付きの token だけを使う。
    try {
      const issued = await createPortalSession(config.apiBaseUrl, trimmed);
      return await signedInSession(config, issued.token, issued.expiresAt);
    } catch (err) {
      if (err instanceof PortalAuthError) throw err;
      // どちらの call も network / parse 失敗時は Error を throw するため、 非 Error fallback は到達不能。
      /* v8 ignore next */
      const message = err instanceof Error ? err.message : "BACKEND_UNREACHABLE";
      throw new Error(message);
    }
  }

  const slug = toAsciiSlug(trimmed);
  const now = Date.now();
  return {
    sessionToken: `mock.${slug}.${now.toString(36)}.session`,
    teamId: `team-${slug}`,
    teamName: `Team ${trimmed.slice(0, 8)}`,
    eventId: "mock-event-1",
    issuedAt: now,
    expiresAt: now + DEFAULT_DEV_TTL_MS,
    // dev-mock では teamName は競技者選択に追従しないので「設定済み」扱いにして setup を skip。
    teamNameSetByCompetitor: true,
  };
}

interface AuthState {
  session: ParticipantSession | null;
  ready: boolean;
  /**
   * #2707: dev-mock の `?demo=1` auto-login が要求されていて session がまだ無い間 true。
   * RequireAuth はこの間 `/login` へ redirect せず待つ (= deep link の行き先を保持する)。
   */
  demoLoginPending: boolean;
  /** team login key を渡してセッションを発行。失敗時は throw する。 */
  login: (teamLoginKey: string) => Promise<void>;
  /**
   * `"session_ended"` は、参加者の操作ではなく期限切れや 401 で終えるときに渡す。ログイン画面が
   * もう一度サインインするよう案内する。
   */
  logout: (reason?: "session_ended") => void;
  /** 使っていた session が終わったため、ログイン画面で案内を出す。 */
  sessionEnded: boolean;
  /** The teams of somebody who signed in with their organization. Null for everybody else. */
  teams: readonly MemberTeam[] | null;
  /** What organizers know that person by. */
  memberId?: string;
  /** Plays for one of `teams`. */
  chooseTeam: (teamId: string) => Promise<void>;
  /** Goes back to the choice between `teams`. Absent where there is none. */
  leaveTeam?: () => void;
  /**
   * セッションの一部フィールド (teamName / teamNameSetByCompetitor) を更新する。
   * `PATCH /portal/me` の結果を AuthProvider 経由で反映するための内部 API。
   */
  updateSession: (
    patch: Pick<Partial<ParticipantSession>, "teamName" | "teamNameSetByCompetitor">,
  ) => void;
}

const AuthContext = createContext<AuthState | null>(null);

export function AuthProvider({ config, children }: { config: AppConfig; children: ReactNode }) {
  const [restored] = useState(restoreSession);
  const [session, setSession] = useState<ParticipantSession | null>(restored.session);
  const [sessionEnded, setSessionEnded] = useState(restored.ended);
  const [member, setMember] = useState<MemberSession | null>(null);
  const [ready, setReady] = useState(!config.organizations || restored.session !== null);
  const idleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const login = useCallback(
    async (teamLoginKey: string) => {
      const next = await exchangeKeyForSession(config, teamLoginKey);
      saveSession(next);
      setSession(next);
      setSessionEnded(false);
    },
    [config],
  );

  const enterTeam = useCallback(
    async (who: MemberSession) => {
      setSession(await signedInSession(config, MEMBER_SESSION, who.expiresAt));
      setSessionEnded(false);
    },
    [config],
  );
  const chooseTeam = useCallback(
    async (teamId: string) => {
      if (!member) return;
      await chooseMemberTeam(config.apiBaseUrl, teamId);
      await enterTeam(member);
    },
    [config, member, enterTeam],
  );
  useEffect(() => {
    if (ready) return;
    let active = true;
    const resume = async () => {
      const who = await resumeMember(config);
      if (!active || !who) return;
      setMember(who);
      const teamId = await currentTeam(config, who);
      if (active && teamId) await enterTeam(who);
    };
    void resume()
      .catch(() => console.warn("The team of this sign-in could not be read."))
      .finally(() => {
        if (active) setReady(true);
      });
    return () => {
      active = false;
    };
  }, [config, ready, enterTeam]);

  // LP iframe からの demo 起動: `?demo=1` を query に乗せて開くと、 dev-mock モード
  // のときだけ固定 team で auto-login して dashboard を即表示する。 production
  // (`mode === "backend"`) では何もしない (= teamLoginKey の入力を強制)。
  const demoLoginPending =
    !session && isDemoAutoLoginRequested(config.mode, window.location.search);
  useEffect(() => {
    if (!demoLoginPending) return;
    void login("demo-team");
  }, [demoLoginPending, login]);

  const logout = useCallback<AuthState["logout"]>(
    (reason) => {
      const webLeft =
        config.publicWebSessions && session
          ? fetch(`${config.apiBaseUrl.replace(/\/?$/u, "/")}portal/me/public-web/logout`, {
              method: "POST",
              headers: authorizationHeader(session.sessionToken),
              keepalive: true,
            })
              .then((response) => {
                if (!response.ok) throw new Error("Web access revocation failed");
              })
              .catch(() => console.warn("Public Web access revocation could not be confirmed."))
          : Promise.resolve();
      // The cookie goes last, because it proves whose access to the Web ends.
      if (member && reason !== "session_ended")
        void webLeft
          .then(() => signOutOfOrganization(config.apiBaseUrl, "portal"))
          .then(
            () => window.location.assign("/login"),
            () => window.location.assign("/login?sign-in=sign_out_failed"),
          );
      clearSession();
      setSession(null);
      setMember(null);
      setSessionEnded(reason === "session_ended");
    },
    [config.publicWebSessions, config.apiBaseUrl, session, member],
  );

  // Issue #3529: 期限はサーバーが決める。demo の session は backend に渡さないため対象外。
  useEffect(() => {
    if (!session || config.mode !== "backend") return;
    const timer = setTimeout(
      () => logout("session_ended"),
      session.expiresAt - Date.now() - SESSION_END_MARGIN_MS,
    );
    return () => clearTimeout(timer);
  }, [session, config.mode, logout]);

  // Issue #859: session 存在中のみ 6 時間 idle timer を回す。 user 操作で reset。
  useEffect(() => {
    if (!session) return;
    const resetTimer = (): void => {
      if (idleTimerRef.current) clearTimeout(idleTimerRef.current);
      idleTimerRef.current = setTimeout(() => {
        logout();
      }, PARTICIPANT_IDLE_TIMEOUT_MS);
    };
    resetTimer();
    for (const evt of IDLE_EVENTS) {
      window.addEventListener(evt, resetTimer, { passive: true });
    }
    return () => {
      // resetTimer が必ず先に走り idleTimerRef を set 済なので、 cleanup 時の null 分岐は到達不能。
      /* v8 ignore next */
      if (idleTimerRef.current) clearTimeout(idleTimerRef.current);
      for (const evt of IDLE_EVENTS) {
        window.removeEventListener(evt, resetTimer);
      }
    };
  }, [session, logout]);

  const updateSession = useCallback<AuthState["updateSession"]>((patch) => {
    setSession((prev) => {
      if (!prev) return prev;
      const next: ParticipantSession = {
        ...prev,
        ...(patch.teamName !== undefined ? { teamName: patch.teamName } : {}),
        ...(patch.teamNameSetByCompetitor !== undefined
          ? { teamNameSetByCompetitor: patch.teamNameSetByCompetitor }
          : {}),
      };
      saveSession(next);
      return next;
    });
  }, []);

  const teams = member?.teams ?? null;
  const several = teams !== null && teams.length > 1;
  const value = useMemo<AuthState>(
    () => ({
      session,
      ready,
      demoLoginPending,
      login,
      logout,
      sessionEnded,
      updateSession,
      teams,
      memberId: member?.memberId,
      chooseTeam,
      ...(several ? { leaveTeam: () => setSession(null) } : {}),
    }),
    [
      session,
      ready,
      demoLoginPending,
      login,
      logout,
      sessionEnded,
      updateSession,
      teams,
      member?.memberId,
      chooseTeam,
      several,
    ],
  );

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>;
}

export function useAuth(): AuthState {
  const ctx = useContext(AuthContext);
  if (!ctx) throw new Error("useAuth must be used inside <AuthProvider>");
  return ctx;
}
