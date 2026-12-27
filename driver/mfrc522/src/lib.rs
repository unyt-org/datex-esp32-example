#![no_std]
use esp_hal::DriverMode;
use esp_hal::gpio::Output;
use esp_hal::spi::master::Spi;

use crate::values::MF_BLOCK_SIZE;

const DEFAULT_KEY: [u8; 6] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
// self522 register addresses
pub mod regs {
    pub const COMMAND: u8 = 0x01; // cmd execution
    pub const COM_IRQ: u8 = 0x04; // communication interrupt flags
    pub const DIV_IRQ: u8 = 0x05; // CRC coprocessor interrupt
    pub const ERROR: u8 = 0x06; // error flags
    pub const STATUS2: u8 = 0x08; // crypto
    pub const FIFO_DATA: u8 = 0x09; // FIFO data i/o
    pub const FIFO_LEVEL: u8 = 0x0A; // FIFO occupancy and flush
    pub const BIT_FRAMING: u8 = 0x0D; // bit framing and start send

    // timer config
    pub const T_MODE: u8 = 0x2A;
    pub const T_PRESCALER: u8 = 0x2B;
    pub const T_RELOAD_H: u8 = 0x2C;
    pub const T_RELOAD_L: u8 = 0x2D;

    // crc preset and ask (amplitude shift keying) modulation
    pub const MODE: u8 = 0x11;
    pub const TX_CONTROL: u8 = 0x14; // antenna driver enable
    pub const TX_ASK: u8 = 0x15;

    pub const CRC_RESULT_H: u8 = 0x21;
    pub const CRC_RESULT_L: u8 = 0x22;
    pub const VERSION: u8 = 0x37; // chip version info
}

pub mod cmds {
    // PCD: Proximity Coupling Device
    pub const PCD_IDLE: u8 = 0x00; // stop command execution
    pub const PCD_CALC_CRC: u8 = 0x03;
    pub const PCD_TRANSCEIVE: u8 = 0x0C; // transmit and receive
    pub const PCD_MF_AUTHENT: u8 = 0x0E;
    pub const PCD_SOFT_RESET: u8 = 0x0F;

    // PICC: Proximity Integrated Circuit Card
    // REQA: "request a": ISO/IEC 14443 Type A ...?
    // REQA is a 7-bit command, when transceiving set tx_last_bits to 7
    pub const PICC_REQA: u8 = 0x26; // request idle cards
    pub const PICC_WUPA: u8 = 0x52; // request cards in halt and idle states
    pub const PICC_ANTICOLL_CL1: u8 = 0x93; // cascade level 1 anticollision
    pub const PICC_HALT: u8 = 0x50;

    // MF: MIFARE Classic 1k
    pub const PICC_MF_READ: u8 = 0x30;
    pub const PICC_MF_WRITE: u8 = 0xA0;

    // MIFARE authentication modes
    pub const PICC_MF_AUTH_KEY_A: u8 = 0x60;
    pub const PICC_MF_AUTH_KEY_B: u8 = 0x61;
}

pub mod bits {
    // COM_IRQ
    pub const IRQ_TX: u8 = 1 << 6;
    pub const IRQ_RX: u8 = 1 << 5;
    pub const IRQ_IDLE: u8 = 1 << 4;
    pub const IRQ_ERROR: u8 = 1 << 1;
    pub const IRQ_TIMER: u8 = 1;

    // DIV_IRQ
    pub const IRQ_CRC: u8 = 1 << 2;

    // ERROR
    pub const ERR_BUFFER_OVERFLOW: u8 = 1 << 4;
    pub const ERR_COLLISION: u8 = 1 << 3;
    pub const ERR_CRC: u8 = 1 << 2;
    pub const ERR_PARITY: u8 = 1 << 1;
    pub const ERR_PROTOCOL: u8 = 1;

    pub const ERR_TRANSCEIVE_MASK: u8 =
        ERR_BUFFER_OVERFLOW | ERR_COLLISION | ERR_PARITY | ERR_PROTOCOL;
    pub const ERR_AUTH_MASK: u8 = ERR_BUFFER_OVERFLOW | ERR_PARITY | ERR_PROTOCOL;

    // BIT_FRAMING
    pub const START_SEND: u8 = 1 << 7;

    // TX_CONTROL
    pub const TX_ANTENNA_ENABLE: u8 = 0x03;

    // STATUS2
    pub const CRYPTO1_ON: u8 = 1 << 3;

