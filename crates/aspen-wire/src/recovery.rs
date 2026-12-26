//! The recovery key of a backup (docs/BACKUP.md). Its owner, a person or an
//! organization, keeps it. A node holds only the public half: it can seal a
//! backup and can't open one.

use anyhow::{anyhow, bail, Result};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use sha2::Digest as _;
use x25519_dalek::{PublicKey, StaticSecret};

/// Letters and digits that aren't mistaken for one another on paper: no I,
/// L, O, or U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 32 bytes of key and 3 of checksum, 5 bits to a character.
const CHARS: usize = 56;
const GROUP: usize = 4;

/// A sealed key: the sender's public half, then the key and its tag.
pub const SEALED: usize = 32 + 32 + 16;

pub struct RecoveryKey(StaticSecret);

/// The half a node keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RecoveryPublic([u8; 32]);

fn checksum(secret: &[u8; 32]) -> [u8; 3] {
    let mut h = sha2::Sha256::new();
    h.update(b"aspen-recovery-key-v1\0");
    h.update(secret);
    let d = h.finalize();
    [d[0], d[1], d[2]]
}

fn cipher(shared: &[u8; 32], sender: &[u8; 32], to: &[u8; 32]) -> XChaCha20Poly1305 {
    let mut h = sha2::Sha256::new();
    h.update(b"aspen-backup-seal-v1\0");
    h.update(shared);
    h.update(sender);
    h.update(to);
    let key: [u8; 32] = h.finalize().into();
    XChaCha20Poly1305::new(&key.into())
}

impl RecoveryKey {
    pub fn create() -> Self {
        Self(StaticSecret::from(crate::random::<32>()))
    }

    pub fn public(&self) -> RecoveryPublic {
        RecoveryPublic(PublicKey::from(&self.0).to_bytes())
    }

    /// The key as its owner writes it down: 14 groups of 4.
    pub fn text(&self) -> String {
        let secret = self.0.to_bytes();
        let mut bytes = secret.to_vec();
        bytes.extend(checksum(&secret));
        let mut out = String::new();
        let (mut acc, mut bits, mut n) = (0u32, 0, 0);
        for b in bytes {
            acc = (acc << 8) | b as u32;
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                if n > 0 && n % GROUP == 0 {
                    out.push('-');
                }
                out.push(ALPHABET[(acc >> bits) as usize & 31] as char);
                n += 1;
            }
        }
        out
    }

    /// Read a key back. Case, spaces, and dashes don't matter, and letters
    /// that look like a digit count as it.
    pub fn parse(text: &str) -> Result<Self> {
        let mut bytes = Vec::with_capacity(35);
        let (mut acc, mut bits, mut n) = (0u32, 0, 0);
        for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let v = ALPHABET
                .iter()
                .position(|a| *a as char == c)
                .ok_or_else(|| anyhow!("a recovery key has no {c:?} in it"))?;
            acc = (acc << 5) | v as u32;
            bits += 5;
            n += 1;
            if bits >= 8 {
                bits -= 8;
                bytes.push((acc >> bits) as u8);
            }
        }
        if n != CHARS {
            bail!("a recovery key has {CHARS} letters and digits, and this has {n}");
        }
        let secret: [u8; 32] = bytes[..32].try_into()?;
        if bytes[32..] != checksum(&secret) {
            bail!("this isn't a recovery key, or a letter in it is wrong");
        }
        Ok(Self(StaticSecret::from(secret)))
    }

    /// Open what `RecoveryPublic::seal` made for this key.
    pub fn open(&self, sealed: &[u8], about: &[u8]) -> Result<[u8; 32]> {
        if sealed.len() != SEALED {
            bail!("a sealed key has the wrong length");
        }
        let sender: [u8; 32] = sealed[..32].try_into()?;
        let shared = self.0.diffie_hellman(&PublicKey::from(sender));
        let key = cipher(shared.as_bytes(), &sender, &self.public().0)
            .decrypt(
                &XNonce::from([0u8; 24]),
                Payload {
                    msg: &sealed[32..],
                    aad: about,
                },
            )
            .map_err(|_| anyhow!("this recovery key doesn't open this backup"))?;
        key.try_into()
            .map_err(|_| anyhow!("a sealed key is damaged"))
    }
}

