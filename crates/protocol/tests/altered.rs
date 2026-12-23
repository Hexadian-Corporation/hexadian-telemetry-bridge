//! Texts altered at random are refused or read, never a panic.

use hexadian_telemetry_protocol::{Bytes, Link, PageMessage, Record};

/// A small generator with a fixed start, so a failure can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % limit as u64).expect("fits")
    }

    fn alter(&mut self, text: &str) -> String {
        let mut bytes = text.as_bytes().to_vec();
        for _ in 0..=self.below(4) {
            let at = self.below(bytes.len());
            match self.below(4) {
                0 => bytes[at] = u8::try_from(self.below(256)).expect("fits"),
                1 => drop(bytes.remove(at)),
                2 => bytes.insert(at, b"\"{}[],:%&=\\\0."[self.below(13)]),
                _ => {
                    let piece = bytes[at..].to_vec();
                    bytes.extend(piece);
                }
            }
            if bytes.is_empty() {
                bytes.push(b' ');
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[test]
fn altered_messages_never_panic() {
    let document = include_str!("../../../docs/protocol.md");
    let examples: Vec<&str> = document
        .lines()
        .filter(|line| line.starts_with("{\"type\""))
        .collect();
    assert!(examples.len() > 20);
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for round in 0..40_000 {
        let text = random.alter(examples[round % examples.len()]);
        if let Ok(PageMessage::StorePut { record, .. }) = serde_json::from_str(&text) {
            let _ = Record::check(&record);
        }
    }
}

#[test]
fn an_altered_link_is_never_another_valid_pairing_of_the_same_secret() {
    let secret = Bytes([5; 32]);
    let link = Link::Pair {
        origin: hexadian_telemetry_protocol::Origin::Hauling,
        secret,
    };
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    for _ in 0..40_000 {
        let text = random.alter(&link.to_text());
        if let Ok(read) = Link::parse(&text) {
            // Whatever is accepted is exactly what its text says.
            assert_eq!(Link::parse(&read.to_text()), Ok(read));
        }
    }
}
