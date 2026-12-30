//! Has the shell's own program decode pictures, the way Vision does.

use std::fs;
use std::process::{Command, Output};

fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let sum = kind.iter().chain(body).fold(u32::MAX, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| sum >> 1 ^ if sum & 1 == 1 { 0xedb88320 } else { 0 })
    });
    [&(body.len() as u32).to_be_bytes(), &kind[..], body, &(!sum).to_be_bytes()].concat()
}

/// A picture that is two pixels wide and one high, 0x40 and 0x80 grey.
fn png(before_pixels: &[Vec<u8>]) -> Vec<u8> {
    let head = chunk(b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 1, 8, 0, 0, 0, 0]);
    // Compressed without being any smaller: its length twice, the bytes and their sum.
    let pixels = chunk(b"IDAT", &[0x78, 1, 1, 3, 0, 0xfc, 0xff, 0, 0x40, 0x80, 1, 3, 0, 0xc1]);
    [b"\x89PNG\r\n\x1a\n".to_vec(), head, before_pixels.concat(), pixels, chunk(b"IEND", b"")].concat()
}

fn decode(name: &str, file: &[u8]) -> Output {
    let path = std::env::temp_dir().join(format!("decoder-{}-{name}.png", std::process::id()));
    fs::write(&path, file).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mobile-os-shell"))
        .args(["--decode-picture", "whole"])
        .arg(&path)
        .output()
        .unwrap();
    fs::remove_file(&path).unwrap();
    output
}

#[test]
fn a_picture_becomes_one_line_and_its_pixels() {
    let output = decode("good", &png(&[]));
    let end = output.stdout.iter().position(|byte| *byte == b'\n').unwrap();
    let (head, pixels) = output.stdout.split_at(end + 1);
    let head: serde_json::Value = serde_json::from_slice(head).unwrap();
    assert_eq!((&head["width"], &head["height"]), (&2.into(), &1.into()));
    assert_eq!(pixels, [0x40, 0x40, 0x40, 0xff, 0x80, 0x80, 0x80, 0xff]);
    assert!(output.status.success());
}

#[test]
fn a_picture_that_wants_all_memory_only_ends_the_decoder() {
    // One of two pictures says that it is 0xffff pixels wide and 0xffff0000 high.
    let frame = [&[0; 4][..], &[0, 0, 0xff, 0xff], &[0xff, 0xff, 0, 0], &[0; 8], &[0, 1, 0, 10, 0, 0]].concat();
    let output = decode("huge", &png(&[chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]), chunk(b"fcTL", &frame)]));
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("memory allocation"));
}

#[test]
fn no_picture_is_an_answer_too() {
    let output = decode("text", b"not a picture");
    assert!(output.stdout.starts_with(b"{\"error\":"));
    assert!(output.status.success());
}
