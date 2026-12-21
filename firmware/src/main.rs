#![feature(yield_expr)]
#![feature(gen_blocks)]
#![no_std]
#![no_main]
extern crate alloc;

use core::time::Duration;
use datex_embedded::core::task::sleep;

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
use mfrc522::{Mfrc522, regs};

const TEST_BLOCK: u8 = 1;
const DEFAULT_KEY: [u8; 6] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];

const TEST_DATA: [u8; 16] = [
    0x01, 0x03, 0x05, 0x07, 0x11, 0x13, 0x17, 0x19, 0x01, 0x03, 0x05, 0x07, 0x11, 0x13, 0x17, 0x19,
];

#[datex_embedded::main("../config.dx")]
async fn main(runtime: Runtime, ctx: Esp32Context) {
    info!("Endpoint: {:?}", runtime.endpoint());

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
    let mut spi = Spi::new(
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
    let mut rfid_cs = Output::new(ctx.peripherals.GPIO21, Level::High, OutputConfig::default()); // D10
    let _rfid_rst = Output::new(ctx.peripherals.GPIO18, Level::High, OutputConfig::default()); // D9

    let version = Mfrc522::read_reg(&mut spi, &mut rfid_cs, regs::VERSION);
    info!("mfrc522 version: {:#04x}", version); // expecting 0x92
    Mfrc522::init(&mut spi, &mut rfid_cs);

    loop {
        sleep(Duration::from_secs(5)).await;
        led.set_high();

        match Mfrc522::read_uid(&mut spi, &mut rfid_cs) {
            Ok(uid) => {
                info!(
                    "rfid uid: {:02X}:{:02X}:{:02X}:{:02X}",
                    uid[0], uid[1], uid[2], uid[3],
                );

                match Mfrc522::select_card(&mut spi, &mut rfid_cs, uid) {
                    Ok(sak) => {
                        info!("rfid sak: {:#04x}", sak);
                        if sak & 0x04 != 0 {
                            info!("rfid: further cascade level required");
                        } else {
                            info!("rfid: card selected succesfully");

                            let result: core::result::Result<(), &'static str> = (|| {
                                Mfrc522::authenticate(
                                    &mut spi,
                                    &mut rfid_cs,
                                    TEST_BLOCK,
                                    &DEFAULT_KEY,
                                    &uid,
                                )?;
                                info!("rfid: authentication successful");
                                let original =
                                    Mfrc522::read_block(&mut spi, &mut rfid_cs, TEST_BLOCK)?;
                                info!("rfid: original block: {:04X?}", original);

                                // write test data
                                Mfrc522::write_block(
                                    &mut spi,
                                    &mut rfid_cs,
                                    TEST_BLOCK,
                                    &TEST_DATA,
                                );
                                info!("rfid: Write successful");
                                let actual =
                                    Mfrc522::read_block(&mut spi, &mut rfid_cs, TEST_BLOCK)?;
                                info!("rfid: readback block: {:04X?}", actual);
                                if actual == TEST_DATA {
                                    info!("rfid: write verifed");
                                } else {
                                    info!("rfid: write failed - readback mismatch");
                                }
                                Ok(())
                            })(
                            );

                            Mfrc522::stop_crypto(&mut spi, &mut rfid_cs);
                            if let Err(err) = result {
                                info!("rfid: opration failed: {:?}", err);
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
