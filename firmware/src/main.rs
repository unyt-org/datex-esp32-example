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
    // mfrc522 register addresses
    pub const COMMAND: u8 = 0x01; // cmd execution
    pub const COM_IRQ: u8 = 0x04; // communication interrupt flags
    pub const ERROR: u8 = 0x06; // error flags
    pub const FIFO_DATA: u8 = 0x09; // FIFO data i/o
    pub const FIFO_LEVEL: u8 = 0x0A; // FIFO occupancy and flush
    pub const BIT_FRAMING: u8 = 0x0D; // bit framing and start send
    pub const TX_CONTROL: u8 = 0x14; // antenna driver enable
    pub const VERSION: u8 = 0x37; // chip version info

    // PCD (proximity coupling device) cmds
    pub const PCD_IDLE: u8 = 0x00; // stop command execution
    pub const PCD_TRANSCEIVE: u8 = 0x0C; // transmit and receive

    // PICC (proximity integrade circuit card) cmds
    pub const PICC_REQA: u8 = 0x26; // request idle cards
    pub const PICC_ANTICOLL_CL1: u8 = 0x93; // cascade level 1 anticollision

    // timer config
    pub const T_MODE: u8 = 0x2A;
    pub const T_PRESCALER: u8 = 0x2B;
    pub const T_RELOAD_H: u8 = 0x2C;
    pub const T_RELOAD_L: u8 = 0x2D;

    // crc preset and ask modulation
    pub const MODE: u8 = 0x11;
    pub const TX_ASK: u8 = 0x15;
}

struct Mfrc522;
impl Mfrc522 {
    /// read and write
    /// mfrc522 spi addressing scheme
    /// bit 7:    read/write indicator
    /// bit 6..1: register address
    /// bit 0:    reservd, always zero
    /// note: keep cs asserted throughout the two-byte transfer
    fn read_reg(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>, reg: u8) -> u8 {
        // frame containing address and dummy
        let mut frame = [0x80 | ((reg << 1) & 0x7E), (0x00)];

        cs.set_low();
        spi.transfer(&mut frame).unwrap();
        cs.set_high();

        frame[1]
    }

    /// see read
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
        // soft reset: 0x0F
        Self::write_reg(spi, cs, regs::COMMAND, 0x0F);

        // timer config
        // 0x8D automatic timer start on transmission and configs prescaler
        Self::write_reg(spi, cs, regs::T_MODE, 0x8D);
        Self::write_reg(spi, cs, regs::T_PRESCALER, 0x3E); // std config
        // H/L = 30/0 ~> timer reload value of 7680? (default)
        Self::write_reg(spi, cs, regs::T_RELOAD_H, 30);
        Self::write_reg(spi, cs, regs::T_RELOAD_L, 0);

        // crc preset (default)
        Self::write_reg(spi, cs, regs::MODE, 0x3D);
        // ask modulation (0x40 force 100% ASK)
        Self::write_reg(spi, cs, regs::TX_ASK, 0x40);

        // enable antenna (bits 0 and 1 control antenna drivers)
        let tx_control = Self::read_reg(spi, cs, regs::TX_CONTROL);
        if tx_control & 0x03 != 0x03 {
            Self::set_bits(spi, cs, regs::TX_CONTROL, 0x03);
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

        // load fifo and config last ransmitted bits
        for byte in data {
            Self::write_reg(spi, cs, regs::FIFO_DATA, *byte);
        }
        Self::write_reg(spi, cs, regs::BIT_FRAMING, tx_last_bits);

        // start transceive
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_TRANSCEIVE);
        Self::set_bits(spi, cs, regs::BIT_FRAMING, 0x80); // bit 7: StartSend

        // wait for completion with timeout
        // closure to ensure transceive operation is always properly stopped
        let result = (|| {
            for _ in 0..10_000 {
                let irq = Self::read_reg(spi, cs, regs::COM_IRQ);

                // bit 5: RxIRq or bit 4: IdleIRq
                if irq & 0x30 != 0 {
                    let error = Self::read_reg(spi, cs, regs::ERROR);

                    // error mask: 0x1B (conventional?)
                    // covers:
                    // - buffer overflow
                    // - collision
                    // - protocol error
                    // - parity error
                    // lacks:
                    // - CRC error
                    if error & 0x1B != 0 {
                        return Err("mfrc522 protocol error");
                    }
                    return Ok(());
                }

                // distinct hardware and software timeout errors
                // TimerIrq - timer expired
                if irq & 0x01 != 0 {
                    return Err("mfrc522 hardware timeout");
                }
            }
            Err("mfrc522 software timeout")
        })();

        // stop sending then call result closure
        Self::clear_bits(spi, cs, regs::BIT_FRAMING, 0x80);
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_IDLE);
        result?;

        // fifo level register gives num of bytes available
        let count = Self::read_reg(spi, cs, regs::FIFO_LEVEL) as usize;
        if count > response.len() {
            return Err("response buffer too small");
        }

        // fifo data register read advances fifo read pointer
        for byte in response.iter_mut().take(count) {
            *byte = Self::read_reg(spi, cs, regs::FIFO_DATA);
        }
        Ok(count)
    }

    fn read_uid(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>) -> Result<[u8; 4], &'static str> {
        // wake up cards in the field
        let mut atqa = [0u8; 2];
        let count = Self::transceive(spi, cs, &[regs::PICC_REQA], 7, &mut atqa)?;
        if count != 2 {
            return Err("invalid atqa response");
        }

        // anticollision, cascade lvl 1
        let mut response = [0u8; 5];
        // 0x20 specs Number of Valid bits (NVB)= 2bytes (cmd with NVB)
        let count = Self::transceive(spi, cs, &[regs::PICC_ANTICOLL_CL1, 0x20], 0, &mut response)?;
        if count != 5 {
            return Err("Invalid UID reponse");
        }

        // verify BCC, defined by XORing four preceding bytes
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
    let _rfid_rst = Output::new(ctx.peripherals.GPIO18, Level::High, OutputConfig::default()); // D9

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
