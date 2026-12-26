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
