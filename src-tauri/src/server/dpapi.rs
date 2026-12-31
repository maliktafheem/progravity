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

    const MAGIC_V2: &[u8; 4] = b"PGU2";
    const MAGIC_V3: &[u8; 4] = b"PGU3";

    fn legacy_key_material() -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"progravity-unix-envelope-v2:");
        h.update(std::env::var("USER").unwrap_or_default().as_bytes());
        h.update(b":");
        h.update(std::env::var("HOME").unwrap_or_default().as_bytes());
        h.finalize().into()
    }

    fn per_install_key() -> Result<[u8; 32], String> {
        let dir = crate::store::data_dir()?;
        let path = dir.join(".unix-key");
        if let Ok(raw) = std::fs::read(&path) {
            if raw.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&raw);
                return Ok(key);
            }
        }
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| format!("random key failed: {e}"))?;
        crate::store::write_atomic(&path, &key)
            .map_err(|e| format!("Could not save the connection key ({}).", e.kind()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(key)
    }

    fn hmac_sha256(key: &[u8; 32], parts: &[&[u8]]) -> [u8; 32] {
        let mut ipad = [0x36u8; 64];
        let mut opad = [0x5cu8; 64];
        for i in 0..32 {
            ipad[i] ^= key[i];
            opad[i] ^= key[i];
        }
        let mut inner = Sha256::new();
        inner.update(ipad);
        for p in parts {
            inner.update(p);
        }
        let inner_hash = inner.finalize();
        let mut outer = Sha256::new();
        outer.update(opad);
        outer.update(inner_hash);
        outer.finalize().into()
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

    fn ct_eq(a: &[u8], b: &[u8]) -> bool {
        a.len() == b.len() && a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }

    pub(in super::super) fn crypt(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
        if encrypt {
            let key = per_install_key()?;
            let mut nonce = [0u8; 16];
            getrandom::fill(&mut nonce).map_err(|e| format!("random nonce failed: {e}"))?;
            let ct = xor_stream(&key, &nonce, bytes);
            let tag = hmac_sha256(&key, &[MAGIC_V3, &nonce, &ct]);
            let mut out = Vec::with_capacity(MAGIC_V3.len() + nonce.len() + tag.len() + ct.len());
            out.extend_from_slice(MAGIC_V3);
            out.extend_from_slice(&nonce);
            out.extend_from_slice(&tag);
            out.extend_from_slice(&ct);
            Ok(out)
        } else if let Some(rest) = bytes.strip_prefix(MAGIC_V3) {
            if rest.len() < 48 {
                return Err("Could not unlock Linux connection data (truncated envelope).".into());
            }
            let key = per_install_key()?;
            let nonce: [u8; 16] = rest[..16].try_into().unwrap();
            let tag = &rest[16..48];
            let ct = &rest[48..];
            let expected = hmac_sha256(&key, &[MAGIC_V3, &nonce, ct]);
            if !ct_eq(tag, &expected) {
                return Err("Could not unlock Linux connection data (authentication failed).".into());
            }
            Ok(xor_stream(&key, &nonce, ct))
        } else {
            let key = legacy_key_material();
            let rest = bytes
                .strip_prefix(MAGIC_V2)
                .filter(|r| r.len() >= 16)
                .ok_or_else(|| "Could not unlock Linux connection data (invalid envelope).".to_string())?;
            let nonce: [u8; 16] = rest[..16].try_into().unwrap();
            Ok(xor_stream(&key, &nonce, &rest[16..]))
        }
    }
}

pub(crate) fn crypt(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    imp::crypt(bytes, encrypt)
}
