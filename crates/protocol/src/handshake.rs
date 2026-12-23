//! The proof that both sides hold the same pairing key, without sending it.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::{Bytes, Origin, VERSIONS};

/// What both sides keep of a pairing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairing {
    /// Public name of the pairing.
    pub id: Bytes<16>,
    /// The key that proves it.
    pub key: Bytes<32>,
}

impl Pairing {
    /// Computes the pairing from the secret of a link.
    pub fn from_secret(secret: &Bytes<32>) -> Self {
        let mut id = [0; 16];
        id.copy_from_slice(&mac(secret, &[b"id"]).finalize().into_bytes()[..16]);
        Self {
            id: Bytes(id),
            key: Bytes(mac(secret, &[b"key"]).finalize().into_bytes().into()),
        }
    }
}

/// The side that proves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// This program.
    Bridge,
    /// The web page.
    Page,
}

/// Everything both sides have said when they prove the key.
#[derive(Clone, Copy, Debug)]
pub struct Transcript<'a> {
    /// The version the bridge chose.
    pub chosen: u32,
    /// The versions the page offered, in its order.
    pub offered: &'a [u32],
    /// The origin of the page.
    pub origin: Origin,
    /// Nonce of the page.
    pub np: &'a Bytes<32>,
    /// Nonce of the bridge.
    pub nb: &'a Bytes<32>,
}

impl Transcript<'_> {
    /// The proof one side sends.
    pub fn prove(&self, pairing: &Pairing, side: Side) -> Bytes<32> {
        Bytes(self.mac(pairing, side).finalize().into_bytes().into())
    }

    /// Checks the proof of a side in constant time.
    pub fn verify(&self, pairing: &Pairing, side: Side, proof: &Bytes<32>) -> bool {
        self.mac(pairing, side).verify_slice(&proof.0).is_ok()
    }

    fn mac(&self, pairing: &Pairing, side: Side) -> Hmac<Sha256> {
        let label: &[u8] = match side {
            Side::Bridge => b"bridge",
            Side::Page => b"page",
        };
        let offered: Vec<u8> = self.offered.iter().flat_map(|v| v.to_be_bytes()).collect();
        mac(
            &pairing.key,
            &[
                label,
                b"hexadian-telemetry",
                &self.chosen.to_be_bytes(),
                &offered,
                self.origin.as_str().as_bytes(),
                &pairing.id.0,
                &self.np.0,
                &self.nb.0,
            ],
        )
    }
}

/// The highest version both sides speak.
pub fn choose_version(offered: &[u32]) -> Option<u32> {
    VERSIONS
        .into_iter()
        .filter(|version| offered.contains(version))
        .max()
}

fn mac(key: &Bytes<32>, elements: &[&[u8]]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(&key.0).expect("HMAC takes a key of any length");
    for element in elements {
        let length = u32::try_from(element.len()).expect("elements are short");
        mac.update(&length.to_be_bytes());
        mac.update(element);
    }
    mac
}

#[cfg(test)]
mod tests {
    use super::*;

    const NP: Bytes<32> = Bytes([0xa1; 32]);
    const NB: Bytes<32> = Bytes([0xb2; 32]);

    fn pairing() -> Pairing {
        Pairing::from_secret(&Bytes(std::array::from_fn(|i| i as u8)))
    }

    fn transcript() -> Transcript<'static> {
        Transcript {
            chosen: 1,
            offered: &[1],
            origin: Origin::Hauling,
            np: &NP,
            nb: &NB,
        }
    }

    #[test]
    fn the_vectors_of_the_document_hold() {
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let pairing = pairing();
        let document = include_str!("../../../docs/protocol.md");
        for (name, value) in [
            ("pairing_id", hex(&pairing.id.0)),
            ("K", hex(&pairing.key.0)),
            (
                "bridge proof",
                hex(&transcript().prove(&pairing, Side::Bridge).0),
            ),
            (
                "page proof",
                hex(&transcript().prove(&pairing, Side::Page).0),
            ),
        ] {
            let line = format!("{name:<12} = {value}");
            assert!(document.contains(&line), "missing in the document: {line}");
        }
    }

    #[test]
    fn a_proof_holds_only_for_its_own_side_and_transcript() {
        let pairing = pairing();
        let good = transcript();
        let proof = good.prove(&pairing, Side::Page);
        assert!(good.verify(&pairing, Side::Page, &proof));
        assert!(!good.verify(&pairing, Side::Bridge, &proof));
        let other = Bytes([0; 32]);
        for changed in [
            Transcript { chosen: 2, ..good },
            Transcript {
                offered: &[2, 1],
                ..good
            },
            Transcript {
                origin: Origin::Blueprints,
                ..good
            },
            Transcript { np: &other, ..good },
            Transcript { nb: &other, ..good },
        ] {
            assert!(!changed.verify(&pairing, Side::Page, &proof), "{changed:?}");
        }
        let stranger = Pairing::from_secret(&other);
        assert!(!good.verify(&stranger, Side::Page, &proof));
    }

    #[test]
    fn the_highest_common_version_is_chosen() {
        assert_eq!(choose_version(&[9, 1]), Some(1));
        assert_eq!(choose_version(&[2]), None);
        assert_eq!(choose_version(&[]), None);
    }
}
