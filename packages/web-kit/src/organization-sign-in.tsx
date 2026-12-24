import { type FormEvent, type ReactNode, useEffect, useId, useRef, useState } from "react";

/** Signing in with the identity provider of one's own organization, on a service they share. */
const INVITATION = "tcin1.";
const ORGANIZATION_KEY = "TenkaCloud.organization";
/** Reasons that the service names in the address after a failed sign-in. */
const REASONS = [
  "already_in_event",
  "already_organizer",
  "identity_changed",
  "identity_not_configured",
  "identity_provider_unavailable",
  "invalid_invitation",
  "no_membership",
  "sign_in_declined",
  "sign_in_expired",
  "sign_in_rejected",
  "sign_out_failed",
  "too_many",
  "wrong_invitation",
] as const;

export const organizationSignInMessages = {
  en: {
    field: "Invitation or organization name",
    hint: "Paste your invitation the first time. After that, your organization's name is enough.",
    submit: "Sign in with your organization",
    redirecting: "Opening your organization's sign-in page…",
    or: "or",
    already_in_event:
      "You already play for another team of this event. Ask the organizers to move you.",
    already_organizer: "You are an organizer already. An owner can change your role.",
    identity_changed: "Your organization changed how it signs in. Try again.",
    identity_not_configured:
      "Nobody signs in to an organization of this name here. Check the name, or sign in with a key.",
    identity_provider_unavailable:
      "Your organization's sign-in service does not answer. Try again later, or ask its administrator.",
    invalid_invitation:
      "This invitation is unknown, used, withdrawn or expired. Ask for a new one.",
    no_membership: "You have no access yet. Ask an organizer of your organization to invite you.",
    sign_in_declined: "Your organization's sign-in service did not let you in.",
    sign_in_expired: "Signing in took too long, or began in another browser. Try again.",
    sign_in_rejected: "The answer of your organization's sign-in service was not accepted.",
    sign_out_failed:
      "Signing out could not be confirmed. Reload this page to see whether you are still signed in.",
    too_many: "Too many attempts from your network. Wait a minute and try again.",
    wrong_invitation:
      "This invitation is for the other application: organizers and participants sign in at different addresses.",
    failed: "Signing in failed. Try again.",
  },
  ja: {
    field: "招待コードまたは組織名",
    hint: "初回は招待コードを貼り付けてください。2 回目からは組織名だけでサインインできます。",
    submit: "所属組織でサインイン",
    redirecting: "所属組織のサインイン画面を開いています…",
    or: "または",
    already_in_event:
      "このイベントでは、すでに別のチームに参加しています。変更は運営に依頼してください。",
    already_organizer: "すでに運営メンバーです。役割は組織のオーナーが変更できます。",
    identity_changed: "組織のサインイン方法が変わりました。もう一度お試しください。",
    identity_not_configured:
      "この名前の組織ではサインインできません。組織名を確認するか、キーでサインインしてください。",
    identity_provider_unavailable:
      "所属組織のサインインサービスが応答しません。時間をおいて試すか、組織の管理者に確認してください。",
    invalid_invitation:
      "この招待は使えません（使用済み・取り消し・期限切れ・不明）。新しい招待を依頼してください。",
    no_membership: "まだ利用できる権限がありません。組織の運営メンバーに招待を依頼してください。",
    sign_in_declined: "所属組織のサインインサービスで認証されませんでした。",
    sign_in_expired: "時間切れか、別のブラウザーで始めたサインインです。もう一度お試しください。",
    sign_in_rejected: "所属組織のサインインサービスの応答を確認できませんでした。",
    sign_out_failed:
      "サインアウトを確認できませんでした。このページを再読み込みして、サインインしたままになっていないか確かめてください。",
    too_many: "同じネットワークからの試行が多すぎます。1 分ほど待ってからお試しください。",
    wrong_invitation:
      "この招待はもう一方の画面用です。運営と参加者ではサインインするアドレスが異なります。",
    failed: "サインインできませんでした。もう一度お試しください。",
  },
} as const;

