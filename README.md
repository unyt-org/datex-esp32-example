# DATEX Core on ESP32 - Example Project

## Using the Wokwi Simulator

1. Install the wowki CLI tool: `curl -L https://wokwi.com/ci/install.sh | sh`
2. Generate a new Wokwi project: `wokwi-cli init`
   -> firmware: firmware.bin
   -> elf: target/xtensa-esp32s3-none-elf/release/datex-esp32-example
3. Generate the firmware.bin:
   	```sh
   	espflash save-image \
		--chip esp32s3 \
		--partition-table partitions.csv \
		target/xtensa-esp32s3-none-elf/release/datex-esp32-example \
		firmware.bin
	```
4. Set the WOKWI_CLI_TOKEN environment variable with your Wokwi API token
5. Run the Wokwi project in CLI: `wokwi-cli run` (paid license required?)
