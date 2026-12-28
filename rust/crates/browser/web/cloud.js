// The console of the simulated AWS in a frame. Its pages have no address of their own, so what
// they link to and what their forms send is asked of the host.

const FORM = ["content-type", "application/x-www-form-urlencoded"];

export function cloud(frame, answer, language) {
  let style;
  async function visit(target, options) {
    const headers = ["accept-language", language()];
    if (options) headers.push(...FORM);
    const page = await answer({ screen: "cloud", target, ...options, headers });
    const next = page.headers[page.headers.indexOf("location") + 1];
    if (page.status === 303) return visit(next);
    style ??= (await answer({ screen: "cloud", target: "/_simulator/console.css" })).text;
    frame.dataset.target = target;
    frame.srcdoc = page.text.replace(/<link rel="stylesheet"[^>]*>/u, `<style>${style}</style>`);
  }
  frame.addEventListener("load", () => {
    const { contentDocument: page } = frame;
    page.addEventListener("click", (event) => {
      const link = event.target.closest?.("a[href^='/']");
      if (!link) return;
      event.preventDefault();
      visit(link.getAttribute("href"));
    });
    page.addEventListener("submit", (event) => {
      event.preventDefault();
      const form = event.target;
      const fields = new URLSearchParams(new FormData(form, event.submitter)).toString();
      const target = form.getAttribute("action") ?? frame.dataset.target;
      if (form.method === "post") visit(target, { method: "POST", body: fields });
      else visit(`${target}?${fields}`);
    });
  });
  /** Signs in with the address that the participant's screen got. */
  return (address) =>
    visit("/_simulator/login", { method: "POST", body: new URL(address).hash.slice(1) });
}
