use std::ptr;

use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    },
};

use super::wide;
use crate::{Vault, VaultError};

/// The Windows Credential Manager of this user.
#[derive(Clone, Debug)]
pub struct CredentialManager {
    target: Vec<u16>,
}

impl CredentialManager {
    /// Uses the generic credential with this name.
    pub fn new(target: &str) -> Self {
        Self {
            target: wide(target),
        }
    }
}

fn last_error() -> VaultError {
    // SAFETY: only reads the last error of this thread.
    VaultError(unsafe { GetLastError() })
}

impl Vault for CredentialManager {
    fn read(&self) -> Result<Option<String>, VaultError> {
        let mut found = ptr::null_mut();
        // SAFETY: the name ends in 0 and `found` is a valid place for the pointer.
        if unsafe { CredReadW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0, &raw mut found) } == 0 {
            return match last_error() {
                VaultError(ERROR_NOT_FOUND) => Ok(None),
                error => Err(error),
            };
        }
        // SAFETY: Windows gave a credential whose blob has the size it says; it is copied before
        // the only free.
        let bytes = unsafe {
            let credential = &*found;
            let bytes = if credential.CredentialBlob.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(
                    credential.CredentialBlob,
                    credential.CredentialBlobSize as usize,
                )
                .to_vec()
            };
            CredFree(found.cast_const().cast());
            bytes
        };
        // Something else written under this name is not a passphrase.
        Ok(String::from_utf8(bytes).ok())
    }

    fn write(&self, passphrase: &str) -> Result<(), VaultError> {
        let mut target = self.target.clone();
        let mut blob = passphrase.as_bytes().to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: the pointers live through the call and the rest are empty.
        if unsafe { CredWriteW(&raw const credential, 0) } == 0 {
            return Err(last_error());
        }
        Ok(())
    }

    fn delete(&self) -> Result<(), VaultError> {
        // SAFETY: the name ends in 0.
        if unsafe { CredDeleteW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            return match last_error() {
                VaultError(ERROR_NOT_FOUND) => Ok(()),
                error => Err(error),
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passphrase_is_kept_replaced_and_deleted() {
        let vault = CredentialManager::new(&format!(
            "hexadian-telemetry-bridge-test-{}",
            std::process::id()
        ));
        assert_eq!(vault.read(), Ok(None));
        vault.write("one two").unwrap();
        vault.write("three").unwrap();
        assert_eq!(vault.read(), Ok(Some("three".into())));
        vault.delete().unwrap();
        assert_eq!(vault.read(), Ok(None));
        vault.delete().unwrap();
    }
}