    // SAK
    pub const SAK_CASCADE: u8 = 1 << 2;

    // MIFARE response acknowledgement
    pub const MF_ACK: u8 = 0x0A;
    pub const MF_ACK_MASK: u8 = 0x0F;
}

pub mod values {
    pub const TIMER_MODE: u8 = 0x8D;
    pub const TIMER_PRESCALER: u8 = 0x3E;
    pub const TIMER_RELOAD_H: u8 = 30;
    pub const TIMER_RELOAD_L: u8 = 0;

    pub const CRC_PRESET: u8 = 0x3D;
    pub const ASK_MODULATION: u8 = 0x40; // (0x40 force 100% ASK)

    // reg ops
    pub const IRQ_CLEAR_MASK: u8 = 0x7F;
    pub const FIFO_FLUSH: u8 = 0x80;

    // picc framing
    pub const NVB_ANTICOLL: u8 = 0x20;
    pub const NVB_SELECT: u8 = 0x70;

    // CRC and frame sizes
    pub const CRC_SIZE: usize = 2;
    pub const UID_SIZE: usize = 4;
    pub const BCC_SIZE: usize = 1;
    pub const UID_CL1_RESPONSE_SIZE: usize = UID_SIZE + BCC_SIZE;

    pub const ATQA_SIZE: usize = 2;
    pub const SAK_RESPONSE_SIZE: usize = 1 + CRC_SIZE;

    // MIFARE classic 1k
    pub const MF_KEY_SIZE: usize = 6;
    pub const MF_BLOCK_SIZE: usize = 16;
    pub const MF_AUTH_FRAME_SIZE: usize = 2 + MF_KEY_SIZE + UID_SIZE;
    pub const MF_READWRITE_RESPONSE_SIZE: usize = MF_BLOCK_SIZE + CRC_SIZE;
    pub const MF_WRITE_FRAME_SIZE: usize = MF_BLOCK_SIZE + CRC_SIZE;

    pub const FIFO_CAPACITY: usize = 64;
}

const POLL_LIMIT: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mfrc522Error {
    HardwareCommunicationTimeout,
    SoftwareCommunicationTimeoutAuth,
    SoftwareCommunicationTimeoutTransceive,
    CrcTimeout,
    ProtocolError,
    AuthenticationFailed,
    AuthenticationHardwareTimeout,
    InvalidResponseLength,
    UidChecksumMismatch,
    CrcMismatch,
    ResponseBufferTooSmall,
    WritecommandNotAcknowledged,
    WriteDataNotAcknowledged,
    Ops,
    WriteReadbackMismatch,
    PinDeniedAccessDeclined,
    ReadRegisterError,
    WriteRegisterError,
}

pub struct Mfrc522<'a, Dm: DriverMode> {
    spi: Spi<'a, Dm>,
    cs: Output<'a>,
    rst: Output<'a>,
}
impl<'a, Dm: DriverMode> Mfrc522<'a, Dm> {
    pub fn new(spi: Spi<'a, Dm>, cs: Output<'a>, rst: Output<'a>) -> Self {
        Self { spi, cs, rst }
    }
    /// read and write
    /// self522 spi addressing scheme
    /// bit 7:    read/write indicator
    /// bit 6..1: register address
    /// bit 0:    reservd, always zero
    /// note: keep cs asserted throughout the two-byte transfer
    pub fn read_reg(&mut self, reg: u8) -> Result<u8, Mfrc522Error> {
        // frame containing address and dummy
        let mut frame = [0x80 | ((reg << 1) & 0x7E), (0x00)];

        self.cs.set_low();
        self.spi
            .transfer(&mut frame)
            .map_err(|_| Mfrc522Error::ReadRegisterError)?;
        self.cs.set_high();

        Ok(frame[1])
    }

    /// see read
    fn write_reg(&mut self, reg: u8, value: u8) -> Result<(), Mfrc522Error> {
        let mut frame = [(reg << 1) & 0x7E, value];

        self.cs.set_low();
        self.spi
            .transfer(&mut frame)
            .map_err(|_| Mfrc522Error::WriteRegisterError)?;
        self.cs.set_high();
        Ok(())
    }

    fn set_bits(&mut self, reg: u8, mask: u8) -> Result<(), Mfrc522Error> {
        let value = self.read_reg(reg)?;
        self.write_reg(reg, value | mask)?;
        Ok(())
    }

