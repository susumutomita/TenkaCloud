// Runs inside the screen of the organizers or of the participants, before the screen itself. What
// the screen asks of its server goes to the host in the page around it.
{
  const { answer, copied, open, openHere, screen, preview } = window.parent.tenkacloud(window);
  if (preview) window.tenkacloudOpenHere = openHere;
  const directory = new URL(".", window.location.href).pathname;
  const base = document.createElement("base");
  base.href = directory;
  document.head.prepend(base);
  // There is only this one file for all addresses of the screen. The page names one after `#/`.
  const { hash } = window.location;
  if (hash.startsWith("#/")) window.history.replaceState(null, "", hash.slice(2));

  // What the server says of its own address and of its files is about this directory.
  const placed = (text) =>
    text
      .replace(`"https://${screen}.example/api"`, `"${window.location.origin}/api"`)
      .replaceAll('"/assets/', `"${directory}assets/`);

  const outside = window.fetch.bind(window);
  window.fetch = async (asked, options) => {
    const request = new Request(asked, options);
    const url = new URL(request.url);
    const own = url.origin === window.location.origin;
    // A file is relative to the page. What the server answers is not.
    const served = own && /^\/(api\/|runtime-config\.json$)/u.test(url.pathname);
    if (!served) return outside(request);
    const { status, headers, text } = await answer({
      screen,
      method: request.method,
      target: url.pathname + url.search,
      headers: [...request.headers].flat(),
      body: await request.text(),
    });
    const pairs = headers.flatMap((_, at) => (at % 2 ? [] : [[headers[at], headers[at + 1]]]));
    return new Response(status === 204 ? null : placed(text), { status, headers: pairs });
  };

  // The program that finds problems by their meaning.
  const Apart = window.Worker;
  window.Worker = class extends Apart {
    constructor(address, options) {
      super(address.replace(/^\/assets\//u, `${directory}assets/`), options);
    }
  };

  // An invitation leads to a host that only this page has.
  const { clipboard } = navigator;
  const write = clipboard?.writeText.bind(clipboard);
  if (write)
    clipboard.writeText = (text) => {
      copied(text);
      return write(text);
    };

  // A new tab of the screen is a tab of the page around it, if the host has what it shows.
  const elsewhere = window.open.bind(window);
  window.open = (address, ...how) => {
    if (address && address !== "about:blank")
      return open(address) ? null : elsewhere(address, ...how);
    return {
      closed: false,
      opener: null,
      close() {},
      location: { replace: (later) => open(later) || elsewhere(later, "_blank", "noopener") },
    };
  };
  window.addEventListener("click", (event) => {
    const link = event.target.closest?.("a[href]");
    if (!link) return;
    // The menu of a run leads to the screens of the organizers, which are another tab here.
    const here = link.origin === "https://organizer.example";
    if (here ? openHere(link.href) : open(link.href)) event.preventDefault();
  });
}
