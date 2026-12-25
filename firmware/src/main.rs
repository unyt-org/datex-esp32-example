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
use mfrc522::{Mfrc522, Mfrc522Error, regs};

use datex_facades::crypto::{Crypto, CryptoVault};
use datex_impls_esp32::crypto::CryptoEsp32;

use esp_hal::aes::Aes;
use esp_hal::gpio::DriveMode;
use esp_hal::gpio::{Input, InputConfig, Pull};

use core::array;

const KEYPAD_KEYS: [[u8; 3]; 4] = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [10, 0, 11]];

fn repeating_xor(data: &[u8; 32], key: &[u8; 5]) -> [u8; 32] {
    let mut result = [0u8; 32];
    for (i, byte) in data.iter().enumerate() {
        result[i] = byte ^ key[i % key.len()];
    }
    result
}

enum KeyEvent {
    Down(u8),
    Release { key: u8, duration: Duration },
}

#[derive(Default)]
struct KeyState {
    raw: bool,
    canditate: bool,
    stable: bool,
    samples: u8,
    pressed_when: Option<Duration>,
}

pub struct Keypad<'d> {
    rows: [Output<'d>; 4],
    cols: [Input<'d>; 3],

    keys: [[KeyState; 3]; 4],
}

const DEBOUNCE_SAMPLES: u8 = 3;

impl<'d> Keypad<'d> {
    fn new(rows: [Output<'d>; 4], cols: [Input<'d>; 3]) -> Self {
        Self {
            rows,
            cols,

            keys: array::from_fn(|_| array::from_fn(|_| KeyState::default())),
        }
    }

    async fn scan_matrix(&mut self) {
        for row in 0..4 {
            for pin in self.rows.iter_mut() {
                pin.set_high();
            }

            sleep(Duration::from_millis(2)).await;
            self.rows[row].set_low();
            sleep(Duration::from_millis(2)).await;

            for col in 0..3 {
                self.keys[row][col].raw = self.cols[col].is_low();
            }

            self.rows[row].set_high();
        }
    }

    fn update_after_scan<F>(&mut self, now: Duration, mut emit: F)
    where
        F: FnMut(KeyEvent),
    {
        for row in 0..4 {
            for col in 0..3 {
                let state = &mut self.keys[row][col];
                if state.raw != state.canditate {
                    state.canditate = state.raw;
                    state.samples = 1;
                } else {
                    state.samples = state.samples.saturating_add(1);
                }

                if state.samples < DEBOUNCE_SAMPLES || state.stable == state.canditate {
                    continue;
                }

                state.stable = state.canditate;

                let key = KEYPAD_KEYS[row][col];
                if state.stable {
                    state.pressed_when = Some(now);
                    emit(KeyEvent::Down(key))
                } else {
                    if let Some(pressed_when) = state.pressed_when.take() {
                        emit(KeyEvent::Release {
                            key,
                            duration: now.saturating_sub(pressed_when),
                        });
                    }
                }
            }
        }
    }
}

#[datex_embedded::main("../config.dx")]
async fn main(runtime: Runtime, ctx: Esp32Context) {
    info!("Endpoint: {:?}", runtime.endpoint());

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

    let mut aes = Aes::new(ctx.peripherals.AES);
    /*
    // crypto test...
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
    info!("Roundtripped matches plaintext but ciphertext does not");
    */

    // set up I2C for the INA219.
    let i2c = I2c::new(ctx.peripherals.I2C0, I2cConfig::default())
        .unwrap()
        .with_sda(ctx.peripherals.GPIO11) // A4
        .with_scl(ctx.peripherals.GPIO12); // A5
    let mut ina = Ina219::new(i2c);

    match ina.read_config() {
        Ok(config) => info!("INA219 config: {:#06x}", config), // expects 0x399f
        Err(err) => info!("INA219 communication failed: {:?}", err),
    }

    ina.calibrate(CALIBRATION_VAL);

    // ldr module
    let mut adc1_config = AdcConfig::new();
    // attenuation 11dB: 0mV ~ 3100mV
    let mut ldr_pin = adc1_config.enable_pin(ctx.peripherals.GPIO1, Attenuation::_11dB); // A0
    let mut adc1 = Adc::new(ctx.peripherals.ADC1, adc1_config);
    let mut light_raw: u16 = 0;

    // status led
    let mut led = Output::new(ctx.peripherals.GPIO5, Level::Low, OutputConfig::default()); // D2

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
                                    KeyEvent::Down(key) => {
                                        // info!("keypad: key down: {}", key);
                                    }
                                    KeyEvent::Release { key, duration } => {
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
                                                    let pri_key: [u8; 32] = CryptoEsp32::aes_ctr(
                                                        &mut aes, &data_key, &[0u8; 16], &x_pri_key,
                                                    )
                                                    .await
                                                    .unwrap()
                                                    .try_into()
                                                    .unwrap();
                                                    let pub_key: [u8; 32] =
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
