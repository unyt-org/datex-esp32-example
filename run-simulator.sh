#!/usr/bin/env bash
set -e

# Build the Rust project for ESP32-S3
cargo build --release --target xtensa-esp32s3-none-elf --features target_esp32s3

# Save firmware image with espflash
espflash save-image \
    --chip esp32s3 \
    --partition-table partitions.csv \
    target/xtensa-esp32s3-none-elf/release/datex-esp32-example \
    firmware.bin

# 3. Run in Wokwi simulator
wokwi-cli ./