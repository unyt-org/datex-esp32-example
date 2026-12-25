#![feature(yield_expr)]
#![feature(gen_blocks)]
#![no_std]
#![no_main]
extern crate alloc;

use core::time::Duration;
use datex_embedded::core::task::sleep;
use datex_embedded::core::time::now_ms;

use esp_hal::analog::adc::{Adc, AdcConfig, Attenuation};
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
use keypad::{KeyEvent, Keypad};
use mfrc522::{Mfrc522, regs};

use datex_facades::crypto::Crypto;
use datex_impls_esp32::crypto::CryptoEsp32;

use esp_hal::aes::Aes;
use esp_hal::gpio::DriveMode;
use esp_hal::gpio::{Input, InputConfig, Pull};

#[cfg(feature = "debug")]
use hex_literal::hex;

fn repeating_xor(data: &[u8; 32], key: &[u8; 5]) -> [u8; 32] {
    let mut result = [0u8; 32];
    for (i, byte) in data.iter().enumerate() {
        result[i] = byte ^ key[i % key.len()];
    }
    result
}

#[datex_embedded::main("../config.dx")]
async fn main(runtime: Runtime, ctx: Esp32Context) {
    info!("Endpoint: {:?}", runtime.endpoint());

    let mut aes = Aes::new(ctx.peripherals.AES);
    // #[cfg(feature = "debug")]
    {
        info!("crypto tests: running");
        // checking hardware accelerated aes-gcm on test vectors from:
        // https://csrc.nist.gov/CSRC/media/Projects/Cryptographic-Algorithm-Validation-Program/documents/mac/gcmtestvectors.zip?
        {
            // very first one from list...
            let key = hex!("b52c505a37d78eda5dd34f20c22540ea1b58963cf8e5bf8ffa85f9f2492505b4");
            let nonce = hex!("516c33929df5a3284ff463d7");
            let tag = hex!("bdc1ac884d332457a1d2664f168c76f0");

            let enc = CryptoEsp32::aes_gcm_enc(&mut aes, &key, &nonce, &[], &[])
                .await
                .unwrap();
            assert_eq!(tag, enc.1);
        }
        {
            /*
            [Keylen = 256]
            [IVlen = 96]
            [PTlen = 128]
            [AADlen = 160]
            [Taglen = 128]
            */
            let key = hex!("83688deb4af8007f9b713b47cfa6c73e35ea7a3aa4ecdb414dded03bf7a0fd3a");
            let nonce = hex!("0b459724904e010a46901cf3");
            let pt = hex!("33d893a2114ce06fc15d55e454cf90c3");
            let aad = hex!("794a14ccd178c8ebfd1379dc704c5e208f9d8424");
            let ct = hex!("cc66bee423e3fcd4c0865715e9586696");
            let tag = hex!("0fb291bd3dba94a1dfd8b286cfb97ac5");

            let enc = CryptoEsp32::aes_gcm_enc(&mut aes, &key, &nonce, &aad, &pt)
                .await
                .unwrap();
            assert_eq!(ct.to_vec(), enc.0);
            assert_eq!(tag, enc.1);

            let dec = CryptoEsp32::aes_gcm_dec(&mut aes, &key, &nonce, &aad, &enc.0, &enc.1)
                .await
                .unwrap();
            assert_eq!(dec.as_slice(), pt);
        }
        // checking software vs hardware aes-ctr
        {
            let mut key = [0u8; 32];
            for (i, val) in key.iter_mut().enumerate() {
                if i % 2 == 0 {
                    *val = 1;
                }
            }
            let iv = [0u8; 16];
            let plaintext = &[19u8, 17u8, 13u8, 11u8, 7u8, 5u8, 3u8, 2u8, 254u8];

            let ciphertext_a = CryptoEsp32::aes_ctr(&mut aes, &key, &iv, plaintext)
                .await
                .unwrap();
            let deciphered_a = CryptoEsp32::aes_ctr(&mut aes, &key, &iv, &ciphertext_a)
                .await
                .unwrap();

            let ciphertext_b = <CryptoEsp32 as Crypto>::aes_ctr_encrypt(&key, &iv, plaintext)
                .await
                .unwrap();
            let deciphered_b = <CryptoEsp32 as Crypto>::aes_ctr_encrypt(&key, &iv, &ciphertext_b)
                .await
                .unwrap();
            assert_eq!(&ciphertext_a, &ciphertext_b);
            assert_eq!(&deciphered_a, &plaintext);
            assert_eq!(&deciphered_b, &plaintext);
            assert_ne!(&ciphertext_a, &plaintext);
        }
        info!("crypto tests: success");
    }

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

    // keypad input state
    let mut keypad_input_idx: usize = 0;
    let mut keypad_input = [0u8; 6];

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
    let version = mfrc.read_reg(regs::VERSION);
    info!("mfrc522 version: {:#04x}", version); // expecting 0x92
    mfrc.init();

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
                                    KeyEvent::Down(_key) => {
                                        // info!("keypad: key down: {}", key);
                                    }
                                    KeyEvent::Release { key, duration: _ } => {
                                        // info!("keypad: rel: {}, time held: {:?}", key, duration);
                                        keypad_input[keypad_input_idx] = key;
                                        keypad_input_idx += 1;
                                    }
                                });

                                // wait for full input
                                if keypad_input_idx == 6 {
                                    let lead_char = keypad_input[0];
                                    // ensure all characters except first are digits and extract pin
                                    if keypad_input[1..].iter().any(|&key| key > 9) {
                                        info!("rfid: invalid pin");
                                        // continue input loop instead of proper handling
                                        keypad_input = [0u8; 6];
                                        keypad_input_idx = 0;
                                        sleep(Duration::from_millis(10)).await;
                                        info!("rfid: try again...");
                                        continue;
                                    }
                                    let input_pin: [u8; 5] = keypad_input[1..].try_into().unwrap();

                                    // hash input pin and split
                                    let input_pin_hashed =
                                        <CryptoEsp32 as Crypto>::hash_sha256(&input_pin)
                                            .await
                                            .unwrap();
                                    let (lhs_unsized, rhs_unsized) = input_pin_hashed.split_at(16);
                                    let input_pin_hash_lhs: [u8; 16] =
                                        lhs_unsized.try_into().unwrap();
                                    let input_pin_hash_rhs: [u8; 16] =
                                        rhs_unsized.try_into().unwrap();

                                    let ikm = repeating_xor(&input_pin_hashed, &input_pin);
                                    let data_key =
                                        <CryptoEsp32 as Crypto>::hash_sha256(&ikm).await.unwrap();

                                    match lead_char {
                                        // '*' -> write
                                        // '*' -> hash given input and write hash in first sector
                                        10u8 => {
                                            info!("rfid: * write");

                                            // gen sig keys -> split into blocks
                                            let (pub_key, pri_key) =
                                                <CryptoEsp32 as Crypto>::gen_ed25519()
                                                    .await
                                                    .unwrap();

                                            let x_pri_key: [u8; 32] = CryptoEsp32::aes_ctr(
                                                &mut aes, &data_key, &[0u8; 16], &pri_key,
                                            )
                                            .await
                                            .unwrap()
                                            .try_into()
                                            .unwrap();
                                            let (lhs_unsized, rhs_unsized) = x_pri_key.split_at(16);
                                            let pri_key_lhs: [u8; 16] =
                                                lhs_unsized.try_into().unwrap();
                                            let pri_key_rhs: [u8; 16] =
                                                rhs_unsized.try_into().unwrap();

                                            let (lhs_unsized, rhs_unsized) = pub_key.split_at(16);
                                            let pub_key_lhs: [u8; 16] =
                                                lhs_unsized.try_into().unwrap();
                                            let pub_key_rhs: [u8; 16] =
                                                rhs_unsized.try_into().unwrap();

                                            let blocks = [
                                                pri_key_lhs,
                                                pri_key_rhs,
                                                pub_key_lhs,
                                                pub_key_rhs,
                                            ];

                                            let _ = mfrc.handle_write(
                                                &uid,
                                                input_pin_hash_lhs,
                                                input_pin_hash_rhs,
                                                blocks,
                                            );
                                        }
                                        // '#' -> read first sector -> check hash vs. given input
                                        // -> if match: success, todo: read second sector
                                        11u8 => {
                                            info!("rfid: # read");
                                            // closure to ensure crypto is stopped and card is halted even if read/write errors
                                            let sectors_res = mfrc.handle_read(
                                                &uid,
                                                input_pin_hash_lhs,
                                                input_pin_hash_rhs,
                                            );
                                            match sectors_res {
                                                Ok(sectors) => {
                                                    for sector in sectors.iter() {
                                                        info!("rfid: read sectors: {:?}", sector);
                                                    }
                                                    let x_pri_key =
                                                        [sectors[0][0], sectors[0][1]].concat();
                                                    let _pri_key: [u8; 32] = CryptoEsp32::aes_ctr(
                                                        &mut aes, &data_key, &[0u8; 16], &x_pri_key,
                                                    )
                                                    .await
                                                    .unwrap()
                                                    .try_into()
                                                    .unwrap();
                                                    let _pub_key: [u8; 32] =
                                                        [sectors[1][0], sectors[1][1]]
                                                            .concat()
                                                            .try_into()
                                                            .unwrap();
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
                                    keypad_input = [0u8; 6];
                                    keypad_input_idx = 0;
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
