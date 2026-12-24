/**
 * A session that the service keeps in a cookie, which no script can read. The page holds no secret:
 * only a stand-in where other sessions have their token, which says who somebody is, for display.
 */
const STAND_IN = "cookie.";

/** Stands in for the token of somebody whom a cookie signs in. It is never sent. */
export function cookieSession(claims: Readonly<Record<string, unknown>>): string {
  const bytes = new TextEncoder().encode(JSON.stringify(claims));
  const payload = btoa(String.fromCharCode(...bytes));
  return `${STAND_IN}${payload.replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "")}.`;
}

export function isCookieSession(token: string): boolean {
  return token.startsWith(STAND_IN);
}

/** What proves who asks. The browser adds a cookie by itself. */
export function authorizationHeader(token: string): Readonly<Record<string, string>> {
  return isCookieSession(token) ? {} : { authorization: `Bearer ${token}` };
}
