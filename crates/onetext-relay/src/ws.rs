//! Minimal pure-Rust RFC 6455 WebSocket implementation over `std::net::TcpStream`.
//!
//! Zero external async runtime or TLS bloat — supports clean bidirectional full-duplex
//! reader/writer splitting via `TcpStream::try_clone()`.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::crypto::{b64std_encode, fill_random, ws_accept_key};

const MAX_FRAME_LEN: usize = 16 * 1024 * 1024; // 16 MiB safety cap
const MAX_HTTP_HEADERS: usize = 64;
const MAX_HEADER_LINE_BYTES: usize = 8192;

fn read_bounded_line<R: BufRead>(reader: &mut R, out: &mut String) -> io::Result<usize> {
    out.clear();
    let mut total = 0usize;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if total + take > MAX_HEADER_LINE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP header line exceeds limit",
                ));
            }
            let s = std::str::from_utf8(&buf[..take])
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            out.push_str(s);
            reader.consume(take);
            return Ok(total + take);
        }
        let len = buf.len();
        if total + len > MAX_HEADER_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP header line exceeds limit",
            ));
        }
        let s = std::str::from_utf8(buf)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        out.push_str(s);
        reader.consume(len);
        total += len;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WsFrame {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

pub struct WsReader {
    stream: TcpStream,
    expect_masked: bool,
}

pub struct WsWriter {
    stream: TcpStream,
    mask_outgoing: bool,
}

impl WsReader {
    /// Reads the next complete WebSocket frame (automatically skips empty continuation quirks).
    pub fn read_frame(&mut self) -> io::Result<WsFrame> {
        let mut msg_opcode: Option<u8> = None;
        let mut msg_buf: Vec<u8> = Vec::new();

        loop {
            let mut hdr = [0u8; 2];
            self.stream.read_exact(&mut hdr)?;
            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0F;
            let masked = (hdr[1] & 0x80) != 0;
            let len7 = (hdr[1] & 0x7F) as usize;

            if self.expect_masked && !masked {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "client WebSocket frame must be masked",
                ));
            }

            let payload_len = match len7 {
                0..=125 => len7,
                126 => {
                    let mut ext = [0u8; 2];
                    self.stream.read_exact(&mut ext)?;
                    u16::from_be_bytes(ext) as usize
                }
                127 => {
                    let mut ext = [0u8; 8];
                    self.stream.read_exact(&mut ext)?;
                    u64::from_be_bytes(ext) as usize
                }
                _ => unreachable!(),
            };

            if payload_len > MAX_FRAME_LEN || msg_buf.len().saturating_add(payload_len) > MAX_FRAME_LEN
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WebSocket frame exceeds 16 MiB limit",
                ));
            }

            let mask_key = if masked {
                let mut mk = [0u8; 4];
                self.stream.read_exact(&mut mk)?;
                Some(mk)
            } else {
                None
            };

            let mut payload = vec![0u8; payload_len];
            self.stream.read_exact(&mut payload)?;
            if let Some(mk) = mask_key {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mk[i & 3];
                }
            }

            match opcode {
                0x8 => return Ok(WsFrame::Close),
                0x9 => return Ok(WsFrame::Ping(payload)),
                0xA => return Ok(WsFrame::Pong(payload)),
                0x1 | 0x2 => {
                    if fin {
                        return if opcode == 0x1 {
                            let s = String::from_utf8(payload).map_err(|e| {
                                io::Error::new(io::ErrorKind::InvalidData, e)
                            })?;
                            Ok(WsFrame::Text(s))
                        } else {
                            Ok(WsFrame::Binary(payload))
                        };
                    }
                    msg_opcode = Some(opcode);
                    msg_buf.extend_from_slice(&payload);
                }
                0x0 => {
                    msg_buf.extend_from_slice(&payload);
                    if fin {
                        let op = msg_opcode.unwrap_or(0x2);
                        return if op == 0x1 {
                            let s = String::from_utf8(msg_buf).map_err(|e| {
                                io::Error::new(io::ErrorKind::InvalidData, e)
                            })?;
                            Ok(WsFrame::Text(s))
                        } else {
                            Ok(WsFrame::Binary(msg_buf))
                        };
                    }
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unsupported WebSocket opcode {opcode}"),
                    ));
                }
            }
        }
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(timeout)
    }
}

impl WsWriter {
    pub fn send_text(&mut self, text: &str) -> io::Result<()> {
        self.send_raw(0x1, text.as_bytes())
    }

