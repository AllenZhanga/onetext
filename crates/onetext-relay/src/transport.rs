//! Pluggable transport abstraction for OneText real-time collaboration.
//!
//! Decouples `CollabClientHandle` from raw TCP/WebSocket so future `wss://` TLS or `iroh` QUIC P2P
//! transports can be dropped in without touching CRDT or workspace code.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use crate::ws::{WsFrame, WsReader, WsWriter, connect_ws};

/// Full-duplex frame reader implemented by any collaboration transport backend.
pub trait TransportReader: Send {
    fn read_frame(&mut self) -> io::Result<WsFrame>;
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
}

/// Full-duplex frame writer implemented by any collaboration transport backend.
pub trait TransportWriter: Send {
    fn send_text(&mut self, text: &str) -> io::Result<()>;
    fn send_binary(&mut self, data: &[u8]) -> io::Result<()>;
    fn send_ping(&mut self, payload: &[u8]) -> io::Result<()>;
    fn send_pong(&mut self, payload: &[u8]) -> io::Result<()>;
    fn send_close(&mut self) -> io::Result<()>;
}

/// Factory establishing bidirectional framed connections to a relay or peer endpoint.
pub trait CollabTransport: Send + Sync {
    fn connect(
        &self,
        addr: &str,
        path: &str,
        timeout: Duration,
    ) -> io::Result<(Box<dyn TransportReader>, Box<dyn TransportWriter>)>;
}

impl TransportReader for WsReader {
    fn read_frame(&mut self) -> io::Result<WsFrame> {
        WsReader::read_frame(self)
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        WsReader::set_read_timeout(self, timeout)
    }
}

impl TransportWriter for WsWriter {
    fn send_text(&mut self, text: &str) -> io::Result<()> {
        WsWriter::send_text(self, text)
    }

    fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
        WsWriter::send_binary(self, data)
    }

    fn send_ping(&mut self, payload: &[u8]) -> io::Result<()> {
        WsWriter::send_ping(self, payload)
    }

    fn send_pong(&mut self, payload: &[u8]) -> io::Result<()> {
        WsWriter::send_pong(self, payload)
    }

    fn send_close(&mut self) -> io::Result<()> {
        WsWriter::send_close(self)
    }
}

/// Default plaintext RFC 6455 WebSocket-over-TCP transport (pairs with E2EE ChaCha20-Poly1305).
#[derive(Clone, Copy, Debug, Default)]
pub struct PlainWsTransport;

impl CollabTransport for PlainWsTransport {
    fn connect(
        &self,
        addr: &str,
        path: &str,
        timeout: Duration,
    ) -> io::Result<(Box<dyn TransportReader>, Box<dyn TransportWriter>)> {
        let (r, w) = connect_ws(addr, path, timeout)?;
        Ok((Box::new(r), Box::new(w)))
    }
}

/// Returns the default WebSocket transport wrapped in `Arc`.
pub fn default_transport() -> Arc<dyn CollabTransport> {
    Arc::new(PlainWsTransport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread;
    use std::time::Instant;

    use crate::client::{
        CollabClientConfig, CollabClientEvent, CollabClientHandle, CollabStartMode,
    };
    use crate::protocol::{ClientMsg, ServerMsg};

    struct ChannelReader {
        rx: Receiver<WsFrame>,
    }

    impl TransportReader for ChannelReader {
        fn read_frame(&mut self) -> io::Result<WsFrame> {
            self.rx
                .recv_timeout(Duration::from_millis(200))
                .map_err(|e| match e {
                    mpsc::RecvTimeoutError::Timeout => {
                        io::Error::new(io::ErrorKind::TimedOut, "timeout")
                    }
                    mpsc::RecvTimeoutError::Disconnected => {
                        io::Error::new(io::ErrorKind::UnexpectedEof, "closed")
                    }
                })
        }

        fn set_read_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
            Ok(())
        }
    }

    struct ChannelWriter {
        tx: Sender<WsFrame>,
    }

    impl TransportWriter for ChannelWriter {
        fn send_text(&mut self, text: &str) -> io::Result<()> {
            self.tx
                .send(WsFrame::Text(text.to_string()))
                .map_err(io::Error::other)
        }

        fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
            self.tx
                .send(WsFrame::Binary(data.to_vec()))
                .map_err(io::Error::other)
        }

        fn send_ping(&mut self, payload: &[u8]) -> io::Result<()> {
            self.tx
                .send(WsFrame::Ping(payload.to_vec()))
                .map_err(io::Error::other)
        }

        fn send_pong(&mut self, payload: &[u8]) -> io::Result<()> {
            self.tx
                .send(WsFrame::Pong(payload.to_vec()))
                .map_err(io::Error::other)
        }

        fn send_close(&mut self) -> io::Result<()> {
            let _ = self.tx.send(WsFrame::Close);
            Ok(())
        }
    }

    struct MockTransport;

    impl CollabTransport for MockTransport {
        fn connect(
            &self,
            _addr: &str,
            _path: &str,
            _timeout: Duration,
        ) -> io::Result<(Box<dyn TransportReader>, Box<dyn TransportWriter>)> {
            let (c2s_tx, c2s_rx) = mpsc::channel();
            let (s2c_tx, s2c_rx) = mpsc::channel();

            thread::spawn(move || {
                while let Ok(frame) = c2s_rx.recv() {
                    match frame {
                        WsFrame::Text(txt) => {
                            if let Ok(ClientMsg::CreateRoom { .. }) =
                                serde_json::from_str::<ClientMsg>(&txt)
                            {
                                let resp = ServerMsg::RoomCreated {
                                    room_id: "mock-room".into(),
                                    peer_id: 42,
                                    owner_token: "own".into(),
                                    edit_token: "edit".into(),
                                    view_token: "view".into(),
                                };
                                let _ = s2c_tx
                                    .send(WsFrame::Text(serde_json::to_string(&resp).unwrap()));
                            }
                        }
                        WsFrame::Close => break,
                        _ => {}
                    }
                }
            });

            Ok((
                Box::new(ChannelReader { rx: s2c_rx }),
                Box::new(ChannelWriter { tx: c2s_tx }),
            ))
        }
    }

    #[test]
    fn collab_client_works_with_custom_in_memory_transport() {
        let client = CollabClientHandle::spawn(CollabClientConfig {
            addr: "memory://mock".into(),
            display_name: "Tester".into(),
            replica_id: 99,
            color_hex: 0x38BDF8,
            e2ee_key: None,
            wal_dir: None,
            hydrate_from_zero: false,
            transport: Arc::new(MockTransport),
            mode: CollabStartMode::HostNewRoom {
                title: "Mock.md".into(),
                require_approval: false,
                passcode: None,
                e2ee_enabled: false,
                initial_seed_op: None,
            },
            wakeup: None,
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut created = false;
        while Instant::now() < deadline {
            for ev in client.poll_events() {
                if let CollabClientEvent::RoomCreated { room_id, peer_id, .. } = ev {
                    assert_eq!(room_id, "mock-room");
                    assert_eq!(peer_id, 42);
                    created = true;
                }
            }
            if created {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(created, "expected RoomCreated over MockTransport");
    }
}
