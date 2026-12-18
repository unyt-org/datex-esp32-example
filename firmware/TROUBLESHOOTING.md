# Troubleshooting

This document provides solutions to common issues you may encounter while
working with this project.

## Project compiles and flashes, but gets stuck on execution - Error message: "Image contains multiple DROM segments. Only the last one will be mapped"

Make sure you update `espflash` to the latest version:
```shell
cargo install cargo-espflash --locked --force
```
