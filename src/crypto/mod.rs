//! Unipus payload decryption: AES-128-ECB, NoPadding, key = prefix + k.

use aes::Aes128;
use aes::cipher::{BlockDecrypt, KeyInit};
use anyhow::{Result, anyhow, bail};

use crate::api::AES_KEY_PREFIX;

pub fn decrypt(encrypted: &str, k: &str) -> Result<Vec<u8>> {
    let Some(hex_cipher) = encrypted.strip_prefix("unipus.") else {
        return Ok(encrypted.as_bytes().to_vec());
    };
    let cipher = hex::decode(hex_cipher).map_err(|e| anyhow!("密文不是 hex: {e}"))?;
    if cipher.len() % 16 != 0 {
        bail!("密文长度 {} 不是 16 的倍数", cipher.len());
    }
    let key = format!("{AES_KEY_PREFIX}{k}");
    let key = key.as_bytes();
    if key.len() != 16 {
        bail!("密钥长度 {}", key.len());
    }
    let cipher_impl = Aes128::new_from_slice(key).map_err(|e| anyhow!("AES key: {e}"))?;
    let mut buf = cipher;
    for chunk in buf.chunks_mut(16) {
        cipher_impl.decrypt_block(chunk.into());
    }
    while buf.last() == Some(&0) {
        buf.pop();
    }
    Ok(buf)
}

pub fn decrypt_string(encrypted: &str, k: &str) -> Result<String> {
    let bytes = decrypt(encrypted, k)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncrypt;

    #[test]
    fn roundtrip() {
        let key = format!("{AES_KEY_PREFIX}12345678");
        let cipher = Aes128::new_from_slice(key.as_bytes()).unwrap();
        let mut block = [0u8; 16];
        block[..5].copy_from_slice(b"hello");
        cipher.encrypt_block((&mut block).into());
        let encoded = format!("unipus.{}", hex::encode(block));
        assert_eq!(decrypt_string(&encoded, "12345678").unwrap(), "hello");
    }
}
