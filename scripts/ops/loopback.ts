const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

/** Whether `value` is an `http(s)` URL on this machine. */
export function isLoopbackUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return LOOPBACK_HOSTS.has(url.hostname) && /^https?:$/u.test(url.protocol);
  } catch {
    return false;
  }
}
