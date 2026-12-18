#![no_std]
use core::result::Result;
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::i2c::master::{Config, I2c};
use esp_hal::DriverMode;
use log::info;

const INA219_ADDR: u8 = 0x40; // default

const REG_CONFIG: u8 = 0x00;
const REG_SHUNT_VOLT: u8 = 0x01;
const REG_BUS_VOLT: u8 = 0x02;
const REG_CURRENT: u8 = 0x04;
const REG_CALIBRATION: u8 = 0x05;

pub const CALIBRATION_VAL: u16 = 40960;
const CURRENT_LSB_A: f32 = 0.00001;
const BUS_VOLT_LSB_V: f32 = 0.004;
const SHUNT_VOLT_LSB_V: f32 = 0.00001; // 10 µV

/// measurement snapshot from the INA219.
pub struct Measurements {
    bus_voltage_v: f32,
    shunt_voltage_v: f32,
    current_a: f32,
    resistance_ohm: f32,
}

impl Measurements {
    pub fn log(&self) {
        info!("INA bus voltage:   {:?} V", self.bus_voltage_v);
        info!("INA shunt voltage: {:?} V", self.shunt_voltage_v);
        info!("INA current:       {:?} A", self.current_a);
        info!("INA resistance:    {:?} Ohm", self.resistance_ohm);
    }
}

/// thin driver for INA219
pub struct Ina219<'a, Dm: DriverMode> {
    i2c: I2c<'a, Dm>,
    addr: u8,
}

impl<'a, Dm: DriverMode> Ina219<'a, Dm> {
    pub fn new(i2c: I2c<'a, Dm>) -> Self {
        Self {
            i2c,
            addr: INA219_ADDR,
        }
    }

    fn write_register(&mut self, register: u8, value: u16) {
        self.i2c
            .write(self.addr, &[register, (value >> 8) as u8, value as u8])
            .unwrap();
    }

    fn read_register(&mut self, register: u8) -> u16 {
        let mut buf = [0u8; 2];
        self.i2c
            .write_read(self.addr, &[register], &mut buf)
            .unwrap();
        u16::from_be_bytes(buf)
    }

    /// reads the config register and returns it, or an error if the bus is silent.
    pub fn read_config(&mut self) -> Result<u16, esp_hal::i2c::master::Error> {
        let mut buf = [0u8; 2];
        self.i2c.write_read(self.addr, &[REG_CONFIG], &mut buf)?;
        Ok(u16::from_be_bytes(buf))
    }

    /// writes the calibration register. Call once after power-up.
    pub fn calibrate(&mut self, calibration: u16) {
        self.write_register(REG_CALIBRATION, calibration);
    }

    /// reads all measurement registers and converts them to SI units.
    pub fn read_measurements(&mut self) -> Measurements {
        let bus_raw = self.read_register(REG_BUS_VOLT);
        let shunt_raw = self.read_register(REG_SHUNT_VOLT);
        let current_raw = self.read_register(REG_CURRENT);

        let bus_voltage_v = ((bus_raw >> 3) as f32) * BUS_VOLT_LSB_V;
        let shunt_voltage_v = (shunt_raw as i16) as f32 * SHUNT_VOLT_LSB_V;
        let current_a = (current_raw as i16) as f32 * CURRENT_LSB_A;
        let resistance_ohm = bus_voltage_v / current_a;

        Measurements {
            bus_voltage_v,
            shunt_voltage_v,
            current_a,
            resistance_ohm,
        }
    }
}