    fn clear_bits(&mut self, reg: u8, mask: u8) -> Result<(), Mfrc522Error> {
        let value = self.read_reg(reg)?;
        self.write_reg(reg, value & !mask)?;
        Ok(())
    }

    fn init(&mut self) -> Result<(), Mfrc522Error> {
        // soft reset: 0x0F
        self.write_reg(regs::COMMAND, cmds::PCD_SOFT_RESET)?;

        // timer config
        // 0x8D automatic timer start on transmission and configs prescaler
        self.write_reg(regs::T_MODE, values::TIMER_MODE)?;
        self.write_reg(regs::T_PRESCALER, values::TIMER_PRESCALER)?; // std config
        // H/L = 30/0 ~> timer reload value of 7680? (default)
        self.write_reg(regs::T_RELOAD_H, values::TIMER_RELOAD_H)?;
        self.write_reg(regs::T_RELOAD_L, values::TIMER_RELOAD_L)?;

        // crc preset (default) and 100% ask modulation
        self.write_reg(regs::MODE, values::CRC_PRESET)?;
        self.write_reg(regs::TX_ASK, values::ASK_MODULATION)?;

        // enable antenna (bits 0 and 1 control antenna drivers)
        let tx_control = self.read_reg(regs::TX_CONTROL)?;
        if tx_control & bits::TX_ANTENNA_ENABLE != bits::TX_ANTENNA_ENABLE {
            self.set_bits(regs::TX_CONTROL, bits::TX_ANTENNA_ENABLE)?;
        }
        Ok(())
    }

    pub fn init_and_read_version(&mut self) -> Result<u8, Mfrc522Error> {
        let version = self.read_reg(regs::VERSION)?;
        match self.init() {
            Ok(_) => Ok(version),
            Err(err) => Err(err),
        }
    }

    fn transceive(
        &mut self,
        data: &[u8],
        tx_last_bits: u8,
        response: &mut [u8],
    ) -> Result<usize, Mfrc522Error> {
        // stop previous command
        self.write_reg(regs::COMMAND, cmds::PCD_IDLE)?;
        // clear interrupt flags
        self.write_reg(regs::COM_IRQ, values::IRQ_CLEAR_MASK)?;
        // flush fifo
        self.write_reg(regs::FIFO_LEVEL, values::FIFO_FLUSH)?;

        // load fifo and config last ransmitted bits
        for byte in data {
            self.write_reg(regs::FIFO_DATA, *byte)?;
        }
        self.write_reg(regs::BIT_FRAMING, tx_last_bits)?;

        // start transceive
        self.write_reg(regs::COMMAND, cmds::PCD_TRANSCEIVE)?;
        self.set_bits(regs::BIT_FRAMING, bits::START_SEND)?;

        // wait for completion with timeout
        // closure to ensure transceive operation is always properly stopped
        let result = (|| {
            for _ in 0..POLL_LIMIT {
                // irq: interrupt request
                let irq = self.read_reg(regs::COM_IRQ)?;

                // bit 5: RxIRq (receive operation completed)
                // or bit 4: IdleIRq (cmd execution finished)
                if irq & (bits::IRQ_RX | bits::IRQ_IDLE) != 0 {
                    let error = self.read_reg(regs::ERROR)?;

                    if error & bits::ERR_TRANSCEIVE_MASK != 0 {
                        // better name for error?
                        return Err(Mfrc522Error::ProtocolError);
                    }
                    return Ok(());
                }

                // distinct hardware and software timeout errors
                // TimerIrq - timer expired
                if irq & bits::IRQ_TIMER != 0 {
                    return Err(Mfrc522Error::HardwareCommunicationTimeout);
                }
            }
            Err(Mfrc522Error::SoftwareCommunicationTimeoutTransceive)
        })();

        // stop sending then call result closure
        self.clear_bits(regs::BIT_FRAMING, bits::START_SEND)?;
        self.write_reg(regs::COMMAND, cmds::PCD_IDLE)?;
        result?;

        // fifo level register gives num of bytes available
        let count = self.read_reg(regs::FIFO_LEVEL)? as usize;
        if count > response.len() {
            return Err(Mfrc522Error::ResponseBufferTooSmall);
        }

        // fifo data register read advances fifo read pointer
        for byte in response.iter_mut().take(count) {
            *byte = self.read_reg(regs::FIFO_DATA)?;
        }
        Ok(count)
    }

