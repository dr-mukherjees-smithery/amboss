/// A test-only stand-in for a platform key: the fixture needs an effect
/// that answers with a type of its own (the real project's effects do),
/// without depending on any contract crate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PublicKey {
    pub bytes: [u8; 33],
}

impl PublicKey {
    pub fn try_new_from_slice(bytes: &[u8]) -> Result<Self, String> {
        let bytes: [u8; 33] = bytes
            .try_into()
            .map_err(|_| format!("a public key is 33 bytes, not {}", bytes.len()))?;
        Ok(Self { bytes })
    }
}

/// Alice's fixture key: a valid-looking compressed SEC1 point (leading 0x02).
pub const ALICE_PK: [u8; 33] = [
    0x02, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
    0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0x90, 0xa0, 0xb0, 0xc0, 0xd0, 0xe0, 0xf0, 0x01,
    0x02,
];

pub trait AccountProvisioningEffects: Default {
    #[amboss_generator::effect(read)]
    fn get_or_create_async_key(&mut self, tag: String) -> Result<PublicKey, CryptoEffectsError>;
    #[amboss_generator::effect(write)]
    fn delete_async_keypair(&mut self, tag: String) -> Result<bool, CryptoEffectsError>;
    #[amboss_generator::effect(inline)]
    fn encrypt(&mut self, tag: String, text: String) -> Result<String, CryptoEffectsError>;
}

pub enum CryptoEffectsError {
    SecureEnclaveUnavailable,
    PrivateKeyNotFound,
}
