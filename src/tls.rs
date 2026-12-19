//! TLS 1.3, the client side, over a `TcpStream`.
//!
//! One cipher suite, `TLS_CHACHA20_POLY1305_SHA256`, and one key exchange,
//! X25519: what every current server offers.
//!
//! **The server's certificate isn't checked yet.** The connection is
//! encrypted, and nobody who only listens can read or change it, but an
//! attacker who can stand between the two ends can pose as the server. That
//! is what PostgreSQL calls `sslmode=require`.

use crate::cipher::{self, Sha256};
use crate::net::TcpStream;
use crate::runtime::Deadline;
use crate::sys;

/// The peer broke the protocol, or sent what this client doesn't speak.
pub const PROTOCOL: isize = -71;
/// A record failed its check: it was damaged or forged.
pub const BAD_RECORD: isize = -74;

const HANDSHAKE: u8 = 22;
const APPLICATION: u8 = 23;
const ALERT: u8 = 21;
const CHANGE_CIPHER: u8 = 20;
/// The most plaintext in one record.
const MAX_FRAGMENT: usize = 16384;
/// The random of a ServerHello that asks for another ClientHello, which this client doesn't send.
const RETRY: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91, 0xc2, 0xa2, 0x11,
    0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

/// The key and the nonce base of one direction, and how many records it has carried.
struct Keys {
    secret: [u8; 32],
    key: [u8; 32],
    iv: [u8; 12],
    sequence: u64,
}

impl Keys {
    fn of(secret: &[u8; 32]) -> Keys {
        let iv_bytes = cipher::expand_label(secret, b"iv", &[], 12);
        let mut iv = [0u8; 12];
        let mut i = 0;
        while i < 12 {
            iv[i] = iv_bytes[i];
            i += 1;
        }
        Keys { secret: *secret, key: cipher::expand_label(secret, b"key", &[], 32), iv, sequence: 0 }
    }

    /// The nonce of the next record, which is then counted.
    fn nonce(&mut self) -> [u8; 12] {
        let mut nonce = self.iv;
        let sequence = self.sequence.to_be_bytes();
        let mut i = 0;
        while i < 8 {
            nonce[4 + i] ^= sequence[i];
            i += 1;
        }
        self.sequence += 1;
        nonce
    }

    /// The keys that follow these, after a KeyUpdate.
    fn next(&self) -> Keys {
        Keys::of(&cipher::expand_label(&self.secret, b"traffic upd", &[], 32))
    }
}

/// The secrets of the key schedule, from the shared secret and the hashes of the handshake.
pub struct Schedule {
    handshake: [u8; 32],
    pub client_handshake: [u8; 32],
    pub server_handshake: [u8; 32],
}

impl Schedule {
    /// `hello_hash` is the hash of the ClientHello and the ServerHello.
    pub fn new(shared: &[u8; 32], hello_hash: &[u8; 32]) -> Schedule {
        let zeros = [0u8; 32];
        let early = cipher::extract(&zeros, &zeros);
        let empty = cipher::sha256(&[]);
        let derived = cipher::expand_label(&early, b"derived", &empty, 32);
        let handshake = cipher::extract(&derived, shared);
        Schedule {
            handshake,
            client_handshake: cipher::expand_label(&handshake, b"c hs traffic", hello_hash, 32),
            server_handshake: cipher::expand_label(&handshake, b"s hs traffic", hello_hash, 32),
        }
    }

    /// The secrets for application data, client's then server's.
    /// `finished_hash` is the hash of the handshake up to the server's Finished.
    pub fn application(&self, finished_hash: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
        let zeros = [0u8; 32];
        let empty = cipher::sha256(&[]);
        let derived = cipher::expand_label(&self.handshake, b"derived", &empty, 32);
        let main = cipher::extract(&derived, &zeros);
        (
            cipher::expand_label(&main, b"c ap traffic", finished_hash, 32),
            cipher::expand_label(&main, b"s ap traffic", finished_hash, 32),
        )
    }
}

/// What a Finished message carries: a MAC of the handshake so far.
pub fn finished(secret: &[u8; 32], transcript_hash: &[u8; 32]) -> [u8; 32] {
    let key = cipher::expand_label(secret, b"finished", &[], 32);
    cipher::hmac(&key, transcript_hash)
}