    pub fn read_uid(&mut self) -> Result<[u8; 4], Mfrc522Error> {
        // wake up cards in the field
        let mut atqa = [0u8; values::ATQA_SIZE];
        let count = self.transceive(&[cmds::PICC_WUPA], 7, &mut atqa)?;
        if count != values::ATQA_SIZE {
            return Err(Mfrc522Error::InvalidResponseLength);
        }

        // anticollision, cascade lvl 1
        let mut response = [0u8; values::UID_CL1_RESPONSE_SIZE];
        // 0x20 specifies: Number of Valid bits (NVB) = 2bytes
        // 2bytes: cmd with NVB
        let count = self.transceive(
            &[cmds::PICC_ANTICOLL_CL1, values::NVB_ANTICOLL],
            0,
            &mut response,
        )?;
        if count != values::UID_CL1_RESPONSE_SIZE {
            return Err(Mfrc522Error::InvalidResponseLength);
        }

        // verify BCC (block check character), defined by XORing four preceding bytes
        let bcc = response[0] ^ response[1] ^ response[2] ^ response[3];
        if bcc != response[4] {
            return Err(Mfrc522Error::UidChecksumMismatch);
        }

        Ok([response[0], response[1], response[2], response[3]])
    }

    fn calculate_crc(&mut self, data: &[u8]) -> Result<[u8; 2], Mfrc522Error> {
        // stop previous command and clear CRC interrupt flag
        self.write_reg(regs::COMMAND, cmds::PCD_IDLE)?;
        self.write_reg(regs::DIV_IRQ, bits::IRQ_CRC)?;

        // flush and load data into fifo
        self.write_reg(regs::FIFO_LEVEL, values::FIFO_FLUSH)?;
        for byte in data {
            self.write_reg(regs::FIFO_DATA, *byte)?;
        }

        // start CRC calculation and wait for completion
        self.write_reg(regs::COMMAND, cmds::PCD_CALC_CRC)?;
        let mut completed = false;
        for _ in 0..POLL_LIMIT {
            let irq = self.read_reg(regs::DIV_IRQ)?;
            if irq & 0x04 != 0 {
                completed = true;
                break;
            }
        }
        // stop CRC calc
        self.write_reg(regs::COMMAND, cmds::PCD_IDLE)?;
        if !completed {
            return Err(Mfrc522Error::CrcTimeout);
        }

        // low byte first CRC transmission
        let low = self.read_reg(regs::CRC_RESULT_L)?;
        let high = self.read_reg(regs::CRC_RESULT_H)?;
        Ok([low, high])
    }

    // returns SAK
    // if (sak & 0x04 != 0) => additional cascade lvl required
    pub fn select_card(&mut self, uid: [u8; 4]) -> Result<u8, Mfrc522Error> {
        // calc bcc
        let bcc = uid[0] ^ uid[1] ^ uid[2] ^ uid[3];
        let mut frame = [
            cmds::PICC_ANTICOLL_CL1,
            values::NVB_SELECT,
            uid[0],
            uid[1],
            uid[2],
            uid[3],
            bcc,
            0,
            0,
        ];
        // calc CRC_A over first seven bytes
        let crc = self.calculate_crc(&frame[..7])?;
        frame[7] = crc[0];
        frame[8] = crc[1];
        // send SELECT and receive CRC_A + SAK
        let mut response = [0u8; values::SAK_RESPONSE_SIZE];
        let count = self.transceive(&frame, 0, &mut response)?;

        if count != values::SAK_RESPONSE_SIZE {
            return Err(Mfrc522Error::InvalidResponseLength);
        }

        let crc = self.calculate_crc(&response[..1])?;
        if response[1] != crc[0] || response[2] != crc[1] {
            return Err(Mfrc522Error::CrcMismatch);
        }

        Ok(response[0])
    }

