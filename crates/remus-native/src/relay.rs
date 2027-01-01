//! Authentication and pairing protocol for the automatic Remus relay.

use crate::{Identity, Role};
use std::io::{self, Read, Write};
use zeroize::Zeroizing;

/// Credentials returned by the relay for its associated TURN server.
pub struct TurnCredentials {
    pub username: Zeroizing<String>,
    pub password: Zeroizing<String>,
}

/// Authenticate and wait for a contact to pair.
///
/// The caller must provide an already established TLS connection with certificate
/// and hostname verification, and impose suitable I/O timeouts. This function
/// does not establish TLS or authenticate the relay itself.
pub fn pair(
    stream: &mut (impl Read + Write),
    identity: &Identity,
    peer: [u8; 32],
) -> io::Result<(Role, TurnCredentials)> {
    let own = identity.public_key();
    let role = match own.cmp(&peer) {
        std::cmp::Ordering::Less => Role::Initiator,
        std::cmp::Ordering::Greater => Role::Responder,
        std::cmp::Ordering::Equal => return Err(invalid("Cannot relay to the same identity")),
    };
    if peer == [0; 32] {
        return Err(invalid("Invalid contact identity"));
    }

    authenticate(stream, identity, b"TRLY3", peer)?;

    let mut status = [0; 1];
    stream.read_exact(&mut status)?;
    if status[0] != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Relay rejected the connection",
        ));
    }
    let username = read_credential(stream)?;
    let password = read_credential(stream)?;
    Ok((role, TurnCredentials { username, password }))
}

/// Tell the relay what is wanted, and prove that this identity asks for it.
pub(crate) fn authenticate(
    stream: &mut (impl Read + Write),
    identity: &Identity,
    request: &[u8; 5],
    target: [u8; 32],
) -> io::Result<()> {
    stream.write_all(request)?;
    stream.write_all(&identity.public_key())?;
    stream.write_all(&target)?;
    stream.flush()?;

    let mut ephemeral = [0; 32];
    let mut nonce = [0; 32];
    stream.read_exact(&mut ephemeral)?;
    stream.read_exact(&mut nonce)?;
    let proof = Zeroizing::new(
        identity
            .relay_auth_proof(ephemeral, nonce, target)
            .map_err(|_| invalid("Invalid relay authentication challenge"))?,
    );
    stream.write_all(proof.as_ref())?;
    stream.flush()
}

fn read_credential(stream: &mut impl Read) -> io::Result<Zeroizing<String>> {
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    let length = usize::from(u16::from_be_bytes(length));
    if !(1..=256).contains(&length) {
        return Err(invalid("Invalid TURN credential length"));
    }
    let mut bytes = Zeroizing::new(vec![0; length]);
    stream.read_exact(&mut bytes)?;
    if !bytes.iter().all(u8::is_ascii_graphic) {
        return Err(invalid("Invalid TURN credential"));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid("Invalid TURN credential"))?;
    Ok(Zeroizing::new(text.to_owned()))
}

pub(crate) fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::thread;
    use std::time::Duration;

    fn identity(seed: u8) -> Identity {
        let mut private = vec![0; 32];
        private[0] = seed;
        Identity::from_private_key(private).unwrap()
    }

    #[test]
    fn pairs_and_reads_credentials_without_consuming_session_data() {
        let client = identity(3);
        let peer = identity(9).public_key();
        let server = identity(7);
        let (mut client_stream, mut server_stream) = UnixStream::pair().unwrap();
        client_stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let public = client.public_key();
        let expected = client
            .relay_auth_proof(server.public_key(), [8; 32], peer)
            .unwrap();
        let worker = thread::spawn(move || {
            let mut hello = [0; 69];
            server_stream.read_exact(&mut hello).unwrap();
            assert_eq!(&hello[..5], b"TRLY3");
            assert_eq!(&hello[5..37], &public);
            assert_eq!(&hello[37..], &peer);
            server_stream.write_all(&server.public_key()).unwrap();
            server_stream.write_all(&[8; 32]).unwrap();
            let mut proof = [0; 32];
            server_stream.read_exact(&mut proof).unwrap();
            assert_eq!(proof, expected);
            server_stream
                .write_all(b"\x01\x00\x04user\x00\x04passNEXT")
                .unwrap();
        });
        let (role, credentials) = pair(&mut client_stream, &client, peer).unwrap();
        assert_eq!(
            role,
            if public < peer {
                Role::Initiator
            } else {
                Role::Responder
            }
        );
        assert_eq!(credentials.username.as_str(), "user");
        assert_eq!(credentials.password.as_str(), "pass");
        let mut next = [0; 4];
        client_stream.read_exact(&mut next).unwrap();
        assert_eq!(&next, b"NEXT");
        worker.join().unwrap();
    }

    #[test]
    fn rejects_invalid_credentials_and_unpaired_identity() {
        for bytes in [&b"\x00\x00"[..], &b"\x01\x01"[..], &b"\x00\x01\x00"[..]] {
            assert_eq!(
                read_credential(&mut bytes.as_ref()).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        let client = identity(3);
        let (mut stream, _) = UnixStream::pair().unwrap();
        assert_eq!(
            pair(&mut stream, &client, client.public_key())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            pair(&mut stream, &client, [0; 32]).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn rejects_invalid_challenge_and_server_rejection() {
        for invalid_challenge in [true, false] {
            let client = identity(3);
            let peer = identity(9).public_key();
            let server = identity(7);
            let (mut client_stream, mut server_stream) = UnixStream::pair().unwrap();
            client_stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let worker = thread::spawn(move || {
                let mut hello = [0; 69];
                server_stream.read_exact(&mut hello).unwrap();
                let ephemeral = if invalid_challenge {
                    [0; 32]
                } else {
                    server.public_key()
                };
                server_stream.write_all(&ephemeral).unwrap();
                server_stream.write_all(&[8; 32]).unwrap();
                if !invalid_challenge {
                    let mut proof = [0; 32];
                    server_stream.read_exact(&mut proof).unwrap();
                    server_stream.write_all(&[0]).unwrap();
                }
            });
            let error = pair(&mut client_stream, &client, peer).err().unwrap();
            assert_eq!(
                error.kind(),
                if invalid_challenge {
                    io::ErrorKind::InvalidData
                } else {
                    io::ErrorKind::PermissionDenied
                }
            );
            worker.join().unwrap();
        }
    }
}
