//! Who made a widget: signatures with ECDSA P-256, checked by Windows.

use super::super::value::Value;
use crate::start::catalog::sha256;
use windows::Win32::Security::Cryptography::*;
use windows::core::{HSTRING, Owned, Result as WindowsResult};

/// Of our own workflow that builds widgets, with its two numbers. There can be more than
/// one, so that a key can be replaced.
const OURS: [&str; 1] = [include_str!("signing-key.txt")];
/// In Windows' own store of keys, from which it can't be taken out.
const OWN_KEY: &str = "Driftglass widgets";
const SIZE: u32 = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum Signer {
    /// Our workflow, with the name of the key.
    Us(String),
    /// Someone on this PC.
    Own,
}

/// Who signed exactly these bytes. `signature` is what's in `widget.sig`.
pub fn check(bytes: &[u8], signature: &str) -> Result<Signer, String> {
    check_with(bytes, signature, OWN_KEY, &OURS)
}

fn check_with(bytes: &[u8], signature: &str, own: &str, ours: &[&str]) -> Result<Signer, String> {
    let wrong = "This widget was changed after it was signed, or signed by someone else.";
    let json = Value::parse(signature).ok_or(wrong)?;
    let (key, signature) = (json.get("key").text(), from_hex(json.get("signature").text()).ok_or(wrong)?);
    if let Some(ours) = ours.iter().map(|ours| ours.trim()).find(|ours| name_of(ours) == key) {
        let public = from_hex(ours).ok_or(wrong)?;
        return verify(&public, bytes, &signature).then(|| Signer::Us(key.into())).ok_or(wrong.into());
    }
    let public = own_key(own, false).and_then(|key| public(&key)).map_err(|_| wrong)?;
    (key == "own" && verify(&public, bytes, &signature)).then_some(Signer::Own).ok_or(wrong.into())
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

/// What a key is called in signatures and on the block list.
fn name_of(public: &str) -> String {
    sha256(public.as_bytes()).map(|hash| hash[..16].to_string()).unwrap_or_default()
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
        /// As if it's the key of our workflow.
        pub fn sign_as_us(&self, bytes: &[u8]) -> (String, String) {
            let signature = self.sign(bytes);
            let public = to_hex(&public(&own_key(&self.0, false).unwrap()).unwrap());
            let named = signature.replace("\"own\"", &format!("\"{}\"", name_of(&public)));
            (named, public)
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
        assert_eq!(check_with(b"widget", &signature, &own.0, &[]), Ok(Signer::Own));
        assert!(check_with(b"widgeT", &signature, &own.0, &[]).is_err());
        other.sign(b"");
        assert!(check_with(b"widget", &signature, &other.0, &[]).is_err(), "another PC");
        assert!(check_with(b"widget", &signature, "Driftglass test none", &[]).is_err(), "no toolkit");
        for wrong in ["", "{}", r#"{"key":"own","signature":""}"#, r#"{"key":"own","signature":"zz"}"#] {
            assert!(check_with(b"widget", wrong, &own.0, &[]).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_our_key_counts_as_ours() {
        let (us, other) = (TestKey::new("us"), TestKey::new("them"));
        let (signature, public) = us.sign_as_us(b"widget");
        let ours = [public.as_str()];
        assert_eq!(check_with(b"widget", &signature, "none", &ours), Ok(Signer::Us(name_of(&public))));
        let (theirs, their_public) = other.sign_as_us(b"widget");
        assert!(check_with(b"widget", &theirs, "none", &ours).is_err());
        // Theirs, with our name on it.
        let renamed = theirs.replace(&name_of(&their_public), &name_of(&public));
        assert!(check_with(b"widget", &renamed, "none", &ours).is_err());
    }

    /// Made by Node.js, as the workflow does.
    #[test]
    fn the_key_of_the_workflow_can_be_read() {
        for ours in OURS {
            assert_eq!(from_hex(ours.trim()).map(|key| key.len()), Some(64));
        }
    }
}
