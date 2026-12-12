# Practice mode source inventory

Use the exact revisions and corresponding build files when packaging the browser VM. Keep the complete sources and build instructions available alongside the binary download. The local `legal-info` output by itself does not include every required material.

| Shipped material | Exact source |
| --- | --- |
| VM configuration, recovery scripts and 32-bit guest tools | This TenkaCloud directory and its build scripts |
| Buildroot 2024.05.2 and BusyBox package recipe | <https://github.com/buildroot/buildroot/tree/078f99a31528e27b97cc49d51bca9da95a6a036c> |
| Linux 6.6.164 | <https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.6.164.tar.xz> and the Buildroot kernel configuration and fragment |
| BusyBox 1.36.1 | <https://www.busybox.net/downloads/busybox-1.36.1.tar.bz2> and the applied Buildroot patches/config |
| Bootlin x86-i686 musl 2024.02-1 | <https://toolchains.bootlin.com/downloads/releases/sources/>; record the release's source manifest and toolchain build configuration |
| Statically linked musl 1.2.5 | <https://sources.buildroot.net/musl/musl-1.2.5.tar.gz> and the corresponding toolchain patches |
| v86 WebAssembly and JavaScript | npm v86 0.5.494+g3d290f2, <https://github.com/copy/v86/tree/3d290f2fcdde31e41a70374fc87fc6ba19bc6849> |
| SeaBIOS and VGA BIOS images | <https://github.com/qemu/seabios/tree/ea1b7a0733906b8425d948ae94fba63c32b1d425> and the pinned v86 production BIOS configuration (it builds both images) |
| Simulator application and bundled console | <https://github.com/susumutomita/TenkaCloudSimulator/tree/eb86ff8629f352e06e273dce88d31b0756870f5b> plus the i686 build patch and the overlays `build/embedded-console.patch`, `build/embedded-logs.patch` |
| Python and WASI runtime | The pinned Simulator source's `tools/python` and `third_party/PYTHON-NOTICES.txt` |
| Browser WASI adapter | `@bjorn3/browser_wasi_shim` 0.4.2 with its MIT and Apache license files |

Never publish the internal QA package. Before serving the practice bundle publicly, assemble and verify the corresponding-source files, applied patches, actual guest configuration, and third-party notices; publish them with the release artifact. Validate this as a separate step from green unit and browser tests.
