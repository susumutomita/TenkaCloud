const APP_ORIGIN = "https://application-admin.invalid";
const DEFAULT_RETURN_PATH = "/";

interface LocationParts {
  readonly pathname: string;
  readonly search: string;
  readonly hash: string;
}

export function buildLoginReturnPath(location: LocationParts): string {
  return (
    sanitizeLoginReturnPath(`${location.pathname}${location.search}${location.hash}`) ??
    DEFAULT_RETURN_PATH
  );
}

export function readLoginReturnPathState(state: unknown): string | undefined {
  if (!state || typeof state !== "object" || !("returnPath" in state)) return undefined;
  return sanitizeLoginReturnPath((state as { readonly returnPath?: unknown }).returnPath);
}

function sanitizeLoginReturnPath(returnPath: unknown): string | undefined {
  if (
    typeof returnPath !== "string" ||
    !returnPath.startsWith("/") ||
    returnPath.startsWith("//")
  ) {
    return undefined;
  }
  const url = new URL(returnPath, APP_ORIGIN);
  if (url.origin !== APP_ORIGIN || url.pathname === "/login") return undefined;
  return `${url.pathname}${url.search}${url.hash}`;
}
