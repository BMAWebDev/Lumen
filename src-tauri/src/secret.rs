//! Keeps secrets (the tokens of store accounts) safe on disk: they are encrypted with the Windows
//! account of the user (DPAPI), so a copy of the file is useless on another PC or for another user.

use crate::util;

/// Encrypts `text` and returns it as hex, ready to be stored in a JSON file.
#[cfg(windows)]
pub fn seal(text: &str) -> Result<String, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};

    let data = text.as_bytes();
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `data`, which outlives the call; `out` is freed with LocalFree after copying.
    unsafe {
        CryptProtectData(&input, None, None, None, None, 0, &mut out).map_err(|e| e.to_string())?;
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Ok(util::hex_encode(&bytes))
    }
}

/// Decrypts what `seal` produced. Fails if it was sealed by another user or on another PC.
#[cfg(windows)]
pub fn open(sealed: &str) -> Result<String, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

    let data = util::hex_decode(sealed).ok_or("invalid data")?;
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `seal`.
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, 0, &mut out).map_err(|e| e.to_string())?;
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        String::from_utf8(bytes).map_err(|e| e.to_string())
    }
}

#[cfg(not(windows))]
pub fn seal(_text: &str) -> Result<String, String> {
    Err(crate::t!("Only available on Windows.", "Disponibil doar pe Windows.").into())
}

#[cfg(not(windows))]
pub fn open(_sealed: &str) -> Result<String, String> {
    Err(crate::t!("Only available on Windows.", "Disponibil doar pe Windows.").into())
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn sealed_text_is_not_readable_and_comes_back() {
        let sealed = super::seal("refresh-token-123").unwrap();
        assert!(!sealed.contains("refresh"));
        assert_eq!(super::open(&sealed).unwrap(), "refresh-token-123");
        assert!(super::open("zz").is_err());
    }
}
