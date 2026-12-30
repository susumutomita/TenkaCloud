# CPython for WASI

What the simulated Lambda runs functions with: CPython 3.12.16 with SQLite 3.54.1, unmodified, built
by the WASI SDK 34 into one WebAssembly module, and its library compiled to bytecode.

| File | What it is | SHA-256 |
| --- | --- | --- |
| `python.wasm.gz` | The interpreter | `6e637be0e159d1430239aa86573c665bd142af43d571b238e6aa43496df5dd72` |
| `library.zip` | The library, without its sources | `e6e867f35b79dda2eb54e3942e7b5edf5c070e21b491367993ca89f95532dd0b` |
| `notices.txt.gz` | The notices of everything that is in them | `f53cd4d95b4d8112c0d360e6c8225e021117e9ab173fb0ccafefb8fc1e4288e8` |

The interpreter and the notices come from
[TenkaCloudSimulator at `2300f805`](https://github.com/susumutomita/TenkaCloudSimulator/tree/2300f805dcf17a5fcdb9c4eec1a2de05076850a0).
There, `tools/python/build.sh` builds them from pinned sources, and `third_party/python.json` names
every source, digest and notice.

The library is compiled by the interpreter itself, because reading the sources would take a second of
every call. Take `internal/workload/python/assets/stdlib.zip` of that commit
(`de337b9c877d29c3f52630f4754e13d1e33a59ae59e12471b57cf1445fcfc40b`), then:

```sh
cd rust
cargo run --release -p tenkacloud-python --example library -- stdlib.zip crates/python/assets/library.zip
```

Bytecode belongs to one version of the interpreter, so a new interpreter needs a new library.

## Check the browser runtime

A web worker runs CPython directly. Only the compiled interpreter and the read-only library
are shared. Each invocation gets its own memory, files and callback into the Simulator. The
callback answers a synchronous SDK call with the rights of the function. It needs neither
shared memory nor a network connection. The browser runtime refuses blocking sleeps with
`ENOTSUP` so they cannot stall the event.

The browser copy of the interpreter has a 128 MiB memory limit and periodically checks the
deadline inside loops, including loops without system calls. The original assets above stay
unchanged. The `browser` feature builds the separate WASI module. Leave it off the event host.

For a standalone check use the workspace's version of the `wasm-bindgen` CLI (0.2.130) and
Python 3 for ZIP creation and a local static server. From the repository root run

```sh
cd rust
out=target/python-check
cargo rustc --locked -p tenkacloud-python --lib --crate-type cdylib --features browser \
  --profile worker --target wasm32-unknown-unknown
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section \
  --out-dir "$out/python" --out-name wasi target/wasm32-unknown-unknown/worker/tenkacloud_python.wasm
cargo run --locked -p tenkacloud-python --example prepare_browser -- "$out/python"
cp crates/python/tests/browser/index.html crates/python/tests/browser/check.js "$out/"
python3 -m zipfile -c "$out/guest.zip" crates/python/tests/browser/guest.py
python3 -m http.server 4319 --bind 127.0.0.1 --directory "$out"
```

Open [the check](http://127.0.0.1:4319/) and look for **Passed**. It exercises concurrent
loading, two SDK calls with a local test callback, logs, isolation, memory and timeout errors,
and another invocation after a timeout. It does not start an event or test scoring.