    pub fn authenticate(
        &mut self,
        block: u8,
        key: &[u8; 6],
        uid: &[u8; 4],
    ) -> Result<(), Mfrc522Error> {
        // stop previous cmds and clear com irq flags, then flush fifo
        self.write_reg(regs::COMMAND, cmds::PCD_IDLE);
        self.write_reg(regs::COM_IRQ, values::IRQ_CLEAR_MASK);
        self.write_reg(regs::FIFO_LEVEL, values::FIFO_FLUSH);

        // build auth frame
        let mut frame = [0u8; values::MF_AUTH_FRAME_SIZE];
        frame[0] = cmds::PICC_MF_AUTH_KEY_A;
        frame[1] = block;
        frame[2..8].copy_from_slice(key);
        frame[8..12].copy_from_slice(uid);
        for byte in frame {
            self.write_reg(regs::FIFO_DATA, byte)?;
        }

        // start authentiaction
        // successful authentication sets bit 3
        self.write_reg(regs::COMMAND, cmds::PCD_MF_AUTHENT)?;
        let result = (|| {
            for _ in 0..POLL_LIMIT {
                let irq = self.read_reg(regs::COM_IRQ)?;
                if irq & bits::IRQ_IDLE != 0 {
                    let error = self.read_reg(regs::ERROR)?;
                    if error & bits::ERR_AUTH_MASK != 0 {
                        return Err(Mfrc522Error::AuthenticationFailed);
                    }

                    let status = self.read_reg(regs::STATUS2)?;
                    if status & bits::CRYPTO1_ON == 0 {
                        return Err(Mfrc522Error::AuthenticationFailed);
                    }

                    return Ok::<(), Mfrc522Error>(());
                }

                // TimerIrq - timer expired
                if irq & bits::IRQ_TIMER != 0 {
                    return Err(Mfrc522Error::AuthenticationHardwareTimeout);
                }
            }
            Err(Mfrc522Error::SoftwareCommunicationTimeoutAuth)
        })();
        if result.is_err() {
            self.write_reg(regs::COMMAND, cmds::PCD_IDLE)?;
            self.stop_crypto()?;
        }

        result
    }

    pub fn read_block(&mut self, block: u8) -> Result<[u8; values::MF_BLOCK_SIZE], Mfrc522Error> {
        let mut frame = [cmds::PICC_MF_READ, block, 0, 0];
        let crc = self.calculate_crc(&frame[..2])?;
        frame[2] = crc[0];
        frame[3] = crc[1];
        let mut response = [0u8; values::MF_READWRITE_RESPONSE_SIZE];
        let count = self.transceive(&frame, 0, &mut response)?;

        if count != values::MF_READWRITE_RESPONSE_SIZE {
            return Err(Mfrc522Error::InvalidResponseLength);
        }

        // verify crc
        let crc = self.calculate_crc(&response[..values::MF_BLOCK_SIZE])?;
        if response[16] != crc[0] || response[17] != crc[1] {
            return Err(Mfrc522Error::CrcMismatch);
        }
        let mut data = [0u8; values::MF_BLOCK_SIZE];
        data.copy_from_slice(&response[..values::MF_BLOCK_SIZE]);

        Ok(data)
    }

    pub fn write_block(
        &mut self,
        block: u8,
        data: &[u8; values::MF_BLOCK_SIZE],
    ) -> Result<(), Mfrc522Error> {
        let mut frame = [cmds::PICC_MF_WRITE, block, 0, 0];

        let crc = self.calculate_crc(&frame[..2])?;
        frame[2] = crc[0];
        frame[3] = crc[1];
        let mut response = [0u8; values::MF_READWRITE_RESPONSE_SIZE];
        let count = self.transceive(&frame, 0, &mut response)?;

        if count != 1 || response[0] & bits::MF_ACK_MASK != bits::MF_ACK {
            return Err(Mfrc522Error::WritecommandNotAcknowledged);
        }

        let mut frame = [0u8; values::MF_WRITE_FRAME_SIZE];
        frame[..MF_BLOCK_SIZE].copy_from_slice(data);
        let crc = self.calculate_crc(&frame[..values::MF_BLOCK_SIZE])?;
        frame[16] = crc[0];
        frame[17] = crc[1];

        let count = self.transceive(&frame, 0, &mut response)?;
        if count != 1 || response[0] & bits::MF_ACK_MASK != bits::MF_ACK {
            return Err(Mfrc522Error::WriteDataNotAcknowledged);
        }

        Ok(())
    }

    pub fn stop_crypto(&mut self) -> Result<(), Mfrc522Error> {
        self.clear_bits(regs::STATUS2, bits::CRYPTO1_ON)?;
        Ok(())
    }

    //
    pub fn halt_card(&mut self) -> Result<(), Mfrc522Error> {
        let mut frame = [cmds::PICC_HALT, 0x00, 0x00, 0x00];
        let crc = self.calculate_crc(&frame[..2])?;
        frame[2] = crc[0];
        frame[3] = crc[1];
        let mut response = [0u8; 2];

        // responding card to halt cmd is considered error
        // card should not respond
        match self.transceive(&frame, 0, &mut response) {
            Err(Mfrc522Error::SoftwareCommunicationTimeoutTransceive) => Ok(()),
            result => result.map(|_| ()),
        }
    }

