/// Windows could not read, write or delete the passphrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the credential store answered with error {0}")]
pub struct VaultError(pub u32);

/// Where a passphrase the player chose to remember is kept.
pub trait Vault: Send + Sync + 'static {
    /// The passphrase, if there is one.
    fn read(&self) -> Result<Option<String>, VaultError>;
    /// Keeps it.
    fn write(&self, passphrase: &str) -> Result<(), VaultError>;
    /// Deletes it; that there is none is not an error.
    fn delete(&self) -> Result<(), VaultError>;
}
