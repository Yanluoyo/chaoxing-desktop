use aes::Aes128;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};

pub const AES_KEY: &str = "u2oh6Vu^HWe4_AES";

type Aes128CbcEnc = cbc::Encryptor<Aes128>;
type Aes128CbcDec = cbc::Decryptor<Aes128>;

/// AES-128-CBC, key = IV = `u2oh6Vu^HWe4_AES`, PKCS#7 padding, standard Base64 output.
pub fn aes_encrypt_base64(plaintext: &str) -> String {
    let key = AES_KEY.as_bytes();
    let mut buf = vec![0u8; plaintext.len() + 16];
    let ct = Aes128CbcEnc::new_from_slices(key, key)
        .expect("AES key and IV must be 16 bytes")
        .encrypt_padded_b2b_mut::<Pkcs7>(plaintext.as_bytes(), &mut buf)
        .expect("output buffer sized plaintext + 1 block");
    STANDARD.encode(ct)
}

pub fn aes_decrypt_base64(ciphertext_b64: &str) -> anyhow::Result<String> {
    let raw = STANDARD.decode(ciphertext_b64.trim())?;
    let key = AES_KEY.as_bytes();
    let mut buf = raw.clone();
    let pt = Aes128CbcDec::new_from_slices(key, key)
        .map_err(|e| anyhow::anyhow!("invalid AES key/iv length: {e:?}"))?
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .map_err(|e| anyhow::anyhow!("PKCS7 unpad failed: {e}"))?;
    Ok(String::from_utf8(pt.to_vec())?)
}

pub fn md5_hex(input: &str) -> String {
    format!("{:x}", md5::compute(input.as_bytes()))
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_python_cipher_vectors() {
        assert_eq!(aes_encrypt_base64("13800138000"), "yYcVatS+4J+JGnm88UM56A==");
        assert_eq!(aes_encrypt_base64("MyP@ssw0rd!"), "RvYcdzxENNtYSYaxLgvzog==");
        assert_eq!(
            aes_encrypt_base64("0123456789abcdef"),
            "hmUF/tdyZDwfeahGBesCEAAvdr+vfwefCe/qjDPK7dA="
        );
        assert_eq!(aes_decrypt_base64("MyP@ssw0rd!").is_err(), true);
        let enc = aes_encrypt_base64("超星测试abc123");
        assert_eq!(aes_decrypt_base64(&enc).unwrap(), "超星测试abc123");
    }

    #[test]
    fn md5_known_vector() {
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    }
}
