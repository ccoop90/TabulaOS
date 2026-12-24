//! Experimental Remus session building block. Not a complete or reviewed protocol.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use snow::params::DHChoice;
use snow::resolvers::{CryptoResolver, DefaultResolver};
use snow::{Builder, HandshakeState, TransportState};
use std::fmt;
use zeroize::Zeroizing;

const PATTERN: &str = "Noise_IK_25519_ChaChaPoly_SHA256";
const PROLOGUE: &[u8] = b"Tabula Remus experimental session v0";
const RELAY_AUTH_CONTEXT: &[u8] = b"tabula-remus-auto-auth-v1";
const CALL_ALERT_CONTEXT: &[u8] = b"tabula-remus-transient-call-token-v1";
const MAX_MESSAGE: usize = 65_535;
const TAG_SIZE: usize = 16;

pub mod offline;

#[derive(Debug)]
pub enum Error {
    Noise(snow::Error),
    PeerMismatch,
    UnexpectedHandshakePayload,
    MessageTooLarge,
    Closed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Noise(error) => write!(f, "Noise session error: {error}"),
            Self::PeerMismatch => write!(f, "Peer identity does not match the trusted key"),
            Self::UnexpectedHandshakePayload => write!(f, "Handshake payloads are not supported"),
            Self::MessageTooLarge => write!(f, "Message exceeds the Noise size limit"),
            Self::Closed => write!(f, "Session is closed"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Noise(error) => Some(error),
            _ => None,
        }
    }
}

impl From<snow::Error> for Error {
    fn from(error: snow::Error) -> Self {
        Self::Noise(error)
    }
}

/// A test identity. Secure persistence and contact verification are the caller's responsibility.
pub struct Identity {
    private: Zeroizing<Vec<u8>>,
    public: [u8; 32],
}

impl Identity {
    pub fn generate() -> Result<Self, Error> {
        let pair = Builder::new(PATTERN.parse()?).generate_keypair()?;
        let private = Zeroizing::new(pair.private);
        let public = pair.public.try_into().map_err(|_| snow::Error::Input)?;
        Ok(Self { private, public })
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.public
    }

    pub fn agree(&self, peer: [u8; 32]) -> Result<[u8; 32], Error> {
        let mut dh = DefaultResolver
            .resolve_dh(&DHChoice::Curve25519)
            .ok_or(snow::Error::Input)?;
        dh.set(&self.private);
        let mut shared = [0; 32];
        let result = dh.dh(&peer, &mut shared);
        dh.set(&[0; 32]);
        result?;
        if shared.iter().fold(0, |acc, byte| acc | byte) == 0 {
            return Err(snow::Error::Dh.into());
        }
        Ok(shared)
    }

    /// Respond to the automatic relay's challenge for a contact or TURN request.
    pub fn relay_auth_proof(
        &self,
        ephemeral: [u8; 32],
        nonce: [u8; 32],
        target: [u8; 32],
    ) -> Result<[u8; 32], Error> {
        let shared = Zeroizing::new(self.agree(ephemeral)?);
        let mut mac =
            Hmac::<Sha256>::new_from_slice(shared.as_ref()).map_err(|_| snow::Error::Input)?;
        mac.update(RELAY_AUTH_CONTEXT);
        mac.update(&ephemeral);
        mac.update(&nonce);
        mac.update(&self.public);
        mac.update(&target);
        Ok(mac.finalize().into_bytes().into())
    }

    /// Derive a registration-specific token without exposing the contact identity to the relay.
    pub fn call_alert_token(
        &self,
        peer: [u8; 32],
        salt: [u8; 32],
        caller: bool,
    ) -> Result<[u8; 32], Error> {
        if self.public == peer {
            return Err(snow::Error::Input.into());
        }
        let shared = Zeroizing::new(self.agree(peer)?);
        let mut mac =
            Hmac::<Sha256>::new_from_slice(shared.as_ref()).map_err(|_| snow::Error::Input)?;
        mac.update(CALL_ALERT_CONTEXT);
        mac.update(&salt);
        if caller {
            mac.update(&self.public);
            mac.update(&peer);
        } else {
            mac.update(&peer);
            mac.update(&self.public);
        }
        Ok(mac.finalize().into_bytes().into())
    }

