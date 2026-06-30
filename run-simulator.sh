#!/usr/bin/env bash
set -e

# Build and save firmware image with espflash
cargo espflash save-image \
    --chip esp32s3 \
    --partition-table partitions.csv \
    --bin datex-esp32-example \
    --release \
    --features target_esp32s3 \
    --target xtensa-esp32s3-none-elf \
    firmware2.bin

# 3. Run in Wokwi simulator
wokwi-cli ./