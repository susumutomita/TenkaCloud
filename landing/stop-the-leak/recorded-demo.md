# First exercise video provenance

There is one recording per language of the [/stop-the-leak/](README.md) page. The landing page shows the Japanese and English ones, and the Spanish one is for sharing. Each is 30.2 seconds, 907 frames, H.264, 864 × 1200, 30 fps, silent, with burned-in captions in the language of the page.

| File | Bytes | SHA-256 |
| --- | --- | --- |
| [stop-the-leak.ja.mp4](../videos/lp/stop-the-leak.ja.mp4) | 1,314,285 | `79bfabc8e55af206790629e4c0311be26a32cd27b875a097cdc855c68412dc83` |
| [stop-the-leak.en.mp4](../videos/lp/stop-the-leak.en.mp4) | 1,345,465 | `95b87fcb6ee3c8edab03bcbd69f7977ee15c79d695a441b1a46231f85cf8e922` |
| [stop-the-leak.es.mp4](../videos/lp/stop-the-leak.es.mp4) | 1,621,328 | `19cf9621ad695e58a356da39ddd5c50b3aa7881922c5239a6122d9d79910a211` |

- Message: someone else's data is visible → fix the rule → the leak stops and the owner can still read → try it yourself.
- Poster and landing page stills: `../assets/stop-the-leak/{poster,leak,fixed}.{ja,en}.jpg`, and a poster for Spanish. The poster is a frame of the video. The two stills are screenshots of the same page from a separate run of the same script, 480 CSS pixels wide.
- Source: the page as committed together with these videos. The recorded page carries the asset version `fac72cd656`. This identifies the page even if the commit is rewritten when it is merged.
- Capture conditions: 2026-12-24 (UTC), Linux, headless Chrome for Testing 159.0.8154.112 driven by playwright-core 1.64.1, ffmpeg 6.1.1, 432 × 480 CSS pixels at double density with reduced motion. The page was served from `127.0.0.1`. No AWS account, Docker host, Simulator or public server took part, because the exercise uses none.
- Operations: open the member's own record, change the number to Member B's, choose the owner rule, apply it, open Member B's record again (403), open the own record again (200), run the check (eight reads, passed). The script stops if the page does not reach the expected state after a click, so a failed run leaves no video.
- Edits: every frame is a screenshot of the running page. The caption band above it and the blue pointer are added. The page jumps to an answer at once; the recording replays that jump as a short scroll. Waits are cut. The captions say that a script operates the page and that waits are shortened.
- Data: names, addresses and contacts are fictional, and the numbers are random for each run. No key, account ID, private URL or real person appears.
- Inspection: contact sheets of 12 frames per language, the posters and the stills reviewed by eye for fictional data, wording and clipped text.
- README animations: `docs/assets/stop-the-leak/stop-the-leak.{en,es}.gif` are the first 11 seconds of these videos, 432 pixels wide at 10 fps. They stop before the fix so that they do not give the answer away.

## What it does not show

- How long a person needs. No first-time visitor has been timed, and 30 seconds is the length of the recording only.
- Recovery of data that was already read, the safety of any other site, real AWS or the Simulator.

## Recording again

Needed whenever the page, its text or its style changes.

```sh
HOST_E2E_CHROMIUM=/path/to/chrome bun scripts/landing/onboarding-videos/render-stop-the-leak.ts landing
bun run stamp:landing-assets
for l in en es; do
  ffmpeg -y -t 11 -i landing/videos/lp/stop-the-leak.$l.mp4 -vf "fps=10,scale=432:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=64[p];[b][p]paletteuse=dither=none" docs/assets/stop-the-leak/stop-the-leak.$l.gif
done
```

Then review the result, and update the sizes, hashes, versions and date above. `scripts/landing/first-exercise-entry.test.ts` compares the hashes with the files. If a still changes its size, update `width` and `height` in `landing/index.html` and run `bun run generate:landing-locales`.

## Earlier landing page videos

They stay where they were. None of them is this exercise.

| File | Used by |
| --- | --- |
| `tenkacloud-60s.mp4` | landing page (whole product), both root READMEs, `landing/sales/`, BootCamp #4 slides. [Record](../../docs/assets/lp-60s/README.md) |
| `tenkacloud-30s.mp4`, `tenkacloud-30s-vertical.mp4` | both root READMEs as the earlier overview; the 16:9 file also in `landing/sales/`. Not on the landing page |
