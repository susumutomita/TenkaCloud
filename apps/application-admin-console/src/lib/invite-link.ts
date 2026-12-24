/**
 * 競技者招待リンク (#1772)。
 *
 * participant-portal の /login に teamLoginKey を URL fragment (`#invite=...`) で
 * 乗せたリンクを組み立てる。 fragment はブラウザがサーバーへ送信しない (= アクセスログ /
 * Referer に残らない) ので、 login key を経路上に晒さずワンクリック参加を実現できる。
 * portal 側 (participant-portal の readInviteKeyFromHash) と encode/decode が対になる。
 */
export function buildInviteLink(participantPortalUrl: string, teamLoginKey: string): string {
  const base = participantPortalUrl.replace(/(?<!\/)\/+$/, "");
  return `${base}/login#invite=${encodeURIComponent(teamLoginKey)}`;
}

/** Takes the invitation out of the address, so that neither history nor a shared link keeps it. */
export function takeInviteFromAddress(): string | null {
  const invited = new URLSearchParams(window.location.hash.slice(1)).get("invite");
  if (invited !== null)
    window.history.replaceState(
      window.history.state,
      "",
      `${window.location.pathname}${window.location.search}`,
    );
  return invited;
}