    pub fn handle_write(
        &mut self,
        uid: &[u8; 4],
        // first sector, 32 bytes (belongs to aad)
        // block 1, 2
        pub_key: &[[u8; 16]],
        // second sector, 32 bytes
        // block 4, 5
        enc_pri_key: &[[u8; 16]],
        // second sector, 16 bytes
        // block 6
        tag: [u8; 16],
        // third sector, 28bytes crypto metadata
        // block 8
        salt: [u8; 16],
        // block 9, padding at the end
        nonce: [u8; 12],
        // third sector, 20 bytes... for other metadata?
    ) -> Result<(), Mfrc522Error> {
        // closure to ensure crypto is stopped and card is halted even if read/write errors
        let result = (|| -> Result<(), Mfrc522Error> {
            self.authenticate(1u8, &DEFAULT_KEY, uid)?;

            self.write_block(1u8, &pub_key[0])?;
            self.write_block(2u8, &pub_key[1])?;

            let mut retrieved_lhs = self.read_block(1u8)?;
            let mut retrieved_rhs = self.read_block(2u8)?;

            if pub_key[0] != retrieved_lhs || pub_key[1] != retrieved_rhs {
                return Err(Mfrc522Error::WriteReadbackMismatch);
            }

            self.authenticate(4u8, &DEFAULT_KEY, uid)?;
            self.write_block(4u8, &enc_pri_key[0])?;
            self.write_block(5u8, &enc_pri_key[1])?;
            self.write_block(6u8, &tag)?;

            retrieved_lhs = self.read_block(4u8)?;
            retrieved_rhs = self.read_block(5u8)?;
            let retrieved_tag = self.read_block(6u8)?;

            if enc_pri_key[0] != retrieved_lhs
                || enc_pri_key[1] != retrieved_rhs
                || tag != retrieved_tag
            {
                return Err(Mfrc522Error::WriteReadbackMismatch);
            }

            // padding nonce to fit into 16 bytes
            let mut padded_nonce = [0u8; 16];
            padded_nonce[..12].copy_from_slice(&nonce);

            self.authenticate(8u8, &DEFAULT_KEY, uid)?;
            self.write_block(8u8, &salt)?;
            self.write_block(9u8, &padded_nonce)?;
            // self.write_block(10u8, ...)?;
            let retrieved_salt = self.read_block(8u8)?;
            let retrieved_padded_nonce = self.read_block(9u8)?;

            if salt != retrieved_salt || padded_nonce != retrieved_padded_nonce {
                return Err(Mfrc522Error::WriteReadbackMismatch);
            }

            Ok(())
        })();

        // halt card then stop crypto
        self.halt_card()?;
        self.stop_crypto()?;
        result
    }

    pub fn read_auth_frame(&mut self, uid: &[u8; 4]) -> Result<[[u8; 16]; 8], Mfrc522Error> {
        // closure to ensure crypto is stopped and card is halted even if read/write errors
        let result = (|| -> Result<[[u8; 16]; 8], Mfrc522Error> {
            let mut frame = [[0u8; 16]; 8];
            self.authenticate(1u8, &DEFAULT_KEY, uid)?;

            // pub key
            frame[0] = self.read_block(1u8)?;
            frame[1] = self.read_block(2u8)?;

            /*
            // sector-tail debug
            let block_3 =
                self.read_block(3u8)?;
            info!("rfid: block 3: {:?}", block_3);
            */

            // pri key and tag
            self.authenticate(4u8, &DEFAULT_KEY, uid)?;
            frame[2] = self.read_block(4u8)?;
            frame[3] = self.read_block(5u8)?;
            frame[4] = self.read_block(6u8)?;

            /*
            // sector-tail debug
            let block_7 =
                self.read_block(7u8)?;
            info!("rfid: block 7: {:?}", block_7);
            */

            // salt, nonce, free space
            self.authenticate(8u8, &DEFAULT_KEY, uid)?;
            frame[5] = self.read_block(8u8)?;
            frame[6] = self.read_block(9u8)?;
            frame[7] = self.read_block(10u8)?;
            Ok(frame)
        })();

        // halt card then stop crypto
        self.halt_card()?;
        self.stop_crypto()?;
        result
    }
}