/// The ClientHello message, with its handshake header.
pub fn client_hello(random: &[u8; 32], session: &[u8; 32], public: &[u8; 32], server_name: Option<&str>) -> Vec<u8> {
    let mut extensions = Vec::with_capacity(160);
    if let Some(name) = server_name {
        let name = name.as_bytes();
        extensions.extend_from_slice(&[0, 0]);
        push_u16(&mut extensions, name.len() + 5);
        push_u16(&mut extensions, name.len() + 3);
        extensions.push(0);
        push_u16(&mut extensions, name.len());
        extensions.extend_from_slice(name);
    }
    // supported_versions: TLS 1.3
    extensions.extend_from_slice(&[0, 43, 0, 3, 2, 3, 4]);
    // supported_groups: x25519
    extensions.extend_from_slice(&[0, 10, 0, 4, 0, 2, 0, 29]);
    // signature_algorithms: what the server may sign its handshake with.
    extensions.extend_from_slice(&[
        0, 13, 0, 20, 0, 18, 4, 3, 5, 3, 6, 3, 8, 7, 8, 4, 8, 5, 8, 6, 4, 1, 5, 1,
    ]);
    // key_share: an x25519 key
    extensions.extend_from_slice(&[0, 51, 0, 38, 0, 36, 0, 29, 0, 32]);
    extensions.extend_from_slice(public);

    let mut body = Vec::with_capacity(80 + extensions.len());
    body.extend_from_slice(&[3, 3]);
    body.extend_from_slice(random);
    body.push(32);
    body.extend_from_slice(session);
    // One cipher suite, TLS_CHACHA20_POLY1305_SHA256, and no compression.
    body.extend_from_slice(&[0, 2, 0x13, 0x03, 1, 0]);
    push_u16(&mut body, extensions.len());
    body.extend_from_slice(&extensions);

    let mut message = Vec::with_capacity(4 + body.len());
    message.push(1);
    message.push(0);
    push_u16(&mut message, body.len());
    message.extend_from_slice(&body);
    message
}

fn push_u16(out: &mut Vec<u8>, value: usize) {
    out.push((value >> 8) as u8);
    out.push(value as u8);
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        if self.bytes.len() - self.at < count {
            return None;
        }
        self.at += count;
        Some(&self.bytes[self.at - count..self.at])
    }

    fn u8(&mut self) -> Option<usize> {
        Some(self.take(1)?[0] as usize)
    }

    fn u16(&mut self) -> Option<usize> {
        let bytes = self.take(2)?;
        Some((bytes[0] as usize) << 8 | bytes[1] as usize)
    }
}

/// Reads the body of a ServerHello, and gives the server's key share.
/// `None` unless it agrees to TLS 1.3, this client's cipher suite and x25519.
pub fn server_hello(body: &[u8]) -> Option<[u8; 32]> {
    let mut cursor = Cursor { bytes: body, at: 0 };
    cursor.take(2)?;
    if cursor.take(32)? == RETRY {
        return None;
    }
    let session = cursor.u8()?;
    cursor.take(session)?;
    if cursor.take(2)? != [0x13, 0x03] || cursor.u8()? != 0 {
        return None;
    }
    let length = cursor.u16()?;
    let mut extensions = Cursor { bytes: cursor.take(length)?, at: 0 };
    let mut is_version_right = false;
    let mut share: Option<[u8; 32]> = None;
    while extensions.at < extensions.bytes.len() {
        let kind = extensions.u16()?;
        let length = extensions.u16()?;
        let value = extensions.take(length)?;
        if kind == 43 {
            is_version_right = value == [3, 4];
        } else if kind == 51 {
            if value.len() != 36 || value[..4] != [0, 29, 0, 32] {
                return None;
            }
            let mut key = [0u8; 32];
            let mut i = 0;
            while i < 32 {
                key[i] = value[4 + i];
                i += 1;
            }
            share = Some(key);
        }
    }
    if is_version_right { share } else { None }
}

