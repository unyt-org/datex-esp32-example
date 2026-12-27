#![feature(yield_expr)]
#![feature(gen_blocks)]
#![no_std]
#![no_main]
extern crate alloc;

use core::time::Duration;
use datex_embedded::core::task::sleep;
use datex_embedded::core::time::now_ms;

use esp_hal::analog::adc::{Adc, AdcConfig, Attenuation};
use esp_hal::gpio::DriveMode;
use esp_hal::gpio::{Input, InputConfig, Pull};
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::spi::{
    Mode,
    master::{Config as SpiConfig, Spi},
};
use esp_hal::time::Rate;

use log::info;

use ds18b20::{Onewire, RomAddress};
use ina219::{CALIBRATION_VAL, Ina219};
use keypad::{GivenInput, InputCmd, KeyEvent, Keypad, MultiTapInput};
use mfrc522::{
    mfrc::Mfrc522,
    mifare::{AuthFrame, MifareClassik1k},
};

use datex_impls_esp32::crypto::AesContext;
use esp_hal::aes::Aes;

#[cfg(feature = "debug")]
use aes_peripheral_tests::crypto_tests;

const GIVEN_INPUT_MAX_LEN: usize = 13;

#[datex_embedded::main("../config.dx")]
async fn main(runtime: Runtime, ctx: Esp32Context) {
    info!("Endpoint: {:?}", runtime.endpoint());

    let mut aes = Aes::new(ctx.peripherals.AES);

    #[cfg(feature = "debug")]
    crypto_tests(&mut aes).await;

    // status led
    let mut led = Output::new(ctx.peripherals.GPIO5, Level::Low, OutputConfig::default()); // D2

    // setup keypad
    let row_config = OutputConfig::default().with_drive_mode(DriveMode::OpenDrain);
    let keypad_rows = [
        Output::new(ctx.peripherals.GPIO6, Level::High, row_config), // D3 -> R1
        Output::new(ctx.peripherals.GPIO7, Level::High, row_config), // D4 -> R2
        Output::new(ctx.peripherals.GPIO8, Level::High, row_config), // D5 -> R3
        Output::new(ctx.peripherals.GPIO9, Level::High, row_config), // D6 -> R4
    ];

    let col_config = InputConfig::default().with_pull(Pull::Up);
    let keypad_cols = [
        Input::new(ctx.peripherals.GPIO10, col_config), // D7 -> C1
        Input::new(ctx.peripherals.GPIO13, col_config), // A6/D23 -> C2
        Input::new(ctx.peripherals.GPIO14, col_config), // A7/D24 -> C3
    ];
    let mut keypad = Keypad::new(keypad_rows, keypad_cols);
    let mut multi_tap_input = MultiTapInput::new();
    let mut given_input = GivenInput::<GIVEN_INPUT_MAX_LEN>::default();
    let mut input_command_given: InputCmd = InputCmd::Read; // set read as default

    // set up I2C for the INA219.
    let i2c = I2c::new(ctx.peripherals.I2C0, I2cConfig::default())
        .unwrap()
        .with_sda(ctx.peripherals.GPIO11) // A4
        .with_scl(ctx.peripherals.GPIO12); // A5
    let mut ina = Ina219::new(i2c);

    match ina.read_config() {
        Ok(config) => {
            info!("INA219 config: {:#06x}", config); // expects 0x399f
            ina.calibrate(CALIBRATION_VAL);
        }
        Err(err) => info!("INA219 communication failed: {:?}", err),
    }

    // ldr module
    let mut adc1_config = AdcConfig::new();
    // attenuation 11dB: 0mV ~ 3100mV
    let mut ldr_pin = adc1_config.enable_pin(ctx.peripherals.GPIO1, Attenuation::_11dB); // A0
    let mut adc1 = Adc::new(ctx.peripherals.ADC1, adc1_config);
    let mut light_raw: u16 = 0;

    // temperature sensors
    let mut onewire = Onewire::new(ctx.peripherals.GPIO4); // A3
    const EXPECTED_SENSORS: usize = 2;
    let mut temp_sensors: Option<[RomAddress; EXPECTED_SENSORS]> = None;

    // mfrc522
    let spi = Spi::new(
        ctx.peripherals.SPI2,
        SpiConfig::default()
            .with_frequency(Rate::from_mhz(1))
            .with_mode(Mode::_0),
    )
    .unwrap()
    .with_sck(ctx.peripherals.GPIO48) // D13
    .with_mosi(ctx.peripherals.GPIO38) //D11
    .with_miso(ctx.peripherals.GPIO47); // D12

    // cs: chip select
    let rfid_cs = Output::new(ctx.peripherals.GPIO21, Level::High, OutputConfig::default()); // D10
    let rfid_rst = Output::new(ctx.peripherals.GPIO18, Level::High, OutputConfig::default()); // D9

    let mut mfrc = Mfrc522::new(spi, rfid_cs, rfid_rst);
    match mfrc.init_and_read_version() {
        Ok(version) => info!("mfrc522 version: {:#04x}", version), // expecting 0x92
        Err(err) => info!("mfrc522 init failed: {:?}", err),
    }

    loop {
        sleep(Duration::from_secs(5)).await;
        led.set_high();

        match mfrc.read_uid() {
            Ok(uid) => {
                info!(
                    "rfid uid: {:02X}:{:02X}:{:02X}:{:02X}",
                    uid[0], uid[1], uid[2], uid[3],
                );

                match mfrc.select_card(uid) {
                    Ok(sak) => {
                        info!("rfid sak: {:#04x}", sak);
                        if sak & 0x04 != 0 {
                            info!("rfid: further cascade level required");
                        } else {
                            info!("rfid: card selected succesfully");
                            info!("rfid: enter pin...");

                            // loop for keypad input
                            loop {
                                keypad.scan_matrix().await;
                                let now = Duration::from_millis(now_ms());

                                keypad.update_after_scan(now, |key_event| match key_event {
                                    // ignored
                                    KeyEvent::Down(_key) => {
                                        // info!("keypad: key down: {}", key);
                                    }
                                    KeyEvent::Release { key, duration: _ } => {
                                        // info!("keypad: rel: {}, time held: {:?}", key, duration);
                                        // check commands, otherwise multi tap input
                                        match key {
                                            // commit and write
                                            10u8 => {
                                                // reject input if too long
                                                if multi_tap_input.len > GIVEN_INPUT_MAX_LEN {
                                                    info!(
                                                        "Input rejected. abord write. reset buffer."
                                                    );
                                                    multi_tap_input.reset();
                                                } else {
                                                    for (i, input_char) in
                                                        multi_tap_input.as_copied_str().enumerate()
                                                    {
                                                        given_input.buff[i] = input_char;
                                                    }
                                                    given_input.given = true;
                                                    input_command_given = InputCmd::Write;
                                                }
                                            }
                                            // commit and read
                                            11u8 => {
                                                if multi_tap_input.len > GIVEN_INPUT_MAX_LEN {
                                                    info!(
                                                        "Input rejected. abord read. reset buffer."
                                                    );
                                                    multi_tap_input.reset();
                                                } else {
                                                    for (i, input_char) in
                                                        multi_tap_input.as_copied_str().enumerate()
                                                    {
                                                        given_input.buff[i] = input_char;
                                                    }
                                                    given_input.given = true;
                                                    input_command_given = InputCmd::Read;
                                                }
                                            }
                                            _ => {
                                                // catch all
                                                multi_tap_input.press(key, now_ms());
                                            }
                                        }
                                    }
                                });
                                multi_tap_input.tick(now_ms());

                                // wait for full input
                                if given_input.given {
                                    let input_pin = given_input.buff.map(|x| x as u8);

                                    match input_command_given {
                                        // '*' -> write
                                        // '*' -> hash given input and write hash in first sector
                                        InputCmd::Write => {
                                            info!("rfid: * write");

                                            let (data_key, pub_key, pri_key, salt, nonce) =
                                                AuthFrame::prep_encryption(input_pin).await;

                                            let (enc_pri_key, enc_pri_key_tag) =
                                                AesContext::take_over(&mut aes)
                                                    .aes_gcm_enc(
                                                        &data_key, &nonce, &pub_key, &pri_key,
                                                    )
                                                    .await
                                                    .unwrap();

                                            let auth_frame = AuthFrame::from_prepped_encryption(
                                                pub_key,
                                                enc_pri_key,
                                                enc_pri_key_tag,
                                                salt,
                                                nonce,
                                            );

                                            let _ = mfrc.handle_write(
                                                &uid,
                                                auth_frame.pub_key_blocks,
                                                auth_frame.enc_pri_key_blocks,
                                                auth_frame.enc_pri_key_tag,
                                                auth_frame.salt,
                                                auth_frame.nonce,
                                            );
                                        }
                                        // '#' -> read first sector -> check hash vs. given input
                                        // -> if match: success, todo: read second sector
                                        InputCmd::Read => {
                                            info!("rfid: # read");
                                            // closure to ensure crypto is stopped and card is halted even if read/write errors

                                            let auth_frame = mfrc.read_auth_frame(&uid);
                                            match auth_frame {
                                                Ok(auth_blocks) => {
                                                    /*
                                                    for block in auth_blocks.iter() {
                                                        info!("rfid: auth blocks: {:?}", block);
                                                    }
                                                    */
                                                    let auth_frame =
                                                        AuthFrame::from_blocks(auth_blocks);
                                                    let data_key = auth_frame
                                                        .derive_data_key_from_phrase(&input_pin)
                                                        .await;
                                                    let pri_key_dec_res =
                                                        AesContext::take_over(&mut aes)
                                                            .aes_gcm_dec(
                                                                &data_key,
                                                                &auth_frame.nonce,
                                                                auth_frame
                                                                    .pub_key_blocks
                                                                    .as_flattened(),
                                                                &auth_frame
                                                                    .enc_pri_key_blocks
                                                                    .as_flattened(),
                                                                &auth_frame.enc_pri_key_tag,
                                                            )
                                                            .await;

                                                    match pri_key_dec_res {
                                                        Ok(unsized_pri_key) => {
                                                            let pri_key: [u8; 32] =
                                                                unsized_pri_key.try_into().unwrap();
                                                            info!(
                                                                "rfid: key retrieved. access granted."
                                                            );
                                                        }
                                                        Err(err) => {
                                                            info!(
                                                                "rfid: error retrieving key: {:?}",
                                                                err
                                                            );
                                                        }
                                                    }
                                                }
                                                Err(err) => {
                                                    info!("rfid: error on read: {:?}", err);
                                                }
                                            }
                                        }
                                        // no such command: chatch all
                                        _ => {
                                            info!("rfid: invalid command.");
                                            // halt card
                                            if let Err(err) = mfrc.halt_card() {
                                                info!("rfid: opration error: {:?}", err);
                                            }
                                        }
                                    }
                                    // cleanup keypad state
                                    multi_tap_input.reset();
                                    given_input = GivenInput::default();
                                    break;
                                }

                                sleep(Duration::from_millis(10)).await;
                            }
                        }
                    }
                    Err(err) => {
                        info!("rfid: card selection failed: {:?}", err);
                    }
                }
            }
            Err(err) => {
                info!("rfid error: {:?}", err);
            }
        }

        light_raw = adc1.read_blocking(&mut ldr_pin);
        info!("LDR raw ADC: {:?}", light_raw);

        ina.read_measurements().log();

        temp_sensors = match temp_sensors {
            // if no addresses, attempt a search
            None => match onewire.search_addresses() {
                Ok(sensors) => Some(sensors),
                Err(err) => {
                    info!("Error while searching for addresses: {:?}", err);
                    None
                }
            },
            // read temperatures at given addresses
            // and set addresses to none if reading error occurs
            Some(sensors) => match onewire.read_temperatures(&sensors) {
                Ok(temperatures) => {
                    for (idx, temp) in temperatures.iter().enumerate() {
                        info!("Sensor nr. {:?} reads: {:?}°C", idx, temp);
                    }
                    temp_sensors
                }
                Err(err) => {
                    info!("Error reading sensors: {:?}", err);
                    None
                }
            },
        };

        sleep(Duration::from_secs(5)).await;
        led.set_low();
        runtime.com_hub().print_metadata();
    }
}
