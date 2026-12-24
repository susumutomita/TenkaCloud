# Appendix evidence and validation

## Content sources

Checked on 2026-11-04 against repository main `f99b3d9a00076a2a5e97f1d4d9b0b20a7e02245c` and the GitHub API. No existing open PR matching issue 3527 or the BootCamp Appendix was found. No catalog counts are advertised.

| Appendix content | Evidence and scope |
| --- | --- |
| Product, Challenge, Battle, current cloud limitations | [LP](https://tenkacloud.com/), [organizer guide](https://tenkacloud.com/docs/manual/organizer/) and source `landing/index.html`. Uptime-based AWS Battle is explicitly excluded from current support. |
| Six uses | `landing/index.html#use-cases`; presented as uses, with no learning-effect claim. |
| Local hosting, Bun, SQLite, team-key entry, optional Docker, retained data after stop | [v2.0.0 published release](https://github.com/susumutomita/TenkaCloud/releases/tag/v2.0.0), published 2026-10-07; [current startup guide](https://tenkacloud.com/docs/getting-started/#local-start). |
| Fixed problem catalog | [v2.6.0 release](https://github.com/susumutomita/TenkaCloud/releases/tag/v2.6.0) identifies `b17b9dc79043dfec668e4152dee0fed9801f1213`. The deck links that snapshot and omits counts and draft examples. |
| Browser demo | LP labels this as a historical introduction, with authentication/scoring/operations distinct from current hosting. |
| Cloud Master | [v2.5.0](https://github.com/susumutomita/TenkaCloud/releases/tag/v2.5.0), [v2.6.0](https://github.com/susumutomita/TenkaCloud/releases/tag/v2.6.0) and [v2.6.12](https://github.com/susumutomita/TenkaCloud/releases/tag/v2.6.12). Release notes record production asset verification. No actual AWS operation is claimed. |
| Email game | [Merged PR #3495](https://github.com/susumutomita/TenkaCloud/pull/3495) and `landing/mail-detective/`. The issue requests its public link; current production availability still needs an unrestricted browser check (see limitations). |
| Hosting operations video | Existing Local UI capture and [recorded-demo.md](recorded-demo.md). Test-only adapter, synthetic teams, no real AWS/Docker deployment evidence. |
| AWS operations / Cryptography Battle video | [Existing capture record](../jaws-yokohama-2026/assets/recorded-demo.md), 2026-09-15. Historical recording; current instructions link to the organizer guide. |
| June kickoff | [PR #1739](https://github.com/susumutomita/TenkaCloud/pull/1739). |
| August/September events and feedback | [PR #3485](https://github.com/susumutomita/TenkaCloud/pull/3485), [UG #1](https://tenkacloud.com/tenkacloud-ug-1/), [JAWS Yokohama](https://tenkacloud.com/jaws-yokohama-2026/). |
| Simulator | [Development repository](https://github.com/susumutomita/TenkaCloudSimulator). Slide `#14` now says 開発中 · 公開済み; the November 14 correction follows the [published Simulator releases](https://github.com/susumutomita/TenkaCloudSimulator/releases). Local demo video (`simulator-demo.mp4`) shows `make local` → register/verify → event create/deploy/start → Hello World via CLI / console / API Doc → submit/score. Only Hello World works in Simulator mode so far. Independent simulator, not official AWS. No purchase/adoption claim. Provenance: [recorded-demo.md](recorded-demo.md). |

The latest published release returned by GitHub was v2.6.12 (2026-10-29). This change makes no v2.7.0 publication claim.

## Browser verification

Headless Chromium 154 on Linux, static server rooted at `landing/`:

- 1440 × 900 and 390 × 844: all 14 slides; no horizontal overflow or missing images.
- Desktop: all slide boundaries fit the viewport. Screenshots of the Appendix and mobile video slide inspected.
- Native MP4: actual playback advances at both sizes; no media error; moving to another slide pauses playback.
- Slide 14 Simulator demo: native MP4 loads (`simulator-demo.mp4`); playback advances; leaving the slide pauses media. Layout checked at 1280 × 800.
- YouTube: clicking creates the expected privacy-enhanced embed with start 0 / end 60; leaving the slide removes the iframe and restores the button. Actual remote playback is not verified here.
- Print: all 14 slides display; both posters load and display; video players hide. Chromium PDF has 14 pages.
- Main four slide sections compared with Git HEAD: identical after removing the permitted numbering and label metadata, plus the subsequently requested logo images/classes. Cover draft notice was retained in that check and removed on 2026-11-14 for #3545.
- Existing UG #1: original `1 / 14` counter and keyboard navigation preserved. Automated regressions cover counters, deep links and media stopping.
- Video copy: SHA-256 matches source; 45 one-second OCR frames have no detected URL, 12-digit account ID or AWS access-key pattern. Contact sheet and enlarged poster inspected; existing key/access-URL masks retained.

## Repository checks

- `make before-commit`: passed with Bun 1.4.4 and frozen-lockfile dependencies installed with lifecycle scripts disabled. Markdown/prose/format/ESLint and dead-code checks passed; the changed-file suite ran 968 tests with zero failures.
- Focused presentation regression suite: 3 passed, 15 assertions.
- `git diff --check`: passed.

## Logo follow-up

The user requested the logo after reviewing the Appendix. Reused the unmodified `landing/assets/svg/tenkacloud-mark.svg`: its mark matches the existing LP header and favicon. No alternative brand mark or third-party logo was introduced.

The cover title has a prominent mark next to its existing text. Every slide footer has the same small mark. Empty image alternatives avoid repeating the adjacent TenkaCloud text for screen readers. The SVG keeps its aspect ratio and original colors.

Verified all 14 slides at 1440 × 900 and 390 × 844: logo images loaded, no horizontal overflow. The first four sections match the previous commit after removing only the newly added logo images and classes. In print all 15 logo instances display, both video posters remain visible, and the PDF remains 14 pages.

## Introduction video slide

The owner asked for the 60-second introduction in this deck. It is added as the last Appendix slide (Appendix 11 / 11, slide 15) so the four main slides and the existing Appendix order are unchanged. The Appendix labels, the footer count and the deck test were updated from 10 to 11.

The slide reuses the LP copy at `../videos/lp/tenkacloud-60s.mp4` rather than a second file. Its fine print repeats the scope stated on the Simulator slide: published and still under development, Hello World only, no Docker and no real AWS deployment. [Capture conditions](recorded-demo.md#60-second-introduction).

On 2026-11-11 the introduction video was replaced with the 61-second cut, and the list and fine print on the slide were rewritten to match it. The checks below were rerun against the new file.

Verified slide 15 at 1440 × 900 and 390 × 844: no horizontal overflow, the video metadata loads (1920 × 1080, 61 seconds), the counter reads Appendix 11 / 11 and Next is disabled. At 1440 × 900 the slide fits the viewport. In print the player is hidden, the poster is shown, all 16 logo instances and four posters load, and the PDF is 15 pages. The other 14 slides were not re-inspected beyond the automated deck test.

The video has music. Its level was measured but it was not auditioned in this environment; listen to it on the presentation machine before the talk.

## Remaining external verification

This execution environment refuses production and YouTube network connections (`ERR_TUNNEL_CONNECTION_FAILED` / HTTP 403). It cannot freshly confirm public email-game availability or real YouTube playback. Before marking the Draft ready, verify the public game links and play YouTube at both requested sizes in an unrestricted browser. The repository media playback and print checks above do not substitute for that check.

No merge, release, AWS operation or production deployment was performed.

## Publication wording correction (2026-11-14)

Issues #3545 and #3546: removed the cover draft notice and corrected the two Simulator release labels. The [official latest release](https://github.com/susumutomita/TenkaCloudSimulator/releases/tag/v0.1.2) is published, not a pre-release (2026-11-09). Development status, Hello World-only scope, Docker/AWS exclusions, and unofficial status remain unchanged. No media file was changed. Exact HTML comparison confirms only these three text substitutions.

- Focused presentation suite: 6 passed, 36 assertions with the repository-pinned Bun 1.4.4 and frozen-lockfile dependencies.
- `git diff --check`: passed.
- `make before-commit`: passed with Bun 1.4.4 (974 tests passed, zero failures; lint and dead-code passed).
- New 1440 × 900 and 390 × 844 screenshots could not be taken: Chromium startup failed with `socket() failed: Operation not permitted`. Prior layout checks above are historical, not checks of this revision.
- Production verification awaits owner review and merge; no deployment was performed.

## Introduction moved after the cover (2026-11-14)

At the owner's request, the existing 61-second introduction was moved from the final Appendix position to the second slide. The deck still has 15 slides: five main slides and ten Appendix slides. Slide IDs, accessible heading references, counters and footer labels follow the new order. The other slides retain their relative order; media, release wording and scope disclosures are unchanged. Previous numbered references above describe the historical arrangement.

Navigation and media-pause regression tests cover the new order. Viewport screenshots remain unverified due to the previously recorded Chromium permission limitation; the owner authorized release with that limitation.

## Appendix recheck (2026-12-23)

Rechecked against repository main `854adae00835835c45e77aeaf19da8a2c918de50`, the published releases and the production pages. This section supersedes the rows above where they differ. The five main slides are unchanged.

| Slide | Correction | Evidence |
| --- | --- | --- |
| Appendix 4 | Removed the statement that uptime-based AWS Battles are unfinished cloud work. The slide now says that Docker / Compose exercises are for local hosting only. | [Organizer guide](https://tenkacloud.com/docs/manual/organizer/#aws-problems), `infrastructure/lib/cloud-hosting/catalog.ts` |
| Appendix 7 | The browser demo is a sample of the participant screen, no longer labelled an old version. | [LP](https://tenkacloud.com/) `#try` (the label was removed in #3429), `landing/llms-full.txt` |
| Appendix 8 | Cloud hosting covers CloudFormation exercises and built-in coordination such as Cryptography Battle, not only hello-world. A full real-AWS event rehearsal is still outstanding. | Organizer guide, `README.ja.md` (the same statement is in v2.7.1) |
| Appendix 10 | The video solves one problem, Hello World. The Simulator runs only the AWS exercises reviewed for it. | `README.md`, Local AWS simulator |
| Presentations card | Five main slides, not four. | `landing/ss-bootcamp4-2026-11/index.html` |

TenkaCloud Simulator is released and still under development: v0.1.0 (2026-11-08) to [v0.2.0](https://github.com/susumutomita/TenkaCloudSimulator/releases/tag/v0.2.0) (2026-11-18), none marked as a pre-release.

Browser checks with headless Chromium 159 on Linux, static server rooted at `landing/`:

- 1440 × 900 and 390 × 844: all 15 slides, no horizontal page overflow, no missing images, no console errors.
- The three MP4 slides start from the native play control at both sizes, pause with the Space key and pause when the slide changes.
- YouTube: a click creates the 0–60 second embed and leaving the slide removes it. YouTube is blocked in this environment, so playback itself is still not verified.
- Print: before this change the PDF had 16 pages. Appendix 10 continued on a second page and main slide 2 lost its slide number. The PDF now has 15 pages, one per slide, each with its own number and with all four still images.
- Production: `/cloud-master/`, `/mail-detective/` and the browser demo open without sign-in. This closes the email-game check left open above.
