#![no_std]
use esp_hal::{
    delay::Delay,
    gpio::{Flex, Pin},
};
use log::info;

mod timing {
    // analyzer complains when using "µ" in upper-case names...
    pub const RESET_PULSE_US: u32 = 480;
    pub const AWAIT_PRESENCE_US: u32 = 70;
    pub const RESET_RECOVERY_US: u32 = 410;

    pub const WRITE_1_DLOW_US: u32 = 2;
    pub const WRITE_1_RECOVERY_US: u32 = 68;

    pub const WRITE_0_DLOW_US: u32 = 61;
    pub const WRITE_0_RECOVERY_US: u32 = 9;

    pub const READ_INITIALISATION_DLOW_US: u32 = 2;
    pub const READ_AWAIT_US: u32 = 10;
    pub const READ_RECOVERY_US: u32 = 58;
}

mod cmds {
    pub const ROM_SEARCH: u8 = 0xF0;
    pub const ROM_READ: u8 = 0x33;
    pub const ROM_MATCH: u8 = 0x55;
    pub const ROM_SKIP: u8 = 0xCC; // broadcast

    // maybe put this into mod ds18b20?
    pub const CONVERT_T: u8 = 0x44;
    pub const SCRATCHPAD_READ: u8 = 0xBE;
    pub const POWER_SUPPLY_READ: u8 = 0xB4;
}

mod ds18b20 {
    pub const FAMILIY_CODE: u8 = 0x28;
    pub const SCRATCHPAD_SIZE: usize = 9;

