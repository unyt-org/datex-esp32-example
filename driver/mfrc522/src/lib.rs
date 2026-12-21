#![no_std]
use esp_hal::Blocking;
use esp_hal::gpio::Output;
use esp_hal::spi::master::Spi;

pub mod regs {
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
    // REQA (request a: ISO/IEC 14443 Type A?)
    // REQA is a 7-bit command, when transceiving set tx_last_bits to 7
    pub const PICC_REQA: u8 = 0x26; // request idle cards

    // cascade level 1 anticollision
    pub const PICC_ANTICOLL_CL1: u8 = 0x93;

    // timer config
    pub const T_MODE: u8 = 0x2A;
    pub const T_PRESCALER: u8 = 0x2B;
    pub const T_RELOAD_H: u8 = 0x2C;
    pub const T_RELOAD_L: u8 = 0x2D;

    // crc preset and ask (amplitude shift keying) modulation
    pub const MODE: u8 = 0x11;
    pub const TX_ASK: u8 = 0x15;

    pub const DIV_IRQ: u8 = 0x05; // CRC coprocessor interrupt
    pub const CRC_RESULT_H: u8 = 0x21;
    pub const CRC_RESULT_L: u8 = 0x22;
    pub const PCD_CALC_CRC: u8 = 0x03;

    pub const PCD_MF_AUTHENT: u8 = 0x0E;
    pub const PCD_MF_READ: u8 = 0x30;
    pub const PCD_MF_WRITE: u8 = 0xA0;
    pub const STATUS2: u8 = 0x08;
}

pub struct Mfrc522;
impl Mfrc522 {
    /// read and write
    /// mfrc522 spi addressing scheme
    /// bit 7:    read/write indicator
    /// bit 6..1: register address
    /// bit 0:    reservd, always zero
    /// note: keep cs asserted throughout the two-byte transfer
    pub fn read_reg(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>, reg: u8) -> u8 {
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

    pub fn init(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>) {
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
                // irq: interrupt request
                let irq = Self::read_reg(spi, cs, regs::COM_IRQ);

                // bit 5: RxIRq (receive operation completed)
                // or bit 4: IdleIRq (cmd execution finished)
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

    pub fn read_uid(
        spi: &mut Spi<'_, Blocking>,
        cs: &mut Output<'_>,
    ) -> Result<[u8; 4], &'static str> {
        // wake up cards in the field
        let mut atqa = [0u8; 2];
        let count = Self::transceive(spi, cs, &[regs::PICC_REQA], 7, &mut atqa)?;
        if count != 2 {
            return Err("invalid atqa response");
        }

        // anticollision, cascade lvl 1
        let mut response = [0u8; 5];
        // 0x20 specifies: Number of Valid bits (NVB) = 2bytes
        // 2bytes: cmd with NVB
        let count = Self::transceive(spi, cs, &[regs::PICC_ANTICOLL_CL1, 0x20], 0, &mut response)?;
        if count != 5 {
            return Err("Invalid UID reponse");
        }

        // verify BCC (block check character), defined by XORing four preceding bytes
        let bcc = response[0] ^ response[1] ^ response[2] ^ response[3];
        if bcc != response[4] {
            return Err("UID checksum mismatch");
        }

        Ok([response[0], response[1], response[2], response[3]])
    }

    pub fn calculate_crc(
        spi: &mut Spi<'_, Blocking>,
        cs: &mut Output<'_>,
        data: &[u8],
    ) -> Result<[u8; 2], &'static str> {
        // stop previous command and clear CRC interrupt flag
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_IDLE);
        Self::write_reg(spi, cs, regs::DIV_IRQ, 0x04);

        // flush and load data into fifo
        Self::write_reg(spi, cs, regs::FIFO_LEVEL, 0x80);
        for byte in data {
            Self::write_reg(spi, cs, regs::FIFO_DATA, *byte);
        }

