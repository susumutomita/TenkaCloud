/**
 * 主催者 session の token (JWT) の payload を読む util。署名検証は API が行うので、frontend では
 * デコードのみ。役割は custom:organizerRole と、変更できるかを表す custom:userRole
 * (TenantAdmin / TenantViewer。サーバーが使う名前のまま) で受け取る。
 */
export interface IdTokenClaims {
  sub?: string;
  email?: string;
  "custom:tenantId"?: string;
  "custom:tenantName"?: string;
  "custom:userRole"?: string;
  "custom:organizerRole"?: "Admin" | "Operator" | "Viewer";
  /** False where participants sign in one by one and a team's key opens nothing. */
  "custom:teamKeys"?: boolean;
}

/** Whether this organizer may change things. The API decides; this only shows what it will allow. */
export function mayEdit(claims: IdTokenClaims | null): boolean {
  return claims?.["custom:userRole"] === "TenantAdmin";
}

export function decodeIdToken(idToken: string): IdTokenClaims | null {
  const parts = idToken.split(".");
  const encodedPayload = parts[1];
  if (parts.length !== 3 || !encodedPayload) return null;
  try {
    const payload = encodedPayload.replace(/-/g, "+").replace(/_/g, "/");
    const padded = payload + "=".repeat((4 - (payload.length % 4)) % 4);
    // atob は binary string を返すので、日本語等の multi-byte 文字を正しく
    // 復号するため UTF-8 でデコードする (JWT は UTF-8 / base64url)。
    const binary = atob(padded);
    const bytes = Uint8Array.from(binary, (c) => c.charCodeAt(0));
    return JSON.parse(new TextDecoder().decode(bytes)) as IdTokenClaims;
  } catch {
    return null;
  }
}
