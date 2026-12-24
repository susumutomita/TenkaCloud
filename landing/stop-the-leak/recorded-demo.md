# First exercise video provenance

The landing page shows one recording per language of the [/stop-the-leak/](README.md) page. Both are 30.2 seconds, 907 frames, H.264, 864 × 1200, 30 fps, silent, with burned-in captions in the language of the page.

| File | Bytes | SHA-256 |
| --- | --- | --- |
| [stop-the-leak.ja.mp4](../videos/lp/stop-the-leak.ja.mp4) | 1,307,899 | `9ce9d37a268319054b8f9d0e1ef219f864fc1faed2ea04c826fbfd05d9cb2e0a` |
| [stop-the-leak.en.mp4](../videos/lp/stop-the-leak.en.mp4) | 1,357,779 | `99aa0ef91fb737ffbc40dbe044aabe2648013ae066534f2b43b01e543b741190` |

- Message: someone else's data is visible → fix the rule → the leak stops and the owner can still read → try it yourself.
- Poster and landing page stills: `../assets/stop-the-leak/{poster,leak,fixed}.{ja,en}.jpg`. The poster is a frame of the video. The two stills are screenshots of the same page from a separate run of the same script, 480 CSS pixels wide.
- Source: the exercise added by commit `d9b414b5`, plus a style change for Japanese line breaks that was committed together with these videos. The recorded page carries the asset version `cc8aa84a5b`. This identifies the page even if the commit is rewritten when it is merged.
- Capture conditions: 2026-12-24 (UTC), Linux, headless Chrome for Testing 159.0.8154.112 driven by playwright-core 1.64.1, ffmpeg 6.1.1, 432 × 480 CSS pixels at double density with reduced motion. The page was served from `127.0.0.1`. No AWS account, Docker host, Simulator or public server took part, because the exercise uses none.
- Operations: open the member's own record, change the number to Member B's, choose the owner rule, apply it, open Member B's record again (403), open the own record again (200), run the check (eight reads, passed). The script stops if the page does not reach the expected state after a click, so a failed run leaves no video.
- Edits: every frame is a screenshot of the running page. The caption band above it and the blue pointer are added. The page jumps to an answer at once; the recording replays that jump as a short scroll. Waits are cut. The captions say that a script operates the page and that waits are shortened.
- Data: names, addresses and contacts are fictional, and the numbers are random for each run. No key, account ID, private URL or real person appears.
- Inspection: both files decoded in full with ffmpeg; contact sheets at one frame per second (30 frames per language), the posters and the stills reviewed by eye for fictional data, wording and clipped text.

## What it does not show

- How long a person needs. No first-time visitor has been timed, and 30 seconds is the length of the recording only.
- Recovery of data that was already read, the safety of any other site, real AWS or the Simulator.

## Recording again

Needed whenever the page, its text or its style changes.

```sh
HOST_E2E_CHROMIUM=/path/to/chrome bun scripts/landing/onboarding-videos/render-stop-the-leak.ts landing
bun run stamp:landing-assets
```

Then review the result, and update the sizes, hashes, versions and date above. `scripts/landing/first-exercise-entry.test.ts` compares the hashes with the files. If a still changes its size, update `width` and `height` in `landing/index.html` and run `bun run generate:landing-locales`.

## Earlier landing page videos

They stay where they were. None of them is this exercise.

| File | Used by |
| --- | --- |
| `tenkacloud-60s.mp4` | landing page (whole product), both root READMEs, `landing/sales/`, BootCamp #4 slides. [Record](../../docs/assets/lp-60s/README.md) |
| `tenkacloud-30s.mp4`, `tenkacloud-30s-vertical.mp4` | both root READMEs as the earlier overview; the 16:9 file also in `landing/sales/`. Not on the landing page |
