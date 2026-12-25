/** Absolute HTTP(S), with no credentials, whitespace or browser URL fixups. */
function isProfileUrl(value: unknown): boolean {
  if (typeof value !== "string" || !/^https?:\/\/[^/]/u.test(value) || /[\s\\]/u.test(value))
    return false;
  const authority = value.split(/[/?#]/u)[2] ?? "";
  if (authority.includes("@") || /(?::\d{6,}|:)$/u.test(authority)) return false;
  return URL.canParse(value);
}

function isAuthor(value: unknown): boolean {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const { name, profileUrl, ...others } = value as Record<string, unknown>;
  return (
    Object.keys(others).length === 0 &&
    typeof name === "string" &&
    name.trim().length > 0 &&
    (profileUrl === undefined || isProfileUrl(profileUrl))
  );
}

/** Public credits that a problem gives explicitly. They never identify an authenticated user. */
export function isProblemAuthors(value: unknown): boolean {
  return Array.isArray(value) && value.every(isAuthor);
}