    pub const CONVERSION_TIME_12BITRES_MS: u32 = 750;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnewireError {
    CrcMismatch,
    NoPresence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomAddress(pub [u8; 8]);
impl RomAddress {
    pub fn family_code(&self) -> u8 {
        self.0[0]
    }

    pub fn is_ds18b20(&self) -> bool {
        self.family_code() == ds18b20::FAMILIY_CODE
    }
}

#[derive(Debug, Clone)]
pub struct RomSearch {
    pub address: [u8; 8], // previous address
    pub last_discrepancy: u8,
    pub last_device: bool,
}

impl RomSearch {
    pub const fn new() -> Self {
        Self {
            address: [0u8; 8],
            last_discrepancy: 0,
            last_device: false,
        }
    }
}

impl Default for RomSearch {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Onewire<'f> {
    pin: Flex<'f>,
    delay: Delay,
}

impl<'d> Onewire<'d> {
    pub fn new(pin: impl Pin + 'd) -> Self {
        let mut pin = Flex::new(pin);

        // config output to low
        // release bus by disabling the output driver
        pin.set_low();
        pin.set_input_enable(true);
        pin.set_output_enable(false);

        info!("Onewire bus initialised");

        Self {
            pin,
            delay: Delay::new(),
        }
    }

    #[inline]
    fn drive_low(&mut self) {
        self.pin.set_low();
        self.pin.set_output_enable(true);
    }

    #[inline]
    fn release(&mut self) {
        self.pin.set_output_enable(false);
    }

    #[inline]
    fn read_level(&self) -> bool {
        self.pin.is_high()
    }

    fn reset(&mut self) -> Result<(), OnewireError> {
        // reset pulse at least 480µs
        self.drive_low();
        self.delay.delay_micros(timing::RESET_PULSE_US);

        // release and wait for presence response
        self.release();
        self.delay.delay_micros(timing::AWAIT_PRESENCE_US);

        let presence = !self.read_level();

        self.delay.delay_micros(timing::RESET_RECOVERY_US);

        if presence {
            // info!("Onewire device detected");
            Ok(())
        } else {
            info!("No Onewire device detected");
            Err(OnewireError::NoPresence)
        }
    }

    fn write_bit(&mut self, bit: bool) {
        self.drive_low();

        if bit {
            // write 1: short low pulse
            self.delay.delay_micros(timing::WRITE_1_DLOW_US);
            self.release();
            self.delay.delay_micros(timing::WRITE_1_RECOVERY_US);
        } else {
            // write 0: long low pulse
            self.delay.delay_micros(timing::WRITE_0_DLOW_US);
            self.release();
            self.delay.delay_micros(timing::WRITE_0_RECOVERY_US);
        }
    }

    fn read_bit(&mut self) -> bool {
        // init read slot
        self.drive_low();
        self.delay.delay_micros(timing::READ_INITIALISATION_DLOW_US);

        self.release();
        self.delay.delay_micros(timing::READ_AWAIT_US);

        let bit = self.read_level();

        // coplete the time slot
        self.delay.delay_micros(timing::READ_RECOVERY_US);

        bit
    }

    fn write_byte(&mut self, byte: u8) {
        for bit in 0..8 {
            self.write_bit((byte & (1 << bit)) != 0);
        }
    }

    fn read_byte(&mut self) -> u8 {
        let mut byte = 0u8;

        for bit in 0..8 {
            if self.read_bit() {
                byte |= 1 << bit;
            }
        }

        byte
    }

    fn crc8(data: &[u8]) -> u8 {
        // CRC-8 Dallas/Maxim polynomial
        // x^8 + x^5 + x^4 + 1
        // normal 0x31 (reversed 0x8C)
        let mut crc = 0u8;

        for &byte in data {
            let mut current = byte;

            for _ in 0..8 {
                let mix = (crc ^ current) & 0x01;
                crc >>= 1;

                if mix != 0 {
                    crc ^= 0x8C;
                }

                current >>= 1;
            }
        }

        crc
    }

    // reads scratchpad (multi device bus)
    fn read_scratchpad(
        &mut self,
        address: RomAddress,
    ) -> Result<[u8; ds18b20::SCRATCHPAD_SIZE], OnewireError> {
        // byte: meaning
        // 0..1: temperature (LSB, MSB)
        // 2:    TH alarm
        // 3:    TL alarm
        // 4:    Configuration
        // 5..7: Reserved
        // 8:    CRC
        self.reset()?;
        self.write_byte(cmds::ROM_MATCH);
        for byte in address.0 {
            self.write_byte(byte);
        }

        self.write_byte(cmds::SCRATCHPAD_READ);
        let mut scratchpad = [0u8; ds18b20::SCRATCHPAD_SIZE];
        for byte in scratchpad.iter_mut() {
            *byte = self.read_byte();
        }

        // check crc
        let expected_crc = Self::crc8(&scratchpad[..8]);
        let received_crc = scratchpad[8];

        if expected_crc != received_crc {
            return Err(OnewireError::CrcMismatch);
        }

        Ok(scratchpad)
    }

    fn decode_temperature(scratchpad: &[u8; ds18b20::SCRATCHPAD_SIZE]) -> f32 {
        let raw = i16::from_le_bytes([scratchpad[0], scratchpad[1]]);

        raw as f32 / 16.0
    }

    pub fn read_temperatures<const N: usize>(
        &mut self,
        addresses: &[RomAddress; N],
    ) -> Result<[f32; N], OnewireError> {
        self.reset()?;
        // broadcast
        self.write_byte(cmds::ROM_SKIP);
        // convert temperature
        self.write_byte(cmds::CONVERT_T);

        self.delay
            .delay_millis(ds18b20::CONVERSION_TIME_12BITRES_MS);

        let mut temperatures = [0.0; N];
        for (index, address) in addresses.iter().enumerate() {
            let scratchpad = self.read_scratchpad(*address)?;
            temperatures[index] = Self::decode_temperature(&scratchpad);
        }
        Ok(temperatures)
    }

    // for debugging, assumes a single device
    // usage:
    // match onewire.is_exerternally_powered() {
    //     Ok(true) => info!("External power"),
    //     Ok(false) => info!("Parasite power"),
    //     Err(err) => info!("Power mode detection failed"),
    // }
    pub fn is_exerternally_powered(&mut self) -> Result<bool, OnewireError> {
        self.reset()?;

        // broadcast
        self.write_byte(cmds::ROM_SKIP);

        self.write_byte(cmds::POWER_SUPPLY_READ);
        Ok(self.read_bit())
    }

    // for debugging, assumes single device
    pub fn read_rom(&mut self) -> Result<RomAddress, OnewireError> {
        self.reset()?;
        self.write_byte(cmds::ROM_READ);

        let mut address = [0u8; 8];
        for byte in address.iter_mut() {
            *byte = self.read_byte();
        }
        let expected = Self::crc8(&address[..7]);
        let received = address[7];

        if expected != received {
            return Err(OnewireError::CrcMismatch);
        }
        Ok(RomAddress(address))
    }

    fn search_next_addr(
        &mut self,
        search: &mut RomSearch,
    ) -> Result<Option<RomAddress>, OnewireError> {
        if search.last_device {
            return Ok(None);
        }

        // start a new search
        match self.reset() {
            Ok(()) => {}
            Err(OnewireError::NoPresence) => {
                search.last_device = true;
                return Ok(None);
            }
            Err(err) => return Err(err),
        }

        self.write_byte(cmds::ROM_SEARCH); // search rom

        let mut address = search.address;
        let mut last_zero = 0u8;

        for bit_number in 1..=64 {
            let id_bit = self.read_bit();
            let complement_bit = self.read_bit();

            // no devices
            if id_bit && complement_bit {
                search.last_device = true;
                return Ok(None);
            }

            let direction;

            if id_bit != complement_bit {
                // no discrepancy, all agreed
                direction = id_bit;
            } else {
                // discrepency, pick wich branch to follow
                if bit_number < search.last_discrepancy {
                    let byte_index = ((bit_number - 1) / 8) as usize;
                    let bit_index = (bit_number - 1) % 8;

                    direction = (address[byte_index] & (1 << bit_index)) != 0;
                } else {
                    direction = bit_number == search.last_discrepancy;
                }

                // remember latest zero branch for next search
                if !direction {
                    last_zero = bit_number;
                }
            }

            // recording of selected bit
            let byte_index = ((bit_number - 1) / 8) as usize;
            let bit_index = (bit_number - 1) % 8;
            let mask = 1u8 << bit_index;

            if direction {
                address[byte_index] |= mask;
            } else {
                address[byte_index] &= !mask;
            }

            // tell devices which branch to follow
            self.write_bit(direction);
        }

        // validate via crc
        let expected_crc = Self::crc8(&address[..7]);
        let received_crc = address[7];

        if expected_crc != received_crc {
            return Err(OnewireError::CrcMismatch);
        }

        // update search state
        search.address = address;
        search.last_discrepancy = last_zero;
        search.last_device = last_zero == 0;

        Ok(Some(RomAddress(address)))
    }

    pub fn search_addresses<const N: usize>(&mut self) -> Result<[RomAddress; N], OnewireError> {
        // device discovery (multi device onewire bus)
        let mut temp_sensors = [RomAddress([0u8; 8]); N];

        let mut rom_search = RomSearch::new();
        let mut idx = 0usize;
        // FIXME: check out of bounds
        while let Some(address) = self.search_next_addr(&mut rom_search)? {
            info!("Device found at: {:?}", address);
            if address.is_ds18b20() {
                info!("Found ds18b20");
            }
            temp_sensors[idx] = address;
            idx += 1;
        }
        Ok(temp_sensors)
    }
}