        // start CRC calculation and wait for completion
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_CALC_CRC);
        let mut completed = false;
        for _ in 0..10_000 {
            let irq = Self::read_reg(spi, cs, regs::DIV_IRQ);
            if irq & 0x04 != 0 {
                completed = true;
                break;
            }
        }
        // stop CRC calc
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_IDLE);
        if !completed {
            return Err("CRC calculation timeout");
        }

        // low byte first CRC transmission
        let low = Self::read_reg(spi, cs, regs::CRC_RESULT_L);
        let high = Self::read_reg(spi, cs, regs::CRC_RESULT_H);
        Ok([low, high])
    }

    // returns SAK
    // if (sak & 0x04 != 0) => additional cascade lvl required
    pub fn select_card(
        spi: &mut Spi<'_, Blocking>,
        cs: &mut Output<'_>,
        uid: [u8; 4],
    ) -> Result<u8, &'static str> {
        // calc bcc
        let bcc = uid[0] ^ uid[1] ^ uid[2] ^ uid[3];
        let mut frame = [
            regs::PICC_ANTICOLL_CL1,
            0x70,
            uid[0],
            uid[1],
            uid[2],
            uid[3],
            bcc,
            0,
            0,
        ];
        // calc CRC_A over first seven bytes
        let crc = Self::calculate_crc(spi, cs, &frame[..7])?;
        frame[7] = crc[0];
        frame[8] = crc[1];
        // send SELECT and receive CRC_A + SAK
        let mut response = [0u8; 3];
        let count = Self::transceive(spi, cs, &frame, 0, &mut response)?;

        if count != 3 {
            return Err("invalid SAK response length");
        }

        let crc = Self::calculate_crc(spi, cs, &response[..1])?;
        if response[1] != crc[0] || response[2] != crc[1] {
            return Err("SAK CRC mispatch");
        }

        Ok(response[0])
    }

    pub fn authenticate(
        spi: &mut Spi<'_, Blocking>,
        cs: &mut Output<'_>,
        block: u8,
        key: &[u8; 6],
        uid: &[u8; 4],
    ) -> Result<(), &'static str> {
        // stop previous cmds and clear com irq flags, then flush fifo
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_IDLE);
        Self::write_reg(spi, cs, regs::COM_IRQ, 0x7F);
        Self::write_reg(spi, cs, regs::FIFO_LEVEL, 0x80);

        // build auth frame
        let mut frame = [0u8; 12];
        frame[0] = 0x60;
        frame[1] = block;
        frame[2..8].copy_from_slice(key);
        frame[8..12].copy_from_slice(uid);
        for byte in frame {
            Self::write_reg(spi, cs, regs::FIFO_DATA, byte);
        }

        // start authentiaction
        Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_MF_AUTHENT);
        let mut completed = false;
        for _ in 0..10_000 {
            let irq = Self::read_reg(spi, cs, regs::COM_IRQ);
            if irq & 0x10 != 0 {
                completed = true;
                break;
            }

            // TimerIrq - timer expired
            if irq & 0x01 != 0 {
                break;
            }
        }
        if !completed {
            Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_IDLE);
            return Err("authentication hardware timeout");
        }

        let error = Self::read_reg(spi, cs, regs::ERROR);
        if error & 0x13 != 0 {
            Self::write_reg(spi, cs, regs::COMMAND, regs::PCD_IDLE);
            return Err("authentication failed");
        }

        let status = Self::read_reg(spi, cs, regs::STATUS2);
        if status & 0x08 == 0 {
            // check crypto1 activation
            Self::write_reg(spi, cs, regs::STATUS2, regs::PCD_IDLE);
            return Err("authentication failed");
        }

        // successful authentication sets bit 3
        Ok(())
    }

    pub fn read_block(
        spi: &mut Spi<'_, Blocking>,
        cs: &mut Output<'_>,
        block: u8,
    ) -> Result<[u8; 16], &'static str> {
        let mut frame = [0x30, block, 0, 0];
        let crc = Self::calculate_crc(spi, cs, &frame[..2])?;
        frame[2] = crc[0];
        frame[3] = crc[1];
        let mut response = [0u8; 18];
        let count = Self::transceive(spi, cs, &frame, 0, &mut response)?;

        if count != 18 {
            return Err("invalid block response length");
        }

        // verify crc
        let crc = Self::calculate_crc(spi, cs, &response[..16])?;
        if response[16] != crc[0] || response[17] != crc[1] {
            return Err("block CRC mismatch");
        }
        let mut data = [0u8; 16];
        data.copy_from_slice(&response[..16]);

        Ok(data)
    }

    pub fn write_block(
        spi: &mut Spi<'_, Blocking>,
        cs: &mut Output<'_>,
        block: u8,
        data: &[u8; 16],
    ) -> Result<(), &'static str> {
        let mut frame = [0xA0, block, 0, 0];

        let crc = Self::calculate_crc(spi, cs, &frame[..2])?;
        frame[2] = crc[0];
        frame[3] = crc[1];
        let mut response = [0u8; 18];
        let count = Self::transceive(spi, cs, &frame, 0, &mut response)?;

        if count != 1 || response[0] & 0x0F != 0x0A {
            return Err("write command not acknowledged");
        }

        let mut frame = [0u8; 18];
        frame[..16].copy_from_slice(data);
        let crc = Self::calculate_crc(spi, cs, &frame[..16])?;
        frame[16] = crc[0];
        frame[17] = crc[1];

        let count = Self::transceive(spi, cs, &frame, 0, &mut response)?;
        if count != 1 || response[0] & 0x0F != 0x0A {
            return Err("write data not acknowledged");
        }

        Ok(())
    }

    pub fn stop_crypto(spi: &mut Spi<'_, Blocking>, cs: &mut Output<'_>) {
        Self::clear_bits(spi, cs, regs::STATUS2, 0x08);
    }
}
