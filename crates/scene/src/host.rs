//! What a `ui-host` and the program that started it say to each other, over a stream of length-prefixed messages. The
//! scene itself passes through that program unread.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Largest message. A snapshot of a long list or a shared text can be big, but not endless.
pub const MAX: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FromHost {
    /// Asks for the scene, from this revision on if the app still knows it.
    Want { have: Option<u64> },
    /// An encoded [`crate::Up`].
    Up(#[serde(with = "serde_bytes")] Vec<u8>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToHost {
    /// There is a new link to the server. Whatever was on its way is lost, so `Want` is needed again.
    Linked,
    /// An encoded [`crate::Down`].
    Down(#[serde(with = "serde_bytes")] Vec<u8>),
}

pub fn write<T: Serialize>(to: &mut impl Write, m: &T) -> io::Result<()> {
    let b = crate::encode(m);
    let mut all = Vec::with_capacity(b.len() + 4);
    all.extend((b.len() as u32).to_le_bytes());
    all.extend(b);
    to.write_all(&all)?;
    to.flush()
}

/// Takes messages out of a stream that arrives in pieces.
#[derive(Default)]
pub struct Reader {
    buf: Vec<u8>,
}

impl Reader {
    /// Reads what is there. Returns false at the end of the stream.
    pub fn fill(&mut self, from: &mut impl Read) -> io::Result<bool> {
        let mut b = [0; 65536];
        loop {
            match from.read(&mut b) {
                Ok(0) => return Ok(false),
                Ok(n) => self.buf.extend_from_slice(&b[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(true),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    pub fn next<T: DeserializeOwned>(&mut self) -> anyhow::Result<Option<T>> {
        let Some(n) = self.buf.first_chunk::<4>().map(|b| u32::from_le_bytes(*b) as usize) else { return Ok(None) };
        anyhow::ensure!(n <= MAX, "a message of {n} bytes");
        if self.buf.len() < 4 + n {
            return Ok(None);
        }
        let m = postcard::from_bytes(&self.buf[4..4 + n])?;
        self.buf.drain(..4 + n);
        Ok(Some(m))
    }
}
