import Alert from "@cloudscape-design/components/alert";
import Link from "@cloudscape-design/components/link";
import type { SideNavigationProps } from "@cloudscape-design/components/side-navigation";
import SpaceBetween from "@cloudscape-design/components/space-between";
import { type ShellUserMenu, ShellLayout as WebKitShellLayout } from "@tenkacloud/web-kit";
import { Fragment, type ReactNode, useReducer } from "react";
import { useLocation, useNavigate } from "react-router";
import { useAuth } from "../auth/AuthProvider";
import { decodeIdToken } from "../auth/claims";
import { type LocaleCode, SUPPORTED_LOCALES, useI18n } from "../i18n";

/** Issue #583 Phase 1.C: locale switcher display 名 map (= 各 locale.json と同期)。 */
const LOCALE_NAME: Record<LocaleCode, string> = {
  ja: "日本語",
  en: "English",
};

/**
 * application-admin-console の shell。開催環境の入口とサインイン中の運営者を表示する。
 *
 * shell 構造 (TopNav + SideNav + AppLayout) は @tenkacloud/web-kit の ShellLayout に集約し、
 * ここではこの画面だけの差分 (= product title + user-menu + per-app nav) だけを props で渡す。
 */
export function ShellLayout({
  children,
  demoMode = false,
  demoParticipantUrl,
  hostAwsEnabled = false,
  organizations = false,
}: {
  children: ReactNode;
  /** Issue #1954: 見本の nav と常時バナーを出す。 */
  demoMode?: boolean;
  /** Issue #1954: 参加者 demo (participant-portal) への hand-off 先 base URL。 */
  demoParticipantUrl?: string;
  hostAwsEnabled?: boolean;
  /** A service that several organizations share, where people belong to one of them. */
  organizations?: boolean;
}) {
  const auth = useAuth();
  const location = useLocation();
  const navigate = useNavigate();
  const { locale, setLocale, t } = useI18n();
  const [contentRevision, refreshContent] = useReducer((revision: number) => revision + 1, 0);

  const onSignOut = () => {
    auth.logout();
    navigate("/login");
  };

  // Issue #831: sign-in user (= email) を TopNav 右上に menu-dropdown で出す。
  // 旧 Home page の "サインインユーザー" KeyValue は削除し、 ここに移動する。
  const claims = auth.tokens ? decodeIdToken(auth.tokens.idToken) : null;
  // Members of an organization are known by no address, only by the organization they belong to.
  const userEmail = claims?.email ?? (organizations ? claims?.["custom:tenantName"] : undefined);
  const userMenu: ShellUserMenu | undefined = userEmail
    ? {
        label: userEmail,
        ariaLabel: t("nav.user_menu_aria", { userEmail }),
        signOutLabel: t("auth.sign_out"),
      }
    : undefined;

  const demoNavItems: SideNavigationProps.Item[] = [
    { type: "link", href: "/", text: t("nav.home") },
    // Product-design pass: users first choose between the operator's two primary
    // jobs (run an event / prepare content). This keeps the left rail from looking
    // like one undifferentiated list of destinations.
    {
      type: "section",
      text: t("nav.event_ops_section"),
      items: [
        { type: "link", href: "/events", text: t("nav.events") },
        { type: "link", href: "/competitor-accounts", text: t("nav.competitor_accounts") },
      ],
    },
    {
      type: "section",
      text: t("nav.content_section"),
      items: [{ type: "link", href: "/problems", text: t("nav.problems") }],
    },
  ];
  const hostNavItems: SideNavigationProps.Item[] = [
    {
      type: "section",
      text: t("nav.event_ops_section"),
      items: [
        { type: "link", href: "/events", text: t("nav.events") },
        ...(hostAwsEnabled
          ? [
              {
                type: "link" as const,
                href: "/competitor-accounts",
                text: t("nav.competitor_accounts"),
              },
            ]
          : []),
      ],
    },
    {
      type: "section",
      text: t("nav.content_section"),
      items: [{ type: "link", href: "/problems", text: t("nav.problems") }],
    },
    ...(organizations
      ? [
          {
            type: "section" as const,
            text: t("nav.admin_section"),
            items: [{ type: "link" as const, href: "/members", text: t("members.title") }],
          },
        ]
      : []),
  ];
  const hostTitle = t(organizations ? "members.app_title" : "local_host.app_title");

  // Public demo guidance is separate from the local competition's normal page content.
  let content: ReactNode = children;
  if (demoMode)
    content = (
      <SpaceBetween size="m">
        <Alert type="info" header={t("demo.banner_header")}>
          <SpaceBetween size="xs">
            <span>{t("demo.banner_body")}</span>
            {demoParticipantUrl && (
              <Link href={`${demoParticipantUrl}/?demo=1`} external>
                {t("demo.view_as_participant")}
              </Link>
            )}
          </SpaceBetween>
        </Alert>
        {children}
      </SpaceBetween>
    );

  return (
    <WebKitShellLayout<LocaleCode>
      title={demoMode ? t("app.title") : hostTitle}
      navHeaderText={t("nav.menu")}
      navItems={demoMode ? demoNavItems : hostNavItems}
      activeHref={location.pathname}
      onNavigate={(href) => navigate(href)}
      isAuthenticated={Boolean(auth.tokens)}
      onSignOut={onSignOut}
      userMenu={userMenu}
      refreshAction={{ label: t("nav.refresh_latest"), onRefresh: refreshContent }}
      locale={locale}
      setLocale={setLocale}
      t={t}
      supportedLocales={SUPPORTED_LOCALES}
      localeNames={LOCALE_NAME}
      localeSwitcherAriaLabel={t("nav.locale_switcher_aria")}
    >
      <Fragment key={contentRevision}>{content}</Fragment>
    </WebKitShellLayout>
  );
}
