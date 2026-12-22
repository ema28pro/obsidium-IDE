//! Clave simetrica del servidor para `ServerKeyedAESCrypto` (`workbench.ts`).
//!
//! Se guarda en `<data>/secret-key` (protegida con DPAPI en Windows) para que los secretos
//! cifrados en `localStorage` sobrevivan a recargas y reinicios del servidor.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

pub const SECRET_KEY_LEN: usize = 32;
pub const SECRET_KEY_PATH: &str = "/_obsidium/secret-key";
pub const SECRET_KEY_PATH_COOKIE: &str = "vscode-secret-key-path";
const KEY_FILE: &str = "secret-key";

pub struct SecretKey([u8; SECRET_KEY_LEN]);

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([redacted])")
    }
}

impl SecretKey {
    pub fn as_bytes(&self) -> &[u8; SECRET_KEY_LEN] {
        &self.0
    }

    /// Carga la clave de `<data>/secret-key` o crea una nueva de 32 bytes aleatorios.
    pub fn load_or_create(data_dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(data_dir)?;
        let path = data_dir.join(KEY_FILE);
        if let Ok(raw) = fs::read(&path) {
            if let Ok(plain) = unprotect(&raw) {
                if let Ok(key) = <[u8; SECRET_KEY_LEN]>::try_from(plain.as_slice()) {
                    return Ok(Self(key));
                }
            }
            eprintln!("[workbench] secret-key invalida en disco; se regenera");
        }
        let mut key = [0u8; SECRET_KEY_LEN];
        getrandom::fill(&mut key).map_err(io::Error::other)?;
        let stored = protect(&key)?;
        write_atomic(&path, &stored)?;
        Ok(Self(key))
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp, bytes)?;
    }
    fs::rename(&tmp, path)
}

#[cfg(windows)]
fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plain.len()).map_err(|_| io::Error::other("clave demasiado larga"))?,
        pbData: plain.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: `input` apunta a `plain` durante la llamada; DPAPI asigna `output.pbData`.
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CryptProtectData tuvo exito y lleno `cbData` bytes en `pbData`.
    let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    // SAFETY: `pbData` fue asignado por DPAPI con LocalAlloc.
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(bytes)
}

#[cfg(windows)]
fn unprotect(protected: &[u8]) -> io::Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(protected.len()).map_err(|_| io::Error::other("clave demasiado larga"))?,
        pbData: protected.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: `input` apunta a `protected` durante la llamada; DPAPI asigna `output.pbData`.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CryptUnprotectData tuvo exito y lleno `cbData` bytes en `pbData`.
    let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    // SAFETY: `pbData` fue asignado por DPAPI con LocalAlloc.
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(bytes)
}

#[cfg(not(windows))]
fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
    Ok(plain.to_vec())
}

#[cfg(not(windows))]
fn unprotect(protected: &[u8]) -> io::Result<Vec<u8>> {
    Ok(protected.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clave_persiste_entre_arranques_y_no_se_imprime() {
        let dir = tempfile::tempdir().unwrap();
        let first = SecretKey::load_or_create(dir.path()).unwrap();
        let second = SecretKey::load_or_create(dir.path()).unwrap();
        assert_eq!(first.as_bytes(), second.as_bytes());
        assert_eq!(format!("{first:?}"), "SecretKey([redacted])");

        // En Windows DPAPI el archivo en disco no debe contener la clave en claro.
        #[cfg(windows)]
        {
            let on_disk = fs::read(dir.path().join(KEY_FILE)).unwrap();
            assert_ne!(on_disk.as_slice(), first.as_bytes());
            assert!(!on_disk.windows(SECRET_KEY_LEN).any(|w| w == first.as_bytes()));
        }
    }

    #[test]
    fn archivo_corrupto_se_regenera() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(KEY_FILE), b"corrupto").unwrap();
        let key = SecretKey::load_or_create(dir.path()).unwrap();
        let reloaded = SecretKey::load_or_create(dir.path()).unwrap();
        assert_eq!(key.as_bytes(), reloaded.as_bytes());
    }
}
