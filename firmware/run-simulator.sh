#!/usr/bin/env bash
set -e

# Build and save firmware image with espflash
cargo build-image-esp32s3

# 3. Run in Wokwi simulator
wokwi-cli ./