export function isInvitation(text: string): boolean {
  return text.startsWith(INVITATION);
}

type Door = "host" | "portal";
type Reason = (typeof REASONS)[number] | "failed";

function reasonOf(value: unknown): Reason {
  return REASONS.find((reason) => reason === value) ?? "failed";
}

/** Why the last sign-in failed, if the address says so. */
export function signInFailure(search: string): Reason | null {
  const reason = new URLSearchParams(search).get("sign-in");
  return reason === null ? null : reasonOf(reason);
}

export async function signOutOfOrganization(apiBaseUrl: string, door: Door): Promise<void> {
  const response = await fetch(`${apiBaseUrl}/${door}/sign-out`, { method: "POST" });
  if (!response.ok) throw new Error(`Signing out was answered with ${response.status}.`);
}

/** Leaves for the provider's page. Only a failure returns. */
async function leaveToSignIn(apiBaseUrl: string, door: Door, text: string): Promise<Reason> {
  const body = isInvitation(text) ? { invitation: text } : { organization: text.toLowerCase() };
  let answer: { location?: unknown; kind?: unknown };
  try {
    const response = await fetch(`${apiBaseUrl}/${door}/sign-in`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    if (response.status === 429) return "too_many";
    answer = (await response.json()) as typeof answer;
  } catch {
    return "failed";
  }
  const { location } = answer;
  if (typeof location !== "string" || !/^https?:\/\//u.test(location)) return reasonOf(answer.kind);
  remember(body.organization ?? text.slice(INVITATION.length).split("-", 1)[0]);
  window.location.assign(location);
  // The page is about to go; until then the form stays as it is.
  return new Promise(() => undefined);
}

function remember(organization: string | undefined): void {
  if (!organization) return;
  try {
    localStorage.setItem(ORGANIZATION_KEY, organization);
  } catch {
    // The name is typed again next time.
  }
}

function remembered(): string {
  try {
    return localStorage.getItem(ORGANIZATION_KEY) ?? "";
  } catch {
    return "";
  }
}

export interface OrganizationSignInFormProps {
  readonly apiBaseUrl: string;
  readonly door: Door;
  /** An invitation that somebody followed. */
  readonly invitation: string | null;
  readonly t: (key: string) => string;
  readonly buttonClassName: string;
  readonly icon?: ReactNode;
}

/** One field for both: whoever has an invitation pastes it, everybody else names the organization. */
export function OrganizationSignInForm({
  apiBaseUrl,
  door,
  invitation,
  t,
  buttonClassName,
  icon,
}: OrganizationSignInFormProps) {
  const id = useId();
  const [text, setText] = useState(() => invitation ?? remembered());
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState(() => signInFailure(window.location.search));
  const message = (key: string) => t(`organization_sign_in.${key}`);
  const taken = useRef(invitation);
  useEffect(() => {
    if (!invitation || invitation === taken.current) return;
    taken.current = invitation;
    setText(invitation);
  }, [invitation]);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !text.trim()) return;
    setBusy(true);
    setFailure(null);
    setFailure(await leaveToSignIn(apiBaseUrl, door, text.trim()));
    setBusy(false);
  };

  return (
    <form onSubmit={(event) => void submit(event)} noValidate>
      {failure && (
        <div className="error-line" role="alert">
          <span className="x">!</span>
          {message(failure)}
        </div>
      )}
      <div className="field">
        <label className="label" htmlFor={id}>
          {message("field")}
        </label>
        <div className="input">
          <input
            id={id}
            type="text"
            value={text}
            spellCheck={false}
            autoCapitalize="none"
            autoComplete="off"
            aria-describedby={`${id}-hint`}
            disabled={busy}
            onChange={(event) => setText(event.target.value)}
          />
        </div>
      </div>
      <button type="submit" className={buttonClassName} disabled={busy || !text.trim()}>
        {message(busy ? "redirecting" : "submit")}
        {icon}
      </button>
      <div className="note">
        <span className="ic">i</span>
        <p id={`${id}-hint`}>{message("hint")}</p>
      </div>
    </form>
  );
}
