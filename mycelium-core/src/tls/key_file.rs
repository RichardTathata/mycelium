//! **A 3.0 private key file**: the CA's `ca-key.pem`, a node's own `<node>.key` and `tls issue`'s `<node>.key.pem`.
//! Two PEM blocks, in this order and nothing else: the Ed25519 key as PKCS#8 (`PRIVATE KEY`), then the ML-DSA-65 key's
//! 32-byte seed ([`SEED_LABEL`]). Together they are the pair a [`sig::Suite::Pair`](crate::sig::Suite::Pair) record is
//! signed with.
//!
//! A 2.x file is told apart by its form and refused by name: 32 raw bytes (a node's own key) or a lone `PRIVATE KEY`
//! block. Nothing here writes over a file it could not read.

use crate::sig::SecretKey;
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use ed25519_dalek::SigningKey;
use zeroize::Zeroizing;

/// The PEM label of the block that holds the ML-DSA-65 seed.
pub const SEED_LABEL: &str = "MYCELIUM ML-DSA-65 SEED";
const ED25519_LABEL: &str = "PRIVATE KEY";

/// Why a file is not a 3.0 key file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyFileError {
    /// 32 raw bytes: the key a 2.x node made for itself.
    RawKey,
    /// One `PRIVATE KEY` block and no ML-DSA-65 seed: a key 2.x's `tls ca` or `tls issue` wrote, or another tool.
    NoSeed,
    /// Anything else.
    Malformed(&'static str),
}

impl std::fmt::Display for KeyFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RawKey => f.write_str("it is a 2.x node key (32 raw bytes), not a key made for Mycelium 3.0"),
            Self::NoSeed => write!(
                f,
                "it holds one `{ED25519_LABEL}` block and no `{SEED_LABEL}` block: a 2.x key, not one made for Mycelium 3.0"
            ),
            Self::Malformed(why) => write!(f, "it is not a key file made for Mycelium 3.0: {why}"),
        }
    }
}
impl std::error::Error for KeyFileError {}

/// The two private halves of a CA's, a node's, a publisher's or a reviewer's key.
pub struct PairKey {
    ed25519: SigningKey,
    seed: Zeroizing<[u8; 32]>,
    secret: SecretKey,
}

impl PairKey {
    /// A pair from its halves. `None` when the ML-DSA backend cannot expand the seed.
    pub fn from_seeds(ed25519: SigningKey, seed: Zeroizing<[u8; 32]>) -> Option<Self> {
        let secret = SecretKey::pair(&ed25519, &seed)?;
        Some(Self { ed25519, seed, secret })
    }

    /// Two fresh, independent halves from the operating system's random source.
    pub fn generate() -> Result<Self, String> {
        let ed25519 = crate::sim_seam::generate_signing_key().map_err(|e| e.to_string())?;
        let mut seed = Zeroizing::new([0u8; 32]);
        crate::sim_seam::os_random_fill(&mut seed[..]).map_err(|e| e.to_string())?;
        Self::from_seeds(ed25519, seed).ok_or_else(|| "the ML-DSA-65 key could not be made".into())
    }

    /// The pair in the file at `path`. What was read is wiped from memory.
    pub fn read(path: &std::path::Path) -> Result<Self, String> {
        let bytes = Zeroizing::new(std::fs::read(path).map_err(|e| e.to_string())?);
        Self::parse(&bytes).map_err(|e| e.to_string())
    }

    /// The Ed25519 half: what TLS and single-algorithm records are signed with.
    pub fn ed25519(&self) -> &SigningKey {
        &self.ed25519
    }

    /// The pair, for signing.
    pub fn secret(&self) -> &SecretKey {
        &self.secret
    }

    /// The id a configuration names this key by.
    pub fn id(&self) -> crate::sig::KeyId {
        *self.secret.public().id()
    }

    /// The pair whose two halves are both `n` thirty-two times: a key **anyone can make**, for an example or a test.
    pub fn for_demo(n: u8) -> Self {
        Self::from_seeds(SigningKey::from_bytes(&[n; 32]), Zeroizing::new([n; 32])).expect("any 32 bytes are a seed of either half")
    }

    /// Its Ed25519 half, and the pair.
    pub fn into_parts(self) -> (SigningKey, SecretKey) {
        (self.ed25519, self.secret)
    }

    /// The file's text.
    pub fn to_pem(&self) -> Result<Zeroizing<String>, String> {
        let pkcs8 = self.ed25519.to_pkcs8_der().map_err(|e| format!("encode the Ed25519 key: {e}"))?;
        let mut out = Zeroizing::new(String::with_capacity(512));
        push_block(&mut out, ED25519_LABEL, pkcs8.as_bytes());
        push_block(&mut out, SEED_LABEL, &self.seed[..]);
        Ok(out)
    }

