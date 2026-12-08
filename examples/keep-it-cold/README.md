# Keep It Cold

A standalone phone-friendly defensive exercise. The fictional restaurant's refrigerator is warming up: use the local exercise terminal to start cooling, find the cause, and recover service before the kitchen runs out of food.

## Run locally

From this directory, run `node --test` to check the exercise. Serve the `web/` directory with any static HTTP server, for example `python3 -m http.server 8000 --bind 127.0.0.1 --directory web`, then open <http://127.0.0.1:8000/>.

## Scope

- Both rounds run in the browser. All incident events, logs, credentials metadata, and temperatures are fictional. No credentials or attack payloads are stored or used.
- The terminal accepts only exercise commands. There is no shell execution and no connection to AWS.
- In the first round, the editor checks a fixed parameterized query; pasted JavaScript and SQL are not executed.
- The second round requires containment and restoration: make the fictional bucket private, disable the exposed credential, and restore the approved application version.
- This example does not use TenkaCloud Battle scoring, TenkaCloudSimulator, or physical equipment.
