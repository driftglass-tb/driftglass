//! Whether a widget was built on this PC: signatures with ECDSA P-256, made and checked by Windows.

use super::super::value::Value;
use crate::start::catalog::sha256;
use windows::Win32::Security::Cryptography::*;
use windows::core::{HSTRING, Owned, Result as WindowsResult};

/// In Windows' own store of keys, from which it can't be taken out.
const OWN_KEY: &str = "Driftglass widgets";
const SIZE: u32 = 32;

/// Whether exactly these bytes were signed on this PC. `signature` is what's in `widget.sig`.
pub fn is_own(bytes: &[u8], signature: &str) -> bool {
    is_from(bytes, signature, OWN_KEY)
}

fn is_from(bytes: &[u8], signature: &str, own: &str) -> bool {
    let json = Value::parse(signature).unwrap_or(Value::Null);
    let Some(signature) = from_hex(json.get("signature").text()) else { return false };
    let public = own_key(own, false).and_then(|key| public(&key));
    json.get("key").text() == "own" && public.is_ok_and(|public| verify(&public, bytes, &signature))
}

/// For `widget.sig`, so that it only works on this PC. Makes the key the first time.
pub fn sign_own(bytes: &[u8]) -> WindowsResult<String> {
    sign_with(bytes, OWN_KEY)
}

fn sign_with(bytes: &[u8], own: &str) -> WindowsResult<String> {
    let key = own_key(own, true)?;
    let (hash, mut signature, mut size) = (hash(bytes)?, [0; 2 * SIZE as usize], 0);
    unsafe { NCryptSignHash(*key, None, &hash, Some(&mut signature), &mut size, NCRYPT_FLAGS(0)) }?;
    let signature = [("key", Value::Text("own".into())), ("signature", Value::Text(to_hex(&signature)))];
    Ok(Value::object(signature).json())
}

fn own_key(name: &str, make: bool) -> WindowsResult<Owned<NCRYPT_KEY_HANDLE>> {
    let name = HSTRING::from(name);
    let (mut store, mut key) = (NCRYPT_PROV_HANDLE::default(), NCRYPT_KEY_HANDLE::default());
    unsafe {
        NCryptOpenStorageProvider(&mut store, MS_KEY_STORAGE_PROVIDER, 0)?;
        let store = Owned::new(store);
        let open = NCryptOpenKey(*store, &mut key, &name, CERT_KEY_SPEC(0), NCRYPT_FLAGS(0));
        if open.is_err() && make {
            let algorithm = NCRYPT_ECDSA_P256_ALGORITHM;
            NCryptCreatePersistedKey(*store, &mut key, algorithm, &name, CERT_KEY_SPEC(0), NCRYPT_FLAGS(0))?;
            let key = Owned::new(key);
            NCryptFinalizeKey(*key, NCRYPT_FLAGS(0))?;
            return Ok(key);
        }
        open?;
        Ok(Owned::new(key))
    }
}

/// Its two numbers, after each other.
fn public(key: &NCRYPT_KEY_HANDLE) -> WindowsResult<Vec<u8>> {
    let (mut blob, mut size) = ([0; 256], 0);
    unsafe { NCryptExportKey(*key, None, BCRYPT_ECCPUBLIC_BLOB, None, Some(&mut blob), &mut size, NCRYPT_FLAGS(0)) }?;
    let header = size_of::<BCRYPT_ECCKEY_BLOB>();
    Ok(blob[header..header + 2 * SIZE as usize].to_vec())
}

fn verify(public: &[u8], bytes: &[u8], signature: &[u8]) -> bool {
    let check = || -> WindowsResult<()> {
        // What Windows wants before the numbers.
        let mut blob = Vec::new();
        blob.extend(BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
        blob.extend(SIZE.to_le_bytes());
        blob.extend(public);
        let hash = hash(bytes)?;
        unsafe {
            let mut key = BCRYPT_KEY_HANDLE::default();
            let algorithm = BCRYPT_ECDSA_P256_ALG_HANDLE;
            BCryptImportKeyPair(algorithm, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &blob, 0).ok()?;
            let result = BCryptVerifySignature(key, None, &hash, signature, BCRYPT_FLAGS(0)).ok();
            let _ = BCryptDestroyKey(key);
            result
        }
    };
    public.len() == 2 * SIZE as usize && signature.len() == 2 * SIZE as usize && check().is_ok()
}

fn hash(bytes: &[u8]) -> WindowsResult<Vec<u8>> {
    Ok(from_hex(&sha256(bytes)?).unwrap_or_default())
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text.chars().map(|c| c.to_digit(16).map(|digit| digit as u8)).collect::<Option<_>>()?;
    digits.len().is_multiple_of(2).then(|| digits.chunks(2).map(|pair| pair[0] * 16 + pair[1]).collect())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A key that's only there for a test.
    pub struct TestKey(pub String);
    impl TestKey {
        pub fn new(name: &str) -> Self {
            Self(format!("Driftglass test {name} {}", std::process::id()))
        }
        pub fn sign(&self, bytes: &[u8]) -> String {
            sign_with(bytes, &self.0).unwrap()
        }
    }
    impl Drop for TestKey {
        fn drop(&mut self) {
            if let Ok(key) = own_key(&self.0, false) {
                let _ = unsafe { NCryptDeleteKey(*key, 0) };
                std::mem::forget(key); // deleting it also closes it
            }
        }
    }

    #[test]
    fn a_signature_is_for_exact_bytes_and_one_key() {
        let (own, other) = (TestKey::new("own"), TestKey::new("other"));
        let signature = own.sign(b"widget");
        assert!(is_from(b"widget", &signature, &own.0));
        assert!(!is_from(b"widgeT", &signature, &own.0));
        other.sign(b"");
        assert!(!is_from(b"widget", &signature, &other.0), "another PC");
        assert!(!is_from(b"widget", &signature, "Driftglass test none"), "no toolkit");
        for wrong in ["", "{}", r#"{"key":"own","signature":""}"#, r#"{"key":"own","signature":"zz"}"#] {
            assert!(!is_from(b"widget", wrong, &own.0), "{wrong}");
        }
    }
}
