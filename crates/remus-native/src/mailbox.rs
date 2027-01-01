//! The mailbox of a Remus relay, which keeps sealed items for a contact who is away.
//!
//! This is the protocol that Remus for Android speaks. Each request needs a connection of its own.
//! The relay learns who writes to whom and when, and which contacts may write; it cannot read or
//! forge the items, which are sealed with `remus_core::offline` before they come here.

use crate::relay::{authenticate, invalid};
use crate::Identity;
use remus_core::offline::MAX_CIPHERTEXT;
use std::io::{self, Read, Write};

const REQUEST: &[u8; 5] = b"TMBX1";
const MIN_CIPHERTEXT: usize = 96;
/// How many items the relay gives at once. If it gave fewer, there are no more.
pub const BATCH: usize = 32;
/// How many contacts can be allowed to write.
pub const MAX_CONTACTS: usize = 256;

/// An item that waits for us.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub sender: [u8; 32],
    pub id: [u8; 16],
    /// When the relay got it, by its own clock, in milliseconds.
    pub created: u64,
    pub ciphertext: Vec<u8>,
}

/// Where the last batch ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cursor {
    pub created: u64,
    pub sender: [u8; 32],
    pub id: [u8; 16],
}

/// What is asked of the mailbox.
#[derive(Clone, Debug)]
pub enum Request<'a> {
    /// Leaves an item for a contact. The same item can be left again without harm.
    Put {
        recipient: [u8; 32],
        id: [u8; 16],
        ciphertext: &'a [u8],
    },
    /// Gets what waits for us after the cursor, the oldest first.
    Fetch(Option<Cursor>),
    /// Removes an item that we have.
    Acknowledge { sender: [u8; 32], id: [u8; 16] },
    /// Replaces the list of those who may leave something for us.
    SetContacts(&'a [[u8; 32]]),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Answer {
    Done(Vec<Entry>),
    /// The relay keeps nothing for anybody.
    NoMailbox,
    /// Too much waits for the contact or comes from us.
    Full,
    /// Another item with this ID is there.
    Conflict,
    /// The relay has passed on as much as it may for today.
    Busy,
    /// The contact has not named us to this relay, at least not yet.
    NotAllowed,
}

/// Ask for one thing.
///
/// The caller must provide an already established TLS connection with certificate
/// and hostname verification, and impose suitable I/O timeouts.
pub fn ask(
    stream: &mut (impl Read + Write),
    identity: &Identity,
    request: Request<'_>,
) -> io::Result<Answer> {
    let mut body = Vec::new();
    let mut target = [0; 32];
    match &request {
        Request::Put {
            recipient,
            id,
            ciphertext,
        } => {
            if *recipient == [0; 32] || *recipient == identity.public_key() {
                return Err(invalid("Invalid contact identity"));
            }
            if !(MIN_CIPHERTEXT..=MAX_CIPHERTEXT).contains(&ciphertext.len()) {
                return Err(invalid("Invalid mailbox item"));
            }
            target = *recipient;
            body.push(1);
            body.extend(id);
            body.extend((ciphertext.len() as u16).to_be_bytes());
            body.extend(*ciphertext);
        }
        Request::Fetch(None) => body.push(2),
        Request::Fetch(Some(after)) => {
            body.push(5);
            body.extend(after.created.to_be_bytes());
            body.extend(after.sender);
            body.extend(after.id);
        }
        Request::Acknowledge { sender, id } => {
            body.push(3);
            body.extend(sender);
            body.extend(id);
        }
        Request::SetContacts(contacts) => {
            if contacts.len() > MAX_CONTACTS {
                return Err(invalid("Too many mailbox contacts"));
            }
            body.push(4);
            body.extend((contacts.len() as u16).to_be_bytes());
            body.extend(contacts.iter().flatten());
        }
    }
    match authenticate(stream, identity, REQUEST, target) {
        // A relay that does not offer this closes the connection instead of answering.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::BrokenPipe
            ) =>
        {
            return Ok(Answer::NoMailbox)
        }
        result => result?,
    }
    stream.write_all(&body)?;
    stream.flush()?;
    match read_array::<1>(stream)?[0] {
        1 if matches!(request, Request::Fetch(_)) => Ok(Answer::Done(read_entries(stream)?)),
        1 => Ok(Answer::Done(Vec::new())),
        2 => Ok(Answer::Full),
        3 => Ok(Answer::Conflict),
        4 => Ok(Answer::Busy),
        5 => Ok(Answer::NotAllowed),
        _ => Err(invalid("The relay's mailbox gave an invalid answer")),
    }
}

fn read_entries(stream: &mut impl Read) -> io::Result<Vec<Entry>> {
    let count = usize::from(read_array::<1>(stream)?[0]);
    if count > BATCH {
        return Err(invalid("The relay's mailbox gave too many items"));
    }
    (0..count)
        .map(|_| {
            let sender = read_array(stream)?;
            let id = read_array(stream)?;
            let created = u64::from_be_bytes(read_array(stream)?);
            let length = usize::from(u16::from_be_bytes(read_array(stream)?));
            if created > i64::MAX as u64 || !(MIN_CIPHERTEXT..=MAX_CIPHERTEXT).contains(&length) {
                return Err(invalid("The relay's mailbox gave an invalid item"));
            }
            let mut ciphertext = vec![0; length];
            stream.read_exact(&mut ciphertext)?;
            Ok(Entry {
                sender,
                id,
                created,
                ciphertext,
            })
        })
        .collect()
}

