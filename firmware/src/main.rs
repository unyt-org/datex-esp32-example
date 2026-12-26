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
use keypad::{KeyEvent, Keypad, MultiTapInput};
use mfrc522::{Mfrc522, regs};

use datex_facades::crypto::Crypto;
use datex_impls_esp32::crypto::CryptoEsp32;

use esp_hal::aes::Aes;
use esp_hal::gpio::DriveMode;
use esp_hal::gpio::{Input, InputConfig, Pull};

#[cfg(feature = "debug")]
use hex_literal::hex;

#[cfg(feature = "debug")]
async fn test_crypto<'a>(mut aes: &'a mut Aes<'_>) {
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

enum InputCmd {
    Read,
    Write,
}

const GIVEN_INPUT_MAX_LEN: usize = 13;
struct GivenInput {
    pub given: bool,
    pub buff: [char; GIVEN_INPUT_MAX_LEN],
}

impl Default for GivenInput {
    fn default() -> Self {
        GivenInput {
            given: false,
            buff: ['\0'; GIVEN_INPUT_MAX_LEN],
        }
    }
}

#[datex_embedded::main("../config.dx")]
async fn main(runtime: Runtime, ctx: Esp32Context) {
    info!("Endpoint: {:?}", runtime.endpoint());

    let mut aes = Aes::new(ctx.peripherals.AES);
    #[cfg(feature = "debug")]
    test_crypto(&mut aes).await;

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
    let mut given_input = GivenInput::default();
    // set read as default
    let mut input_command_given: InputCmd = InputCmd::Read;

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
    let version = mfrc.read_reg(regs::VERSION).unwrap();
    info!("mfrc522 version: {:#04x}", version); // expecting 0x92
    mfrc.init().unwrap();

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

                                            // gen salt and derive data key
                                            let salt = <CryptoEsp32 as Crypto>::random_bytes(16);
                                            let ikm =
                                                <CryptoEsp32 as Crypto>::hash_sha256(&input_pin)
                                                    .await
                                                    .unwrap();
                                            let data_key =
                                                <CryptoEsp32 as Crypto>::hkdf_sha256(&ikm, &salt)
                                                    .await
                                                    .unwrap();

                                            // gen sig keys -> split into blocks
                                            let (pub_key, pri_key) =
                                                <CryptoEsp32 as Crypto>::gen_ed25519()
                                                    .await
                                                    .unwrap();

                                            let nonce: [u8; 12] =
                                                <CryptoEsp32 as Crypto>::random_bytes(12)
                                                    .try_into()
                                                    .unwrap();
                                            let (enc_pri_key, enc_pri_key_tag) =
                                                CryptoEsp32::aes_gcm_enc(
                                                    &mut aes, &data_key, &nonce, &pub_key, &pri_key,
                                                )
                                                .await
                                                .unwrap();

                                            let (enc_pri_key_blocks, _) =
                                                enc_pri_key.as_chunks::<16>();
                                            let (pub_key_blocks, _) = pub_key.as_chunks::<16>();
                                            let sized_salt: [u8; 16] = salt.try_into().unwrap();

                                            let _ = mfrc.handle_write(
                                                &uid,
                                                pub_key_blocks,
                                                enc_pri_key_blocks,
                                                enc_pri_key_tag,
                                                sized_salt,
                                                nonce,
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
                                                    for block in auth_blocks.iter() {
                                                        info!("rfid: auth blocks: {:?}", block);
                                                    }

                                                    // reassemble info
                                                    let pub_key =
                                                        [auth_blocks[0], auth_blocks[1]].concat();
                                                    let enc_pri_key =
                                                        [auth_blocks[2], auth_blocks[3]].concat();
                                                    let tag = auth_blocks[4];
                                                    let salt = auth_blocks[5];
                                                    let nonce_block = auth_blocks[6];
                                                    let nonce: [u8; 12] =
                                                        nonce_block[..12].try_into().unwrap();
                                                    let _ = auth_blocks[7];

                                                    // derive key
                                                    let ikm = <CryptoEsp32 as Crypto>::hash_sha256(
                                                        &input_pin,
                                                    )
                                                    .await
                                                    .unwrap();
                                                    let data_key =
                                                        <CryptoEsp32 as Crypto>::hkdf_sha256(
                                                            &ikm, &salt,
                                                        )
                                                        .await
                                                        .unwrap();
                                                    let pri_key_dec_res = CryptoEsp32::aes_gcm_dec(
                                                        &mut aes,
                                                        &data_key,
                                                        &nonce,
                                                        &pub_key,
                                                        &enc_pri_key,
                                                        &tag,
                                                    )
                                                    .await;

                                                    match pri_key_dec_res {
                                                        Ok(pri_key) => {
                                                            info!("rfid: pri key retrieved.");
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