    pub fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
        self.send_raw(0x2, data)
    }

    pub fn send_pong(&mut self, payload: &[u8]) -> io::Result<()> {
        self.send_raw(0xA, payload)
    }

    pub fn send_ping(&mut self, payload: &[u8]) -> io::Result<()> {
        self.send_raw(0x9, payload)
    }

    pub fn send_close(&mut self) -> io::Result<()> {
        self.send_raw(0x8, &[])
    }

    fn send_raw(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let len = payload.len();
        let mut frame = Vec::with_capacity(len + 14);
        frame.push(0x80 | opcode);

        let mask_bit = if self.mask_outgoing { 0x80 } else { 0x00 };
        if len <= 125 {
            frame.push(mask_bit | (len as u8));
        } else if len <= u16::MAX as usize {
            frame.push(mask_bit | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(mask_bit | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }

        if self.mask_outgoing {
            let mut mk = [0u8; 4];
            fill_random(&mut mk);
            frame.extend_from_slice(&mk);
            for (i, &b) in payload.iter().enumerate() {
                frame.push(b ^ mk[i & 3]);
            }
        } else {
            frame.extend_from_slice(payload);
        }

        self.stream.write_all(&frame)?;
        self.stream.flush()
    }
}

/// Performs server-side RFC 6455 HTTP Upgrade handshake and returns split `(WsReader, WsWriter)`.
pub fn accept_ws(stream: TcpStream) -> io::Result<(WsReader, WsWriter)> {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    let n = read_bounded_line(&mut reader, &mut request_line)?;
    if n == 0 || !request_line.starts_with("GET ") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid HTTP upgrade request",
        ));
    }

    let mut ws_key: Option<String> = None;
    let mut line = String::new();
    let mut header_count = 0usize;
    loop {
        let read = read_bounded_line(&mut reader, &mut line)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        header_count += 1;
        if header_count > MAX_HTTP_HEADERS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many HTTP upgrade headers",
            ));
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("sec-websocket-key")
        {
            ws_key = Some(v.trim().to_string());
        }
    }

    let Some(key) = ws_key else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing Sec-WebSocket-Key header",
        ));
    };

    let accept = ws_accept_key(&key);
    let mut writer_stream = stream;
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    writer_stream.write_all(resp.as_bytes())?;
    writer_stream.flush()?;

    // Clear handshake read timeout on the main reading loop.
    let read_stream = reader.into_inner();
    let _ = read_stream.set_read_timeout(None);

    Ok((
        WsReader {
            stream: read_stream,
            expect_masked: true,
        },
        WsWriter {
            stream: writer_stream,
            mask_outgoing: false,
        },
    ))
}

/// Connects a WebSocket client to `addr` (e.g. `"127.0.0.1:18765"`) and performs RFC 6455 handshake.
pub fn connect_ws(addr: &str, path: &str, timeout: Duration) -> io::Result<(WsReader, WsWriter)> {
    let sock_addr = addr
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "cannot resolve host"))?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, timeout)?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut nonce = [0u8; 16];
    fill_random(&mut nonce);
    let client_key = b64std_encode(&nonce);
    let clean_path = if path.starts_with('/') { path } else { "/" };

    let req = format!(
        "GET {clean_path} HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {client_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut status_line = String::new();
    let n = read_bounded_line(&mut reader, &mut status_line)?;
    if n == 0 || !status_line.contains(" 101 ") {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("WebSocket handshake rejected: {}", status_line.trim()),
        ));
    }

    let expected_accept = ws_accept_key(&client_key);
    let mut accept_ok = false;
    let mut line = String::new();
    let mut header_count = 0usize;
    loop {
        let read = read_bounded_line(&mut reader, &mut line)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        header_count += 1;
        if header_count > MAX_HTTP_HEADERS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many HTTP response headers",
            ));
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("sec-websocket-accept")
            && v.trim() == expected_accept
        {
            accept_ok = true;
        }
    }

    if !accept_ok {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Sec-WebSocket-Accept from relay server",
        ));
    }

    let read_stream = reader.into_inner();
    let _ = read_stream.set_read_timeout(None);

    Ok((
        WsReader {
            stream: read_stream,
            expect_masked: false,
        },
        WsWriter {
            stream,
            mask_outgoing: true,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn websocket_handshake_and_frame_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let (mut r, mut w) = accept_ws(sock).unwrap();
            let f1 = r.read_frame().unwrap();
            assert_eq!(f1, WsFrame::Text("hello onetext 协作".into()));
            w.send_text("ack").unwrap();

            let large = vec![0xABu8; 70_000];
            let f2 = r.read_frame().unwrap();
            assert_eq!(f2, WsFrame::Binary(large.clone()));
            w.send_binary(&large).unwrap();
            let _ = w.send_close();
        });

        let (mut r, mut w) =
            connect_ws(&addr.to_string(), "/ws", Duration::from_secs(3)).unwrap();
        w.send_text("hello onetext 协作").unwrap();
        assert_eq!(r.read_frame().unwrap(), WsFrame::Text("ack".into()));

        let large = vec![0xABu8; 70_000];
        w.send_binary(&large).unwrap();
        assert_eq!(r.read_frame().unwrap(), WsFrame::Binary(large));
        let _ = w.send_close();
        server.join().unwrap();
    }
}
