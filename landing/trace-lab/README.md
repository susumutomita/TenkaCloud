# Trace Lab

A static investigation exercise at `/trace-lab/`. Based on a real theft, it asks the reader to read fictional transaction graphs, contract code and logs, and to work out where the stolen funds went and how the intruder got in. It uses no signup, server, external API, AWS or Docker.

Every address, transaction, contract, domain and company in the exercise is made up. Addresses contain `FAKE`, and domains use the reserved `.example`. Statements about real incidents carry sources, and a figure we could not confirm is named as unconfirmed on the page. The lab covers tracing and defense only. It contains no instructions for attacks or money laundering.

## Answers and records

Grading happens in the browser, and anyone can read the answers in the page's code. The record on screen is a record of practice, not a certification of ability. Do not use it for rankings or prizes.

Progress is stored only in that browser's `localStorage`, under `tenkacloud.trace-lab.v1`. "Erase my record" deletes it. The page says so when it cannot save, or when it cannot read a saved record.

## Episode 1: The first three hours

| Order | Viewpoint | What to identify |
| --- | --- | --- |
| 1 | Flow of funds | The unspent balance at the end of the change |
| 2 | Contracts and logs | Why funds kept leaving after the pause, and how much permission is left |
| 3 | Flow of funds | The addresses run by one operator, and the one a freeze can still reach |
| 4 | Contracts and logs | The funds that crossed the bridge, and the exchange deposit address |
| 5 | Infrastructure and techniques | The path from the program that asked for signatures back to the way in, with ATT&CK techniques |
| 6 | Past cases and defense | Measures that stop all five stages with limited staff time |

Each checkpoint has two steps: identify it, then show why you concluded that. Passing both opens the explanation and the next checkpoint. A wrong answer never shows which part is wrong.

## Adding an episode

One file in `episodes/` holds a whole episode. The screens and the grading code stay as they are.

1. Create a file such as `episodes/s1e02.js` that exports `EPISODE`. Use `s1e01.js` as an example.
2. Add one line to `episodes/index.js`.
3. If the episode teaches a new concept, add it to `concepts.js` with `requires`, the concepts to know first.
4. When you mention a real incident, use a source from `episodes/sources.js`. Leave out what the sources do not confirm.
5. Run the checks below.

`EPISODE` has this shape. All text is a pair of `{ ja, en }`.

| Field | Content |
| --- | --- |
| `id`, `number`, `title`, `summary` | An id such as `s1e02`, the episode number, title and summary |
| `briefing`, `ending` | Opening and closing text |
| `checkpoints[].viewpoint` | One of `flow`, `contract`, `infrastructure`, `defense` |
| `checkpoints[].teaches` | Concept ids from the knowledge map |
| `checkpoints[].views` | Evidence: `graph`, `table`, `code`, `terms`, `cards` |
| `checkpoints[].check`, `why` | The question, answer form (`parts`), hints, and nudges for common misses (`mistakes`) |
| `checkpoints[].explanation` | The explanation, the real case and its sources |

There are five kinds of answer form.

| `type` | How to answer |
| --- | --- |
| `trail` | From a starting address, choose the next hop and the clue that settled it, one hop at a time |
| `select` | Select everything that applies, and nothing else |
| `fields` | Type a name read from the records, or a number you worked out |
| `match` | Match each item with an option |
| `plan` | Choose measures that cover every stage within a fixed amount of staff time |

In a graph, `at` is `[position along the flow, lane]`. The flow runs left to right on a desktop and top to bottom on a phone.

`scripts/landing/trace-lab-format.ts` checks the data. It finds missing translations, addresses that do not look fictional, domains that could be real, missing sources, a reference answer that does not pass, and lines drawn over an unrelated address. It also keeps the chance of passing a step with one blind guess at one in a hundred or less. The tests play an unpublished second episode (`trace-lab-fixture.ts`) through the screens to show that data alone is enough.

## Checks

```sh
bun run stamp:landing-assets
bun test scripts/landing/trace-lab.test.ts scripts/landing/trace-lab-screen.test.ts
python3 -m http.server 19980 --bind 127.0.0.1 --directory landing
```

Open `http://127.0.0.1:19980/trace-lab/?lang=en`, or `lang=ja` for Japanese. How long people take and how much they learn have not been measured.