    /// Read a file's bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, KeyFileError> {
        use KeyFileError::Malformed;
        let text = match std::str::from_utf8(bytes) {
            Ok(t) if t.contains("-----BEGIN ") => t,
            _ if bytes.len() == 32 => return Err(KeyFileError::RawKey),
            _ => return Err(Malformed("it holds no PEM block")),
        };
        let blocks = blocks(text)?;
        let (pkcs8, seed) = match blocks.as_slice() {
            [(ED25519_LABEL, key), (SEED_LABEL, seed)] => (key, seed),
            [(ED25519_LABEL, _)] => return Err(KeyFileError::NoSeed),
            _ => return Err(Malformed("it must hold a `PRIVATE KEY` block, then a `MYCELIUM ML-DSA-65 SEED` block, and no other")),
        };
        let ed25519 = SigningKey::from_pkcs8_der(pkcs8).map_err(|_| Malformed("its `PRIVATE KEY` block is not an Ed25519 key in PKCS#8"))?;
        let seed: [u8; 32] = seed.as_slice().try_into().map_err(|_| Malformed("its `MYCELIUM ML-DSA-65 SEED` block is not 32 bytes"))?;
        Self::from_seeds(ed25519, Zeroizing::new(seed)).ok_or(Malformed("its ML-DSA-65 seed cannot be used"))
    }
}

impl std::fmt::Debug for PairKey {
    /// The public half's id, and nothing of the private one.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PairKey({})", self.secret.public().id())
    }
}

pub(super) fn push_block(out: &mut String, label: &str, bytes: &[u8]) {
    let b64 = Zeroizing::new(STANDARD.encode(bytes));
    out.push_str(&format!("-----BEGIN {label}-----\n"));
    for line in b64.as_bytes().chunks(64) {
        out.extend(line.iter().map(|b| *b as char));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
}

pub(super) type Block<'a> = (&'a str, Zeroizing<Vec<u8>>);

/// Every PEM block of `text`, with its label. Text between blocks is ignored, as PEM readers do.
pub(super) fn blocks(text: &str) -> Result<Vec<Block<'_>>, KeyFileError> {
    use KeyFileError::Malformed;
    let mut out = Vec::new();
    let mut open: Option<(&str, Zeroizing<String>)> = None;
    for line in text.lines().map(str::trim) {
        let marker = |kind: &str| line.strip_prefix(kind).and_then(|l| l.strip_suffix("-----"));
        if let Some(label) = marker("-----BEGIN ") {
            if open.is_some() {
                return Err(Malformed("a PEM block begins inside another"));
            }
            open = Some((label, Zeroizing::new(String::new())));
        } else if let Some(label) = marker("-----END ") {
            let (began, b64) = open.take().filter(|(l, _)| *l == label).ok_or(Malformed("a PEM block ends that did not begin"))?;
            let bytes = STANDARD.decode(b64.as_bytes()).map_err(|_| Malformed("a PEM block is not base64"))?;
            out.push((began, Zeroizing::new(bytes)));
        } else if let Some((_, b64)) = &mut open {
            b64.push_str(line);
        }
    }
    if open.is_some() {
        return Err(Malformed("a PEM block has no END line"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> PairKey {
        PairKey::from_seeds(SigningKey::from_bytes(&[7; 32]), Zeroizing::new([9; 32])).unwrap()
    }

    #[test]
    fn a_key_file_reads_back_as_the_pair_it_was_written_from() {
        let pem = key().to_pem().unwrap();
        assert_eq!(pem.matches("-----BEGIN ").count(), 2);
        let back = PairKey::parse(pem.as_bytes()).unwrap();
        assert_eq!(back.secret().public(), key().secret().public());
        assert_eq!(PairKey::parse(pem.replace('\n', "\r\n").as_bytes()).unwrap().secret().public(), key().secret().public(), "CRLF");
        assert!(!format!("{back:?}").contains(&STANDARD.encode([9u8; 32])), "Debug prints no private byte");
    }

    #[test]
    fn a_2x_key_and_every_other_form_is_refused_by_name() {
        let pem = key().to_pem().unwrap();
        let (one, two) = pem.split_at(pem.find(&format!("-----BEGIN {SEED_LABEL}")).unwrap());
        assert_eq!(PairKey::parse(&[7; 32]).unwrap_err(), KeyFileError::RawKey);
        assert_eq!(PairKey::parse(one.as_bytes()).unwrap_err(), KeyFileError::NoSeed);
        let short = two.replace(&STANDARD.encode([9u8; 32]), &STANDARD.encode([9u8; 31]));
        for (what, text) in [
            ("nothing", String::new()),
            ("the seed alone", two.to_string()),
            ("the blocks the other way round", format!("{two}{one}")),
            ("a third block", format!("{one}{two}{two}")),
            ("a short seed", format!("{one}{short}")),
            ("a block with no end", pem.trim_end().trim_end_matches('-').to_string()),
            ("another label", pem.replace("ML-DSA-65", "ML-DSA-44")),
        ] {
            assert!(matches!(PairKey::parse(text.as_bytes()), Err(KeyFileError::Malformed(_))), "{what}");
        }
    }
}