    pub fn from_private_key(private: Vec<u8>) -> Result<Self, Error> {
        let private = Zeroizing::new(private);
        if private.len() != 32 {
            return Err(snow::Error::Input.into());
        }
        let mut dh = DefaultResolver
            .resolve_dh(&DHChoice::Curve25519)
            .ok_or(snow::Error::Input)?;
        dh.set(&private);
        let public = dh.pubkey().try_into().map_err(|_| snow::Error::Input)?;
        dh.set(&[0; 32]);
        Ok(Self { private, public })
    }
}

/// Both sides must obtain and verify each other's public key out of band.
pub struct Handshake {
    state: Option<HandshakeState>,
    expected_peer: [u8; 32],
}

impl Handshake {
    pub fn initiator(identity: &Identity, expected_peer: [u8; 32]) -> Result<Self, Error> {
        let state = Builder::new(PATTERN.parse()?)
            .prologue(PROLOGUE)?
            .local_private_key(&identity.private)?
            .remote_public_key(&expected_peer)?
            .build_initiator()?;
        Ok(Self {
            state: Some(state),
            expected_peer,
        })
    }

    pub fn responder(identity: &Identity, expected_peer: [u8; 32]) -> Result<Self, Error> {
        let state = Builder::new(PATTERN.parse()?)
            .prologue(PROLOGUE)?
            .local_private_key(&identity.private)?
            .build_responder()?;
        Ok(Self {
            state: Some(state),
            expected_peer,
        })
    }

    pub fn write(&mut self) -> Result<Vec<u8>, Error> {
        let mut state = self.state.take().ok_or(Error::Closed)?;
        let mut output = vec![0; MAX_MESSAGE];
        let len = state.write_message(&[], &mut output)?;
        output.truncate(len);
        self.state = Some(state);
        Ok(output)
    }

    pub fn read(&mut self, message: &[u8]) -> Result<(), Error> {
        let mut state = self.state.take().ok_or(Error::Closed)?;
        if message.len() > MAX_MESSAGE {
            return Err(Error::MessageTooLarge);
        }
        let mut payload = vec![0; MAX_MESSAGE];
        let len = state.read_message(message, &mut payload)?;
        if len != 0 {
            return Err(Error::UnexpectedHandshakePayload);
        }
        if let Some(peer) = state.get_remote_static() {
            if peer != self.expected_peer {
                return Err(Error::PeerMismatch);
            }
        }
        self.state = Some(state);
        Ok(())
    }

    pub fn finish(self) -> Result<Session, Error> {
        let state = self.state.ok_or(Error::Closed)?;
        if state.get_remote_static() != Some(self.expected_peer.as_slice()) {
            return Err(Error::PeerMismatch);
        }
        Ok(Session {
            state: Some(state.into_transport_mode()?),
        })
    }
}

/// Ordered, reliable transport is required; any cryptographic error closes the session.
pub struct Session {
    state: Option<TransportState>,
}