fn read_array<const N: usize>(stream: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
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

    /// Lets a relay that checks the identity answer, and returns what it was asked after that.
    fn with_relay(
        answer: &[u8],
        size: usize,
        request: Request<'_>,
    ) -> (io::Result<Answer>, Vec<u8>) {
        let (client, server) = (identity(3), identity(7));
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        for stream in [&ours, &theirs] {
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
        }
        let (public, answer) = (client.public_key(), answer.to_vec());
        let worker = thread::spawn(move || {
            let hello: [u8; 69] = read_array(&mut theirs).unwrap();
            assert_eq!((&hello[..5], &hello[5..37]), (&REQUEST[..], &public[..]));
            let target: [u8; 32] = hello[37..].try_into().unwrap();
            theirs.write_all(&server.public_key()).unwrap();
            theirs.write_all(&[8; 32]).unwrap();
            let proof: [u8; 32] = read_array(&mut theirs).unwrap();
            let expected = identity(3)
                .relay_auth_proof(server.public_key(), [8; 32], target)
                .unwrap();
            assert_eq!(proof, expected);
            let mut asked = vec![0; size];
            theirs.read_exact(&mut asked).unwrap();
            theirs.write_all(&answer).unwrap();
            [&target[..], &asked].concat()
        });
        let result = ask(&mut ours, &client, request);
        (result, worker.join().unwrap())
    }

    fn entry(id: u8, length: usize) -> Vec<u8> {
        let mut bytes = [[9; 32].as_slice(), &[id; 16], &77u64.to_be_bytes()].concat();
        bytes.extend((length as u16).to_be_bytes());
        bytes.extend(vec![id; length]);
        bytes
    }

    #[test]
    fn leaves_an_item_for_a_contact() {
        let (recipient, ciphertext) = (identity(9).public_key(), [5; 100]);
        let put = Request::Put {
            recipient,
            id: [1; 16],
            ciphertext: &ciphertext,
        };
        let expected = [&recipient[..], &[1], &[1; 16], &[0, 100], &ciphertext].concat();
        for (status, answer) in [
            (1, Answer::Done(Vec::new())),
            (2, Answer::Full),
            (3, Answer::Conflict),
            (4, Answer::Busy),
            (5, Answer::NotAllowed),
        ] {
            let (result, asked) = with_relay(&[status], 119, put.clone());
            assert_eq!((result.unwrap(), asked), (answer, expected.clone()));
        }
        assert!(with_relay(&[6], 119, put).0.is_err());
    }

    #[test]
    fn gets_what_waits_and_asks_for_more() {
        let answer = [vec![1, 2], entry(4, 96), entry(6, 200)].concat();
        let (result, asked) = with_relay(&answer, 1, Request::Fetch(None));
        assert_eq!(asked, [&[0; 32][..], &[2]].concat());
        let Answer::Done(entries) = result.unwrap() else {
            panic!("no items")
        };
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[1],
            Entry {
                sender: [9; 32],
                id: [6; 16],
                created: 77,
                ciphertext: vec![6; 200]
            }
        );
        let after = Cursor {
            created: 77,
            sender: [9; 32],
            id: [6; 16],
        };
        let (result, asked) = with_relay(&[1, 0], 57, Request::Fetch(Some(after)));
        assert_eq!(result.unwrap(), Answer::Done(Vec::new()));
        assert_eq!(
            asked[32..],
            [&[5][..], &77u64.to_be_bytes(), &[9; 32], &[6; 16]].concat()
        );
    }

    #[test]
    fn confirms_items_and_names_contacts() {
        let acknowledge = Request::Acknowledge {
            sender: [9; 32],
            id: [6; 16],
        };
        let (result, asked) = with_relay(&[1], 49, acknowledge);
        assert_eq!(result.unwrap(), Answer::Done(Vec::new()));
        assert_eq!(asked[32..], [&[3][..], &[9; 32], &[6; 16]].concat());
        let contacts = [[9; 32], [4; 32]];
        let (result, asked) = with_relay(&[1], 67, Request::SetContacts(&contacts));
        assert_eq!(result.unwrap(), Answer::Done(Vec::new()));
        assert_eq!(asked[32..], [&[4, 0, 2][..], &[9; 32], &[4; 32]].concat());
    }

    #[test]
    fn a_relay_without_a_mailbox_is_told_from_a_broken_one() {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        let worker = thread::spawn(move || read_array::<69>(&mut theirs).unwrap());
        assert_eq!(
            ask(&mut ours, &identity(3), Request::Fetch(None)).unwrap(),
            Answer::NoMailbox
        );
        worker.join().unwrap();
        // One that ends later has failed.
        assert!(with_relay(&[], 1, Request::Fetch(None)).0.is_err());
    }

    #[test]
    fn refuses_what_cannot_be_right() {
        for answer in [
            [vec![1, 33], entry(4, 96)].concat(),
            [vec![1, 1], entry(4, 95)].concat(),
            [vec![1, 2], entry(4, 96)].concat(),
        ] {
            assert!(with_relay(&answer, 1, Request::Fetch(None)).0.is_err());
        }
        let (mut stream, _other) = UnixStream::pair().unwrap();
        let client = identity(3);
        for (recipient, length) in [
            (client.public_key(), 100),
            ([0; 32], 100),
            ([9; 32], 95),
            ([9; 32], MAX_CIPHERTEXT + 1),
        ] {
            let put = Request::Put {
                recipient,
                id: [1; 16],
                ciphertext: &vec![0; length],
            };
            assert!(ask(&mut stream, &client, put).is_err());
        }
        assert!(ask(
            &mut stream,
            &client,
            Request::SetContacts(&vec![[9; 32]; 257])
        )
        .is_err());
    }
}
