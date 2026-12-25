
## Added by TenkaCloud: programs this notice did not cover

The text above is unkernel's own notice, unchanged. The corresponding source of
everything below is in the source archive at ../../sources/arm64/.

### The Rust standard library in `sdk/kwvk-naga.wasm`

The module contains the standard library of Rust 1.100.1 (`std`, `core`,
`alloc`) and the crates that library links for this target. They are used under
MIT.

- Rust: Copyright (c) The Rust Project Contributors
- hashbrown 0.17.1: Copyright (c) 2016 Amanieu d'Antras
- cfg-if 1.0.4, dlmalloc 0.2.14, rustc-demangle 0.1.28: Copyright (c) 2014 Alex
  Crichton
- compiler_builtins: MIT AND Apache-2.0 WITH LLVM-exception, parts of it from
  LLVM's compiler-rt, Copyright the LLVM Project contributors. The Apache-2.0
  text is in `package/LICENSE-APACHE`.

```
Permission is hereby granted, free of charge, to any
person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the
Software without restriction, including without
limitation the rights to use, copy, modify, merge,
publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software
is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice
shall be included in all copies or substantial portions
of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF
ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT
SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR
IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
```

### Programs in the Debian guest that no Debian package owns

- `/usr/bin/glimmer` is unkernel's own game (`guest/src/glimmer.c`),
  GPL-2.0-or-later, Copyright (C) 2026 Pooya Parsa. It contains musl, under the
  MIT notice above.
- `/usr/lib/kw/xwayland-satellite` 0.8.3 is Fedora's build, under MPL-2.0. It
  contains the standard library of Rust 1.99.1 and the crates vendored in
  Fedora's source package. That package is in the source archive.

### Rust code inside Debian packages

Debian's `sqv` and `python3-bcrypt` contain the standard library of Rust 1.85.0
and the Rust packages listed under `debian/built-using/` in the source archive.
The copyright files in the guest cover the two packages themselves. The license
terms of the Rust code they contain are in each package's `debian/copyright`
there.
