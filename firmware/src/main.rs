#![feature(yield_expr)]
#![feature(gen_blocks)]
#![no_std]
#![no_main]
extern crate alloc;

use core::time::Duration;
use datex_embedded::core::task::sleep;

use esp_hal::Blocking;
use esp_hal::analog::adc::{Adc, AdcConfig, Attenuation};
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::spi::{
    Mode,
    master::{Config as SpiConfig, Spi},
};
use esp_hal::time::Rate;
use ina219::{CALIBRATION_VAL, Ina219};
use log::info;
use onewire::{Onewire, RomAddress};

mod regs {
    pub const COMMAND: u8 = 0x01;
    pub const COM_IRQ: u8 = 0x04;
    pub const ERROR: u8 = 0x06;
    pub const FIFO_DATA: u8 = 0x09;
    pub const FIFO_LEVEL: u8 = 0x0A;
    pub const BIT_FRAMING: u8 = 0x0D;
    pub const TX_CONTROL: u8 = 0x14;
    pub const VERSION: u8 = 0x37;

    pub const PCD_IDLE: u8 = 0x00;
    pub const PCD_TRANSCEIVE: u8 = 0x0C;

    pub const PICC_REQEA: u8 = 0x26;
    pub const PICC_ANTICOLL_CL1: u8 = 0x93;
}

struct Mfrc522;
impl Mfrc522 {
    fn read_reg(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>, reg: u8) -> u8 {
        let mut frame = [0x80 | ((reg << 1) & 0x7E), (0x00)];

        cs.set_low();
        spi.transfer(&mut frame).unwrap();
        cs.set_high();

        frame[1]
    }

    fn write_reg(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>, reg: u8, value: u8) {
        let mut frame = [(reg << 1) & 0x7E, value];

        cs.set_low();
        spi.transfer(&mut frame).unwrap();
        cs.set_high();
    }

    fn set_bits(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>, reg: u8, mask: u8) {
        let value = Self::read_reg(spi, cs, reg);
        Self::write_reg(spi, cs, reg, value | mask);
    }

    fn clear_bits(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>, reg: u8, mask: u8) {
        let value = Self::read_reg(spi, cs, reg);
        Self::write_reg(spi, cs, reg, value & !mask)
    }

    fn init(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>) {
        // soft reset
        Self::write_reg(spi, cs, regs::COMMAND, 0x0F);

        // timer config
        Self::write_reg(spi, cs, 0x2A, 0x8D);
        Self::write_reg(spi, cs, 0x2B, 0x3E);
        Self::write_reg(spi, cs, 0x2A, 30);
        Self::write_reg(spi, cs, 0x2A, 0);

        // crc preset
        Self::write_reg(spi, cs, 0x11, 0x3D);

        // ask modulation
        Self::write_reg(spi, cs, 0x15, 0x40);

        // enable antenna
        let tx_control = Self::read_reg(spi, cs, regs::TX_CONTROL);

        if tx_control & 0x03 != 0x03 {
            if tx_control & 0x03 != 0x03 {
                Self::set_bits(spi, cs, regs::TX_CONTROL, 0x03);
            }
        }
    }

    fn transceive(
        spi: &mut Spi<'_, Blocking>,
        cs: &mut Output<'_>,
        data: &[u8],
        tx_last_bits: u8,
        response: &mut [u8],
    ) -> Result<usize, &'static str> {
        // stop previous command
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_IDLE);

        // clear interrupt flags
        Self::write_reg(spi, cs, regs::COM_IRQ, 0x7F);

        // flush fifo
        Self::write_reg(spi, cs, regs::FIFO_LEVEL, 0x80);

        // load fifo
        for byte in data {
            Self::write_reg(spi, cs, regs::FIFO_DATA, *byte);
        }

        // config last ransmitted bits
        Self::write_reg(spi, cs, regs::BIT_FRAMING, tx_last_bits);

        // start transceive
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_TRANSCEIVE);
        Self::set_bits(spi, cs, regs::BIT_FRAMING, 0x80);

        // wait for completion with timeout
        let mut complete = false;
        for _ in 0..10_000 {
            let irq = Self::read_reg(spi, cs, regs::COM_IRQ);
            if irq & 0x30 != 0 {
                complete = true;
                break;
            }

            if irq & 0x02 != 0 {
                return Err("mfrc522 communication error");
            }
        }

        // stop sending
        Self::clear_bits(spi, cs, regs::BIT_FRAMING, 0x80);

        if !complete {
            return Err("mfrcs timeout");
        }

        let error = Self::read_reg(spi, cs, regs::ERROR);
        if error & 0x1B != 0 {
            return Err("mfrc522 protocol error");
        }
        let count = Self::read_reg(spi, cs, regs::FIFO_LEVEL) as usize;
        if count > response.len() {
            return Err("response buffer too small");
        }

        for byte in response.iter_mut().take(count) {
            *byte = Self::read_reg(spi, cs, regs::FIFO_DATA);
        }
        Ok(count)
    }

    fn read_uid(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>) -> Result<[u8; 4], &'static str> {
        // wake up cards in the field
        let mut atqa = [0u8; 2];

        let count = Self::transceive(spi, cs, &[regs::PICC_REQEA], 7, &mut atqa)?;

        if count != 2 {
            return Err("invalid atqa response");
        }

        // Anticollision, cascade lvl 1
        let mut response = [0u8; 5];

        let count = Self::transceive(spi, cs, &[regs::PICC_ANTICOLL_CL1, 0x20], 0, &mut response)?;

        if count != 5 {
            return Err("Invalid UID reponse");
        }

        // verify BCC
        let bcc = response[0] ^ response[1] ^ response[2] ^ response[3];

        if bcc != response[4] {
            return Err("UID checksum mismatch");
        }

        Ok([response[0], response[1], response[2], response[3]])
    }
}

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
    let mut rfid_rst = Output::new(ctx.peripherals.GPIO18, Level::High, OutputConfig::default()); // D9
    let mut mfrc_version: u8 = 0;

    /*
    let address = 0x80 | ((regs::VERSION << 1) & 0x7E);
    let mut frame = [address, 0x00];
    */
    let version = Mfrc522::read_reg(&mut spi, &mut rfid_cs, regs::VERSION);
    info!("mfrc522 version: {:#04x}", version);
    Mfrc522::init(&mut spi, &mut rfid_cs);

    loop {
        sleep(Duration::from_secs(5)).await;
        led.set_high();

        match Mfrc522::read_uid(&mut spi, &mut rfid_cs) {
            Ok(uid) => {
                info!(
                    "rfid uid: {:02X}:{:02X}:{:02X}:{:02X}",
                    uid[0], uid[1], uid[2], uid[3],
                )
            }
            Err(err) => {
                info!("rfid error: {:?}", err);
            }
        }

        /*
        // mfrc522
        // begin transaction
        rfid_cs.set_low();
        spi.transfer(&mut frame).unwrap();

        // end transaction
        rfid_cs.set_high();
        info!("MFRC522 Version: {:#4x}", frame[1]);
        // reset frame
        frame = [address, 0x00];
        */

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