impl Session {
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        if plaintext.len() > MAX_MESSAGE - TAG_SIZE {
            return Err(Error::MessageTooLarge);
        }
        let mut state = self.state.take().ok_or(Error::Closed)?;
        let mut ciphertext = vec![0; plaintext.len() + TAG_SIZE];
        let len = state.write_message(plaintext, &mut ciphertext)?;
        ciphertext.truncate(len);
        self.state = Some(state);
        Ok(ciphertext)
    }

    pub fn decrypt(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, Error> {
        let mut state = self.state.take().ok_or(Error::Closed)?;
        if ciphertext.len() > MAX_MESSAGE {
            return Err(Error::MessageTooLarge);
        }
        let mut plaintext = vec![0; ciphertext.len()];
        let len = state.read_message(ciphertext, &mut plaintext)?;
        plaintext.truncate(len);
        self.state = Some(state);
        Ok(plaintext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected() -> (Session, Session) {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        let mut a = Handshake::initiator(&alice, bob.public_key()).unwrap();
        let mut b = Handshake::responder(&bob, alice.public_key()).unwrap();
        b.read(&a.write().unwrap()).unwrap();
        a.read(&b.write().unwrap()).unwrap();
        (a.finish().unwrap(), b.finish().unwrap())
    }

    #[test]
    fn restored_identity_keeps_public_key_and_rejects_bad_key_lengths() {
        let identity = Identity::generate().unwrap();
        let restored = Identity::from_private_key(identity.private.to_vec()).unwrap();
        assert_eq!(identity.public_key(), restored.public_key());
        assert!(Identity::from_private_key(vec![0; 31]).is_err());
        assert!(Identity::from_private_key(vec![0; 33]).is_err());
        let mut a = Handshake::initiator(&restored, identity.public_key()).unwrap();
        let mut b = Handshake::responder(&identity, restored.public_key()).unwrap();
        b.read(&a.write().unwrap()).unwrap();
        a.read(&b.write().unwrap()).unwrap();
        let mut sender = a.finish().unwrap();
        let mut receiver = b.finish().unwrap();
        assert_eq!(
            receiver
                .decrypt(&sender.encrypt(b"restored").unwrap())
                .unwrap(),
            b"restored"
        );
    }

    #[test]
    fn identity_agreement_is_symmetric_and_rejects_low_order_points() {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        assert_eq!(
            alice.agree(bob.public_key()).unwrap(),
            bob.agree(alice.public_key()).unwrap()
        );
        assert!(alice.agree([0; 32]).is_err());
    }

    #[test]
    fn relay_proof_matches_existing_protocol_and_binds_the_challenge() {
        let identity = Identity::from_private_key((0..32).collect()).unwrap();
        let server = Identity::from_private_key((32..64).collect()).unwrap();
        let nonce = std::array::from_fn(|i| i as u8 + 64);
        let target = std::array::from_fn(|i| i as u8 + 96);
        let proof = identity
            .relay_auth_proof(server.public_key(), nonce, target)
            .unwrap();
        assert_eq!(
            proof,
            [
                0x61, 0x06, 0x66, 0x27, 0xc5, 0xbd, 0xc5, 0x34, 0x3e, 0x69, 0x2e, 0xe6, 0x7d, 0x3c,
                0xdb, 0x14, 0x42, 0x31, 0x68, 0xa7, 0x0b, 0x08, 0xa0, 0x56, 0x72, 0x7e, 0x72, 0x20,
                0x19, 0xc1, 0x85, 0xb5,
            ]
        );
        let mut changed_nonce = nonce;
        changed_nonce[0] ^= 1;
        assert_ne!(
            proof,
            identity
                .relay_auth_proof(server.public_key(), changed_nonce, target)
                .unwrap()
        );
        assert_ne!(
            proof,
            identity
                .relay_auth_proof(server.public_key(), nonce, [0; 32])
                .unwrap()
        );
        assert!(identity.relay_auth_proof([0; 32], nonce, target).is_err());
    }

    #[test]
    fn call_tokens_bind_contact_direction_and_registration() {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        let stranger = Identity::generate().unwrap();
        let salt = [42; 32];
        let token = alice
            .call_alert_token(bob.public_key(), salt, true)
            .unwrap();
        assert_eq!(
            token,
            bob.call_alert_token(alice.public_key(), salt, false)
                .unwrap()
        );
        assert_ne!(
            token,
            bob.call_alert_token(alice.public_key(), salt, true)
                .unwrap()
        );
        assert_ne!(
            token,
            alice
                .call_alert_token(bob.public_key(), [43; 32], true)
                .unwrap()
        );
        assert_ne!(
            token,
            stranger
                .call_alert_token(bob.public_key(), salt, true)
                .unwrap()
        );
        assert!(alice.call_alert_token([0; 32], salt, true).is_err());
        assert!(alice
            .call_alert_token(alice.public_key(), salt, true)
            .is_err());
    }

    #[test]
    fn verified_peers_exchange_messages_in_both_directions() {
        let (mut alice, mut bob) = connected();
        let message = alice.encrypt(b"hello Bob").unwrap();
        assert_ne!(message, b"hello Bob");
        assert_eq!(bob.decrypt(&message).unwrap(), b"hello Bob");
        let reply = bob.encrypt(b"hello Alice").unwrap();
        assert_eq!(alice.decrypt(&reply).unwrap(), b"hello Alice");
    }

    #[test]
    fn rejects_untrusted_peer_and_closes_handshake() {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        let stranger = Identity::generate().unwrap();
        let mut a = Handshake::initiator(&alice, bob.public_key()).unwrap();
        let mut b = Handshake::responder(&bob, stranger.public_key()).unwrap();
        assert!(matches!(
            b.read(&a.write().unwrap()),
            Err(Error::PeerMismatch)
        ));
        assert!(matches!(b.write(), Err(Error::Closed)));
    }

    #[test]
    fn wrong_responder_key_and_incomplete_handshakes_cannot_open_sessions() {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        let stranger = Identity::generate().unwrap();

        let unfinished = Handshake::initiator(&alice, bob.public_key()).unwrap();
        assert!(unfinished.finish().is_err());

        let mut a = Handshake::initiator(&alice, stranger.public_key()).unwrap();
        let mut b = Handshake::responder(&bob, alice.public_key()).unwrap();
        assert!(matches!(b.read(&a.write().unwrap()), Err(Error::Noise(_))));
        assert!(matches!(b.write(), Err(Error::Closed)));
    }

    #[test]
    fn rejects_handshake_payloads_before_session_establishment() {
        let alice = Identity::generate().unwrap();
        let bob = Identity::generate().unwrap();
        let mut sender = Builder::new(PATTERN.parse().unwrap())
            .prologue(PROLOGUE)
            .unwrap()
            .local_private_key(&alice.private)
            .unwrap()
            .remote_public_key(&bob.public)
            .unwrap()
            .build_initiator()
            .unwrap();
        let mut wire = vec![0; MAX_MESSAGE];
        let len = sender.write_message(b"unexpected", &mut wire).unwrap();
        let mut receiver = Handshake::responder(&bob, alice.public_key()).unwrap();
        assert!(matches!(
            receiver.read(&wire[..len]),
            Err(Error::UnexpectedHandshakePayload)
        ));
        assert!(matches!(receiver.write(), Err(Error::Closed)));
    }

    #[test]
    fn rejects_tampering_and_replays_without_continuing() {
        let (mut alice, mut bob) = connected();
        let message = alice.encrypt(b"private").unwrap();
        let mut modified = message.clone();
        modified[0] ^= 1;
        assert!(matches!(bob.decrypt(&modified), Err(Error::Noise(_))));
        assert!(matches!(bob.decrypt(&message), Err(Error::Closed)));

        let (mut alice, mut bob) = connected();
        let message = alice.encrypt(b"private").unwrap();
        bob.decrypt(&message).unwrap();
        assert!(matches!(bob.decrypt(&message), Err(Error::Noise(_))));
        assert!(matches!(bob.decrypt(&message), Err(Error::Closed)));
    }

    #[test]
    fn enforces_noise_message_size_limit() {
        let (mut alice, mut bob) = connected();
        let max = vec![42; MAX_MESSAGE - TAG_SIZE];
        let message = alice.encrypt(&max).unwrap();
        assert_eq!(message.len(), MAX_MESSAGE);
        assert_eq!(bob.decrypt(&message).unwrap(), max);
        assert!(matches!(
            alice.encrypt(&vec![0; MAX_MESSAGE - TAG_SIZE + 1]),
            Err(Error::MessageTooLarge)
        ));
        let next = alice.encrypt(b"still usable").unwrap();
        assert_eq!(bob.decrypt(&next).unwrap(), b"still usable");
    }
}