fn random(buffer: &mut [u8]) -> bool {
    let mut filled = 0;
    while filled < buffer.len() {
        let answer = sys::random(&mut buffer[filled..]);
        if answer <= 0 {
            return false;
        }
        filled += answer as usize;
    }
    true
}

pub struct TlsStream {
    stream: TcpStream,
    /// Bytes from the socket that aren't a whole record yet, from `start` on.
    incoming: Vec<u8>,
    start: usize,
    chunk: Vec<u8>,
    /// Decrypted application data that the caller hasn't taken, from `taken` on.
    plain: Vec<u8>,
    taken: usize,
    reading: Option<Keys>,
    writing: Option<Keys>,
    /// Whether the peer has said that it will send no more.
    is_ended: bool,
}

impl TlsStream {
    /// Does the handshake on a stream that has just connected.
    /// `server_name` is the host's name, which servers that host several
    /// sites need to pick one; it isn't checked against anything.
    ///
    /// The name of this function is a warning: see the top of this file.
    pub async fn connect_unverified(stream: TcpStream, server_name: Option<&str>) -> Result<TlsStream, isize> {
        let mut chunk = Vec::new();
        chunk.resize(MAX_FRAGMENT + 512, 0);
        let mut tls = TlsStream {
            stream,
            incoming: Vec::new(),
            start: 0,
            chunk,
            plain: Vec::new(),
            taken: 0,
            reading: None,
            writing: None,
            is_ended: false,
        };
        tls.handshake(server_name).await?;
        Ok(tls)
    }

    async fn handshake(&mut self, server_name: Option<&str>) -> Result<(), isize> {
        let mut seed = [0u8; 96];
        if !random(&mut seed) {
            return Err(PROTOCOL);
        }
        let mut secret = [0u8; 32];
        let mut hello_random = [0u8; 32];
        let mut session = [0u8; 32];
        let mut i = 0;
        while i < 32 {
            secret[i] = seed[i];
            hello_random[i] = seed[32 + i];
            session[i] = seed[64 + i];
            i += 1;
        }
        let public = cipher::x25519_public(&secret);

        let hello = client_hello(&hello_random, &session, &public, server_name);
        let mut transcript = Sha256::new();
        transcript.update(&hello);
        let mut record = vec![HANDSHAKE, 3, 1];
        push_u16(&mut record, hello.len());
        record.extend_from_slice(&hello);
        self.stream.write_all(&record).await?;

        let mut pending = Vec::new();
        let (kind, message) = self.handshake_message(&mut pending).await?;
        if kind != 2 {
            return Err(PROTOCOL);
        }
        let Some(share) = server_hello(&message[4..]) else {
            return Err(PROTOCOL);
        };
        transcript.update(&message);
        let shared = cipher::x25519(&secret, &share);
        if shared == [0u8; 32] {
            return Err(PROTOCOL);
        }
        let schedule = Schedule::new(&shared, &transcript.finish());
        self.reading = Some(Keys::of(&schedule.server_handshake));

        let mut wants_certificate = false;
        loop {
            let (kind, message) = self.handshake_message(&mut pending).await?;
            if kind == 20 {
                // Finished: the server proves that it saw the same handshake and holds the key.
                let expected = finished(&schedule.server_handshake, &transcript.finish());
                if message.len() != 36 {
                    return Err(PROTOCOL);
                }
                let mut difference = 0u8;
                let mut i = 0;
                while i < 32 {
                    difference |= expected[i] ^ message[4 + i];
                    i += 1;
                }
                if difference != 0 {
                    return Err(BAD_RECORD);
                }
                transcript.update(&message);
                break;
            }
            // EncryptedExtensions, CertificateRequest, Certificate, CertificateVerify.
            if kind != 8 && kind != 13 && kind != 11 && kind != 15 {
                return Err(PROTOCOL);
            }
            if kind == 13 {
                wants_certificate = true;
            }
            transcript.update(&message);
        }
        if !pending.is_empty() {
            return Err(PROTOCOL);
        }
        let (client_secret, server_secret) = schedule.application(&transcript.finish());

        // A ChangeCipherSpec that means nothing, which some middleboxes expect.
        let mut out = vec![CHANGE_CIPHER, 3, 3, 0, 1, 1];
        self.writing = Some(Keys::of(&schedule.client_handshake));
        if wants_certificate {
            // The server asked who this is: nobody, says an empty certificate list.
            let message = [11u8, 0, 0, 4, 0, 0, 0, 0];
            transcript.update(&message);
            self.seal(&mut out, HANDSHAKE, &message)?;
        }
        let mut message = vec![20u8, 0, 0, 32];
        message.extend_from_slice(&finished(&schedule.client_handshake, &transcript.finish()));
        self.seal(&mut out, HANDSHAKE, &message)?;
        self.stream.write_all(&out).await?;

        self.writing = Some(Keys::of(&client_secret));
        self.reading = Some(Keys::of(&server_secret));
        Ok(())
    }

