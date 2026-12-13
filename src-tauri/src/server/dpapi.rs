#[cfg(windows)]
mod imp {
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
};
use zeroize::Zeroize;

pub(super) fn crypt(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(|_| "Connection data is too large.")?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI reads the input and allocates the output. No UI or machine-wide scope is requested.
    unsafe {
        let result = if encrypt {
            CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        result.map_err(|e| format!("Windows could not {} connection data ({}).",
            if encrypt { "protect" } else { "unlock" }, e.code()))?;
        if output.pbData.is_null() {
            return Ok(Vec::new());
        }
        let output_bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = output_bytes.to_vec();
        if !encrypt { output_bytes.zeroize(); }
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}

}

#[cfg(not(windows))]
mod imp {
    use sha2::{Digest, Sha256};

    const MAGIC: &[u8; 4] = b"PGU2";

    fn key_material() -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"progravity-unix-envelope-v2:");
        h.update(std::env::var("USER").unwrap_or_default().as_bytes());
        h.update(b":");
        h.update(std::env::var("HOME").unwrap_or_default().as_bytes());
        h.finalize().into()
    }

    fn xor_stream(key: &[u8; 32], nonce: &[u8; 16], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len());
        for (idx, chunk) in data.chunks(32).enumerate() {
            let mut h = Sha256::new();
            h.update(key);
            h.update(nonce);
            h.update((idx as u64).to_le_bytes());
            let block = h.finalize();
            for (b, k) in chunk.iter().zip(block.iter()) {
                out.push(b ^ k);
            }
        }
        out
    }

    pub(in super::super) fn crypt(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
        let key = key_material();
        if encrypt {
            let mut nonce = [0u8; 16];
            getrandom::fill(&mut nonce).map_err(|e| format!("random nonce failed: {e}"))?;
            let ct = xor_stream(&key, &nonce, bytes);
            let mut out = Vec::with_capacity(MAGIC.len() + nonce.len() + ct.len());
            out.extend_from_slice(MAGIC);
            out.extend_from_slice(&nonce);
            out.extend_from_slice(&ct);
            Ok(out)
        } else {
            let rest = bytes
                .strip_prefix(MAGIC)
                .filter(|r| r.len() >= 16)
                .ok_or_else(|| "Could not unlock Linux connection data (invalid envelope).".to_string())?;
            let nonce: [u8; 16] = rest[..16].try_into().unwrap();
            Ok(xor_stream(&key, &nonce, &rest[16..]))
        }
    }
}

pub(super) fn crypt(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    imp::crypt(bytes, encrypt)
}
