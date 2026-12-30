//! Experimental one-pass encrypted envelopes, not a complete delivery protocol.
//!
//! Envelopes do not prevent replay. Callers must authenticate contacts and
//! persistently deduplicate messages before displaying or acknowledging them.
//! Compromise of a recipient's identity key can expose previously recorded
//! envelopes; this construction does not provide recipient forward secrecy.

use super::{Builder, Error, Identity, PATTERN};
use zeroize::Zeroizing;

const PROLOGUE: &[u8] = b"Tabula Remus experimental offline envelope v1";
const OVERHEAD: usize = 96;
pub const MAX_PLAINTEXT: usize = 16_384;
pub const MAX_CIPHERTEXT: usize = MAX_PLAINTEXT + OVERHEAD;

/// Encrypt an envelope to a previously verified recipient.
pub fn seal(sender: &Identity, recipient: [u8; 32], plaintext: &[u8]) -> Result<Vec<u8>, Error> {
    if plaintext.len() > MAX_PLAINTEXT {
        return Err(Error::MessageTooLarge);
    }
    // Only refuses a weak key; the handshake derives its own secrets.
    let _shared = Zeroizing::new(sender.agree(recipient)?);
    let mut handshake = Builder::new(PATTERN.parse()?)
        .prologue(PROLOGUE)?
        .local_private_key(&sender.private)?
        .remote_public_key(&recipient)?
        .build_initiator()?;
    let mut ciphertext = vec![0; plaintext.len() + OVERHEAD];
    let len = handshake.write_message(plaintext, &mut ciphertext)?;
    ciphertext.truncate(len);
    Ok(ciphertext)
}

/// Decrypt an envelope only if it was authenticated by the expected sender.
///
/// Successful decryption does not establish freshness or prevent duplicates.
pub fn open(
    recipient: &Identity,
    expected_sender: [u8; 32],
    ciphertext: &[u8],
) -> Result<Vec<u8>, Error> {
    if ciphertext.len() > MAX_CIPHERTEXT {
        return Err(Error::MessageTooLarge);
    }
    if ciphertext.len() < OVERHEAD {
        return Err(snow::Error::Input.into());
    }
    // Only refuses a weak key; the handshake derives its own secrets.
    let _shared = Zeroizing::new(recipient.agree(expected_sender)?);
    let mut handshake = Builder::new(PATTERN.parse()?)
        .prologue(PROLOGUE)?
        .local_private_key(&recipient.private)?
        .build_responder()?;
    let mut plaintext = Zeroizing::new(vec![0; ciphertext.len() - OVERHEAD]);
    let len = handshake.read_message(ciphertext, &mut plaintext)?;
    if handshake.get_remote_static() != Some(expected_sender.as_slice()) {
        return Err(Error::PeerMismatch);
    }
    Ok(plaintext[..len].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticated_envelopes_work_without_a_live_session() {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        let first = seal(&alice, bob.public_key(), b"offline message").unwrap();
        let second = seal(&alice, bob.public_key(), b"offline message").unwrap();
        assert_ne!(first, second);
        assert_eq!(
            open(&bob, alice.public_key(), &first).unwrap(),
            b"offline message"
        );
        let reply = seal(&bob, alice.public_key(), b"reply").unwrap();
        assert_eq!(open(&alice, bob.public_key(), &reply).unwrap(), b"reply");
        let empty = seal(&alice, bob.public_key(), b"").unwrap();
        assert_eq!(open(&bob, alice.public_key(), &empty).unwrap(), b"");
    }

    #[test]
    fn rejects_tampering_and_untrusted_identities() {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        let stranger = Identity::generate().unwrap();
        let message = seal(&alice, bob.public_key(), b"private").unwrap();
        assert!(matches!(
            open(&bob, stranger.public_key(), &message),
            Err(Error::PeerMismatch)
        ));
        assert!(open(&stranger, alice.public_key(), &message).is_err());
        assert!(open(&bob, [0; 32], &message).is_err());
        for index in [0, 32, message.len() - 1] {
            let mut modified = message.clone();
            modified[index] ^= 1;
            assert!(open(&bob, alice.public_key(), &modified).is_err());
        }
        assert!(open(&bob, alice.public_key(), &message[..message.len() - 1]).is_err());
        assert!(seal(&alice, [0; 32], b"private").is_err());
    }

    #[test]
    fn bounds_and_domain_separation_are_enforced() {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        let max = vec![42; MAX_PLAINTEXT];
        let message = seal(&alice, bob.public_key(), &max).unwrap();
        assert_eq!(message.len(), MAX_PLAINTEXT + OVERHEAD);
        assert_eq!(open(&bob, alice.public_key(), &message).unwrap(), max);
        assert!(matches!(
            seal(&alice, bob.public_key(), &vec![0; MAX_PLAINTEXT + 1]),
            Err(Error::MessageTooLarge)
        ));
        assert!(matches!(
            open(
                &bob,
                alice.public_key(),
                &vec![0; MAX_PLAINTEXT + OVERHEAD + 1]
            ),
            Err(Error::MessageTooLarge)
        ));
        let mut live = super::super::Handshake::responder(&bob, alice.public_key()).unwrap();
        assert!(live.read(&message).is_err());
    }
}