    /// Appends one encrypted record that carries `data`.
    fn seal(&mut self, out: &mut Vec<u8>, kind: u8, data: &[u8]) -> Result<(), isize> {
        let Some(keys) = &mut self.writing else {
            return Err(PROTOCOL);
        };
        let mut body = Vec::with_capacity(data.len() + 17);
        body.extend_from_slice(data);
        body.push(kind);
        let length = body.len() + 16;
        let header = [APPLICATION, 3, 3, (length >> 8) as u8, length as u8];
        let nonce = keys.nonce();
        cipher::seal(&keys.key, &nonce, &header, &mut body);
        out.extend_from_slice(&header);
        out.extend_from_slice(&body);
        Ok(())
    }

    /// The next record: its type and its plaintext. `None` if the peer closed
    /// the connection between records.
    async fn record(&mut self, deadline: Option<&Deadline>) -> Result<Option<(u8, Vec<u8>)>, isize> {
        loop {
            let available = self.incoming.len() - self.start;
            let mut needed = 5;
            if available >= 5 {
                let length = (self.incoming[self.start + 3] as usize) << 8 | self.incoming[self.start + 4] as usize;
                if length > MAX_FRAGMENT + 256 {
                    return Err(PROTOCOL);
                }
                needed = 5 + length;
            }
            if available < needed {
                if self.start > 0 {
                    self.incoming.drain(..self.start);
                    self.start = 0;
                }
                let count = match deadline {
                    Some(deadline) => self.stream.read_by(&mut self.chunk, deadline).await?,
                    None => self.stream.read(&mut self.chunk).await?,
                };
                if count == 0 {
                    // An end in the middle of a record is a cut connection.
                    return if available == 0 { Ok(None) } else { Err(PROTOCOL) };
                }
                self.incoming.extend_from_slice(&self.chunk[..count]);
                continue;
            }
            let header = [
                self.incoming[self.start],
                self.incoming[self.start + 1],
                self.incoming[self.start + 2],
                self.incoming[self.start + 3],
                self.incoming[self.start + 4],
            ];
            let mut body = self.incoming[self.start + 5..self.start + needed].to_vec();
            self.start += needed;
            if header[0] == CHANGE_CIPHER {
                continue;
            }
            let Some(keys) = &mut self.reading else {
                // Before the keys, only the ServerHello and alerts come in the clear.
                return Ok(Some((header[0], body)));
            };
            if header[0] != APPLICATION {
                return Err(PROTOCOL);
            }
            let nonce = keys.nonce();
            if !cipher::open(&keys.key, &nonce, &header, &mut body) {
                return Err(BAD_RECORD);
            }
            // The real type is the last byte that isn't padding.
            while let Some(last) = body.pop() {
                if last != 0 {
                    return Ok(Some((last, body)));
                }
            }
            return Err(PROTOCOL);
        }
    }

    /// The next handshake message, whole, with its header. `pending` holds
    /// what has arrived of the messages after it.
    async fn handshake_message(&mut self, pending: &mut Vec<u8>) -> Result<(u8, Vec<u8>), isize> {
        loop {
            if pending.len() >= 4 {
                let length = (pending[1] as usize) << 16 | (pending[2] as usize) << 8 | pending[3] as usize;
                if length > 1 << 20 {
                    return Err(PROTOCOL);
                }
                if pending.len() >= 4 + length {
                    let message = pending[..4 + length].to_vec();
                    pending.drain(..4 + length);
                    return Ok((message[0], message));
                }
            }
            match self.record(None).await? {
                Some((HANDSHAKE, body)) => pending.extend_from_slice(&body),
                // An alert, or the end: the server refused.
                _ => return Err(PROTOCOL),
            }
        }
    }

