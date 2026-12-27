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