impl RecoveryPublic {
    pub fn from_bytes(b: &[u8]) -> Result<Self> {
        Ok(Self(b.try_into().map_err(|_| {
            anyhow!("the public half of a recovery key is 32 bytes")
        })?))
    }

    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Which key this is, for people to compare. It tells nothing about the
    /// key itself.
    pub fn id(&self) -> String {
        crate::identity::key_fingerprint(&self.0)
    }

    /// Seal a key so that only the recovery key opens it. `about` ties it to
    /// the file it's for. The sender's half is new each time, so the zero
    /// nonce is used once.
    pub fn seal(&self, key: &[u8; 32], about: &[u8]) -> Result<Vec<u8>> {
        let mine = StaticSecret::from(crate::random::<32>());
        let sender = PublicKey::from(&mine).to_bytes();
        let shared = mine.diffie_hellman(&PublicKey::from(self.0));
        if !shared.was_contributory() {
            bail!("the public half of the recovery key isn't usable");
        }
        let mut out = sender.to_vec();
        out.extend(
            cipher(shared.as_bytes(), &sender, &self.0)
                .encrypt(
                    &XNonce::from([0u8; 24]),
                    Payload {
                        msg: key,
                        aad: about,
                    },
                )
                .map_err(|_| anyhow!("sealing failed"))?,
        );
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_survives_paper() {
        let k = RecoveryKey::create();
        let t = k.text();
        assert_eq!(t.len(), CHARS + CHARS / GROUP - 1);
        let sloppy = t
            .to_lowercase()
            .replace('-', " ")
            .replace('0', "o")
            .replace('1', "l");
        assert!(RecoveryKey::parse(&sloppy).unwrap().public() == k.public());

        // One wrong letter, or a missing one, is noticed.
        let mut wrong: Vec<char> = t.chars().collect();
        wrong[7] = if wrong[7] == 'A' { 'B' } else { 'A' };
        assert!(RecoveryKey::parse(&wrong.iter().collect::<String>()).is_err());
        assert!(RecoveryKey::parse(&t[1..]).is_err());
        assert!(RecoveryKey::parse("").is_err());
        assert!(RecoveryKey::parse(&format!("{t}A")).is_err());
    }

    /// The console writes keys too: ui/src/recoveryKey.test.ts has the same one.
    #[test]
    fn the_console_writes_the_same() {
        let secret: [u8; 32] = std::array::from_fn(|i| i as u8 + 1);
        let k = RecoveryKey(StaticSecret::from(secret));
        assert_eq!(
            k.text(),
            "0410-6105-0R3G-G28A-1C60-T3GF-208H-44RM-2MB1-E60S-38DH-R78Y-3WG6-B8GJ"
        );
        use base64::Engine as _;
        let public = base64::engine::general_purpose::STANDARD.encode(k.public().bytes());
        assert_eq!(public, "B6N8vBQgk8i3VdwbEOhstCY3StFqqFPtC9/AsrhtHHw=");
    }

    #[test]
    fn only_the_recovery_key_opens() {
        let (k, other) = (RecoveryKey::create(), RecoveryKey::create());
        let sealed = k.public().seal(&[7; 32], b"pack-1").unwrap();
        assert_eq!(sealed.len(), SEALED);
        assert_eq!(k.open(&sealed, b"pack-1").unwrap(), [7; 32]);
        assert!(k.open(&sealed, b"pack-2").is_err());
        assert!(other.open(&sealed, b"pack-1").is_err());
        assert!(k.open(&sealed[1..], b"pack-1").is_err());
        let mut bad = sealed.clone();
        bad[40] ^= 1;
        assert!(k.open(&bad, b"pack-1").is_err());
    }
}
