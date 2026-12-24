# Stop the leak

A static, single-exercise page at `/stop-the-leak/`. A fictional member opens their own record, changes the number, and sees another member’s address. They fix the rule that decides who may receive a record, then check that the leak has stopped and owners can still read.

## What plays the server

The server is a program running in a module Web Worker inside the visitor’s own browser tab. It is not a public server, AWS, a VM or the TenkaCloud Simulator, and the page says so. Each page load starts one worker. “Start over” ends that worker and starts a new one; reloading or closing the tab ends it as well. Nothing is stored.

| File | Role |
| --- | --- |
| `access-policy.mjs` | Unmodified copy of the rule evaluator |
| `exercise-server.js` | Records, the active rule, reads and the check |
| `server-worker.js` | Runs the exercise server in a worker |
| `session.js` | One worker per visit, timeouts and crashes |
| `app.js`, `copy.js`, `style.css` | Page, Japanese, English and Spanish text, layout |
| `en/index.html`, `es/index.html` | Generated from `index.html` and `copy.js`; do not edit |

## Source of the evaluator

`access-policy.mjs` is copied byte for byte from [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge), where it is shared by the full-length exercise and its short introduction. It is Apache-2.0, like this repository.

- Path: `runtimes/stackstack/app/access-policy.mjs`
- Commit: `478ef020300c8974b3434f4069372316fa3c27e9` (last changed in `14065fff2b16cf0d687a623535264385bb0d2041`)
- SHA-256: `475120e2befa7d1a608498ce5cde234cb1f6577f817375896d47c4fc652ea0a7`

The operations and the check follow `challenges/stackstack-defend/intro/worker.mjs` at the same commit. Loopback HTTP is replaced with a function call, because a browser tab cannot listen on a port. A test pins the hash. To update the copy, change the file, this record, the hash in the test and the `?v=` value in `exercise-server.js` together.

## What the check proves

It makes eight reads: Members A and B each open both existing records and two records created for that run with new random numbers. Owners must receive exactly their own record, and everyone else must be refused with 403. Refusing everyone, shutting the site down, limiting the number of reads and listing the two known numbers all fail. The visitor must also have opened both records before the fix.

A pass covers this fictional site only. It does not recover information that was already seen, prove that another site is safe or certify anyone’s ability. The code runs in the visitor’s browser, so it is a learning tool and not a proctored score.

If the worker crashes or does not answer within 4 seconds (15 seconds for the first answer, which includes loading), the page says nothing has been verified and offers a new start. It never shows a pass.

## Data and measurement

Names, addresses and contacts are fictional. There are no input fields. The Content Security Policy blocks every connection, and the page has no analytics, so choices, results and records are not sent anywhere on their own.

After a pass, the visitor can share a short text: one square per check up to the first pass, and the page’s address. It never names the rule that passed. Nothing is sent until they press a button, which opens X, Reddit or LinkedIn in a new tab with that text or address.

## Languages and shared links

A `?lang=` value wins, then the language of the page (`en/`, `es/`), then the browser’s languages; anything else gets English. X, Reddit and Slack build a link preview from the served HTML, so each language has its own page with its own title, description and image. The address bar follows the language on screen, so a copied link previews correctly.

`bun run stamp:landing-assets` and `bun run generate:landing-locales` write the generated pages. The images come from `scripts/landing/onboarding-videos/render-og-cards.ts`, which draws a record really returned by the exercise server.

## Verify

```sh
bun test scripts/landing/stop-the-leak.test.ts
bun run stamp:landing-assets
python3 -m http.server 19980 --bind 127.0.0.1 --directory landing
```

Open `http://127.0.0.1:19980/stop-the-leak/en/`.

## Video

The short video on the landing page is a recording of this page being operated. Its conditions and how to record it again are in the [recording record](recorded-demo.md).

## Not verified

- No first-time visitor has been observed, so no completion time is claimed.
- Real phones and browsers other than Chromium have not been tested.
- The page does not connect to the TenkaCloud Simulator, and this exercise has not been run on it.
