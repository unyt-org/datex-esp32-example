#![no_std]
extern crate alloc;

use alloc::vec::Vec;
use datex_facades::crypto::Crypto;
use datex_impls_esp32::crypto::CryptoEsp32;

use crate::{error::Mfrc522Error, register::values};

pub struct AuthFrame {
    pub pub_key_blocks: [[u8; 16]; 2],
    pub enc_pri_key_blocks: [[u8; 16]; 2],
    pub enc_pri_key_tag: [u8; 16],
    pub salt: [u8; 16],
    pub nonce: [u8; 12],
}

pub enum AuthFrameError {
    InvalidPassphrase,
    Placeholder,
}

impl AuthFrame {
    pub async fn prep_encryption<const N: usize>(
        passphrase: [u8; N],
    ) -> ([u8; 32], [u8; 32], [u8; 32], [u8; 16], [u8; 12]) {
        // gen salt and derive data key
        let unsized_salt = <CryptoEsp32 as Crypto>::random_bytes(16);

        let ikm = <CryptoEsp32 as Crypto>::hash_sha256(&passphrase)
            .await
            .unwrap();
        let data_key = <CryptoEsp32 as Crypto>::hkdf_sha256(&ikm, &unsized_salt)
            .await
            .unwrap();

        let salt: [u8; 16] = unsized_salt.try_into().unwrap();

        // gen sig keys -> split into blocks
        let (pub_key, pri_key) = <CryptoEsp32 as Crypto>::gen_ed25519().await.unwrap();

        let nonce: [u8; 12] = <CryptoEsp32 as Crypto>::random_bytes(12)
            .try_into()
            .unwrap();
        (data_key, pub_key, pri_key, salt, nonce)
    }

    pub fn from_prepped_encryption(
        pub_key: [u8; 32],
        enc_pri_key: Vec<u8>,
        enc_pri_key_tag: [u8; 16],
        salt: [u8; 16],
        nonce: [u8; 12],
    ) -> Self {
        let (enc_pri_key_blocks_ref, _) = enc_pri_key.as_chunks::<16>();
        let enc_pri_key_blocks = [enc_pri_key_blocks_ref[0], enc_pri_key_blocks_ref[1]];

        let (pub_key_blocks_ref, _) = pub_key.as_chunks::<16>();
        let pub_key_blocks = [pub_key_blocks_ref[0], pub_key_blocks_ref[1]];

        Self {
            pub_key_blocks,
            enc_pri_key_blocks,
            enc_pri_key_tag,
            salt,
            nonce,
        }
    }

    pub fn from_blocks(auth_blocks: [[u8; 16]; 8]) -> Self {
        // reassemble info
        let pub_key_blocks = [auth_blocks[0], auth_blocks[1]];
        let enc_pri_key_blocks = [auth_blocks[2], auth_blocks[3]];
        let enc_pri_key_tag = auth_blocks[4];
        let salt = auth_blocks[5];
        let nonce_block = auth_blocks[6];
        let nonce: [u8; 12] = nonce_block[..12].try_into().unwrap();
        let _ = auth_blocks[7];
        Self {
            pub_key_blocks,
            enc_pri_key_blocks,
            enc_pri_key_tag,
            salt,
            nonce,
        }
    }

    pub async fn derive_data_key_from_phrase(&self, passphrase: &[u8]) -> [u8; 32] {
        // derive key
        let ikm = <CryptoEsp32 as Crypto>::hash_sha256(passphrase)
            .await
            .unwrap();
        let data_key = <CryptoEsp32 as Crypto>::hkdf_sha256(&ikm, &self.salt)
            .await
            .unwrap();
        data_key
    }
}

pub trait MifareClassik1k {
    fn authenticate(&mut self, block: u8, key: &[u8; 6], uid: &[u8; 4])
    -> Result<(), Mfrc522Error>;
    fn read_block(&mut self, block: u8) -> Result<[u8; values::MF_BLOCK_SIZE], Mfrc522Error>;
    fn write_block(
        &mut self,
        block: u8,
        data: &[u8; values::MF_BLOCK_SIZE],
    ) -> Result<(), Mfrc522Error>;
    fn handle_write(
        &mut self,
        uid: &[u8; 4],
        pub_key: [[u8; 16]; 2],
        enc_pri_key: [[u8; 16]; 2],
        tag: [u8; 16],
        salt: [u8; 16],
        nonce: [u8; 12],
    ) -> Result<(), Mfrc522Error>;
    fn read_auth_frame(&mut self, uid: &[u8; 4]) -> Result<[[u8; 16]; 8], Mfrc522Error>;
}