    /// Handles a record that isn't application data. It gives `false` when the
    /// peer has said goodbye.
    async fn control(&mut self, kind: u8, body: &[u8]) -> Result<bool, isize> {
        if kind == ALERT {
            // close_notify is a goodbye; any other alert is a failure.
            if body.len() == 2 && body[1] == 0 {
                self.is_ended = true;
                return Ok(false);
            }
            return Err(PROTOCOL);
        }
        if kind != HANDSHAKE {
            return Err(PROTOCOL);
        }
        let mut at = 0;
        while at < body.len() {
            if body.len() - at < 4 {
                return Err(PROTOCOL);
            }
            let length = (body[at + 1] as usize) << 16 | (body[at + 2] as usize) << 8 | body[at + 3] as usize;
            if body.len() - at - 4 < length {
                return Err(PROTOCOL);
            }
            // 4 is a session ticket, which isn't used. 24 is a KeyUpdate.
            if body[at] == 24 {
                if length != 1 {
                    return Err(PROTOCOL);
                }
                let next = match &self.reading {
                    Some(keys) => keys.next(),
                    None => return Err(PROTOCOL),
                };
                self.reading = Some(next);
                if body[at + 4] == 1 {
                    // The peer asks for new keys this way too.
                    let mut out = Vec::new();
                    self.seal(&mut out, HANDSHAKE, &[24, 0, 0, 1, 0])?;
                    self.stream.write_all(&out).await?;
                    let next = match &self.writing {
                        Some(keys) => keys.next(),
                        None => return Err(PROTOCOL),
                    };
                    self.writing = Some(next);
                }
            } else if body[at] != 4 {
                return Err(PROTOCOL);
            }
            at += 4 + length;
        }
        Ok(true)
    }

    async fn read_some(&mut self, buffer: &mut [u8], deadline: Option<&Deadline>) -> Result<usize, isize> {
        loop {
            if self.taken < self.plain.len() {
                let available = self.plain.len() - self.taken;
                let count = if available < buffer.len() { available } else { buffer.len() };
                buffer[..count].copy_from_slice(&self.plain[self.taken..self.taken + count]);
                self.taken += count;
                return Ok(count);
            }
            if self.is_ended || buffer.is_empty() {
                return Ok(0);
            }
            match self.record(deadline).await? {
                None => {
                    self.is_ended = true;
                    return Ok(0);
                }
                Some((APPLICATION, body)) => {
                    self.plain = body;
                    self.taken = 0;
                }
                Some((kind, body)) => {
                    if !self.control(kind, &body).await? {
                        return Ok(0);
                    }
                }
            }
        }
    }

    /// Reads at least one byte, unless the peer has finished: then it gives 0.
    pub async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, isize> {
        self.read_some(buffer, None).await
    }

    /// Like `read`, but gives `Err(TIMED_OUT)` if nothing comes before the
    /// deadline. What had arrived of a record is kept for the next read.
    pub async fn read_by(&mut self, buffer: &mut [u8], deadline: &Deadline) -> Result<usize, isize> {
        self.read_some(buffer, Some(deadline)).await
    }

    pub async fn write_all(&mut self, bytes: &[u8]) -> Result<(), isize> {
        let mut out = Vec::with_capacity(bytes.len() + (bytes.len() / MAX_FRAGMENT + 1) * 22);
        let mut sent = 0;
        while sent < bytes.len() {
            let end = if bytes.len() - sent > MAX_FRAGMENT { sent + MAX_FRAGMENT } else { bytes.len() };
            self.seal(&mut out, APPLICATION, &bytes[sent..end])?;
            sent = end;
        }
        self.stream.write_all(&out).await
    }

    /// Says goodbye, so that the peer knows that nothing was cut off. The
    /// socket closes when the stream is dropped.
    pub async fn close(&mut self) -> Result<(), isize> {
        let mut out = Vec::new();
        self.seal(&mut out, ALERT, &[1, 0])?;
        self.stream.write_all(&out).await
    }
}
