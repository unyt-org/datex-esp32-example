#![no_std]
use datex_impls_esp32::aes_ctx::AesContext;
use esp_hal::aes::Aes;
use hex_literal::hex;
use log::info;

pub async fn crypto_tests(aes: &mut Aes<'_>) {
    // checking hardware accelerated aes-gcm on test vectors from:
    // https://csrc.nist.gov/CSRC/media/Projects/Cryptographic-Algorithm-Validation-Program/documents/mac/gcmtestvectors.zip?
    info!("crypto tests: running");
    {
        let mut aes_ctx = AesContext::take_over(aes);
        // very first one from list...
        let key = hex!("b52c505a37d78eda5dd34f20c22540ea1b58963cf8e5bf8ffa85f9f2492505b4");
        let nonce = hex!("516c33929df5a3284ff463d7");
        let tag = hex!("bdc1ac884d332457a1d2664f168c76f0");

        let enc = aes_ctx.aes_gcm_enc(&key, &nonce, &[], &[]).await.unwrap();
        assert_eq!(tag, enc.1);
    }
    {
        let mut aes_ctx = AesContext::take_over(aes);
        /*
        [Keylen = 256]
        [IVlen = 96]
        [PTlen = 128]
        [AADlen = 160]
        [Taglen = 128]
        */
        let key = hex!("83688deb4af8007f9b713b47cfa6c73e35ea7a3aa4ecdb414dded03bf7a0fd3a");
        let nonce = hex!("0b459724904e010a46901cf3");
        let pt = hex!("33d893a2114ce06fc15d55e454cf90c3");
        let aad = hex!("794a14ccd178c8ebfd1379dc704c5e208f9d8424");
        let ct = hex!("cc66bee423e3fcd4c0865715e9586696");
        let tag = hex!("0fb291bd3dba94a1dfd8b286cfb97ac5");

        let enc = aes_ctx.aes_gcm_enc(&key, &nonce, &aad, &pt).await.unwrap();
        assert_eq!(ct.to_vec(), enc.0);
        assert_eq!(tag, enc.1);

        let dec = aes_ctx
            .aes_gcm_dec(&key, &nonce, &aad, &enc.0, &enc.1)
            .await
            .unwrap();
        assert_eq!(dec.as_slice(), pt);
    }
    info!("crypto tests: success");
}
