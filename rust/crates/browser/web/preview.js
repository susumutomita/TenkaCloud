// Navigation inside a disposable preview uses only the host's own screens.
// Nothing here signs in to another origin or interprets an arbitrary external address.

const ORGANIZER = "https://organizer.example";
const PARTICIPANT = "https://participant.example";
// What the menu of a run leads to, as it does on a computer.
const PLACES = ["/play", "/create", "/events/new", "/events", "/problems", "/competitor-accounts"];

/** Returns the intended screen and its own route, or null for normal navigation. */
export function previewRoute(address, screen, ownOrigin) {
  let url;
  try {
    url = new URL(address, ownOrigin);
  } catch {
    return null;
  }
  if (
    url.origin === PARTICIPANT &&
    url.pathname === "/" &&
    /^#play=page\.[a-f0-9]+\.[a-zA-Z0-9_-]+$/u.test(url.hash)
  ) {
    return { screen: "participant", place: `#/login${url.hash}`, clearParticipant: true };
  }
  if (
    url.origin === ORGANIZER &&
    url.pathname === "/events" &&
    /^#finish=[a-f0-9]+$/u.test(url.hash)
  ) {
    return { screen: "organizer", place: `#/events${url.hash}` };
  }
  if (url.origin === ORGANIZER && PLACES.includes(url.pathname) && !url.search && !url.hash)
    return { screen: "organizer", place: `#${url.pathname}` };
  if (url.origin !== ownOrigin || url.search || url.hash) return null;
  if (screen === "organizer" && url.pathname === "/events") return { screen, place: "#/events" };
  if (screen === "participant" && /^\/problems\/[a-zA-Z0-9_-]+$/u.test(url.pathname))
    return { screen, place: `#${url.pathname}` };
  if (url.pathname === "/login" && screen === "participant") return { screen, place: "#/login" };
  return null;
}

/** Private Play records belong to the last in-memory host, not the next one. */
export function clearOldPlays() {
  const storage = sessionStorage;
  const keys = Array.from({ length: storage.length }, (_, index) => storage.key(index));
  for (const key of keys) if (key?.startsWith("TenkaCloud.practice.")) storage.removeItem(key);
}

/** The publisher, not the built artifact, supplies the exact PR and commit for the notice. */
export function previewLabel(info, language) {
  const intro = language === "ja" ? "PR プレビュー" : "PR preview";
  if (Number.isSafeInteger(info?.number) && info.number > 0 && /^[a-f0-9]{40}$/u.test(info.commit))
    return `${intro} #${info.number} · ${info.commit.slice(0, 12)}`;
  return language === "ja" ? `${intro}（ローカルビルド）` : `${intro} (local build)`;
}
