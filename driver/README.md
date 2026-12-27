## Crate collection for driver
---
*WIP*

## Dev Notes
---

### Build and flash
---
```bash
cargo build --features target_esp32s3 --target xtensa-esp32s3-none-elf --release
```
*Note: avoid building anything else than release builds...*

Flash and monitor
```bash
espflash flash target/xtensa-esp32s3-none-elf/release/datex-esp32-example --monitor
```

### Toolchain information...
---
Toolchain installation:
```bash
espup install --toolchain-version 1.95.0.0 --name esp32s3-1.95.0.0 --targets esp32s3
```


Verify rustc
```bash
rustc +esp32s3-1.95.0.0 -vV
```

```txt
rustc 1.95.0-nightly (95e5bda86 2026-04-15) (1.95.0.0)
binary: rustc
...
host: x86_64-unknown-linux-gnu
release: 1.95.0-nightly
LLVM version: 21.1.3
```


Verify gcc
```bash
xtensa-esp32s3-elf-gcc --version
```

```txt
xtensa-esp-elf-gcc (crosstool-NG esp-16.1.0_20260609) 16.1.0
```

#### Versions:
- rustup 1.29.3 (edbc831ce 2026-11-02)
- espup 0.19.0
- espflash 4.7.0
