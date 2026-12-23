//! Blocking IPC client for one-shot commands and connection-scoped sessions.

use crate::{CLIENT_TIMEOUT, MAX_FRAME_BYTES, Request, Response, SOCKET_PATH};
use serde::de::DeserializeOwned;
use std::{
    fmt,
    io::{self, BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};

/// Host IPC address. The default is the address used by `deskwaifud`.
#[derive(Clone)]
pub struct Endpoint(PathBuf);

impl Default for Endpoint {
    fn default() -> Self {
        Self(SOCKET_PATH.into())
    }
}

impl Endpoint {
    /// Overrides the host address with a private endpoint.
    pub fn new(address: impl Into<PathBuf>) -> Self {
        Self(address.into())
    }

    /// Opens a session with separate read and write timeouts.
    pub fn connect(&self, timeout: Duration) -> io::Result<Connection> {
        let stream = UnixStream::connect(&self.0)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(Connection {
            reader: BufReader::new(stream),
        })
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.display().fmt(f)
    }
}

#[derive(Debug)]
pub enum RequestError {
    Encode(serde_json::Error),
    RequestTooLarge,
    Io(io::Error),
    InvalidFrame,
    Decode(serde_json::Error),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(error) | Self::Decode(error) => error.fmt(f),
            Self::RequestTooLarge => f.write_str("request exceeds 64 KiB"),
            Self::Io(error) => error.fmt(f),
            Self::InvalidFrame => f.write_str("invalid or oversized IPC response"),
        }
    }
}

impl std::error::Error for RequestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encode(error) | Self::Decode(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::RequestTooLarge | Self::InvalidFrame => None,
        }
    }
}

/// Sequential requests on a single host connection.
pub struct Connection {
    reader: BufReader<UnixStream>,
}

/// Shuts down the associated session on drop, including a blocked request.
pub struct ConnectionGuard(UnixStream);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

impl Connection {
    pub fn guard(&self) -> io::Result<ConnectionGuard> {
        self.reader.get_ref().try_clone().map(ConnectionGuard)
    }

    /// Sends a CLI request and decodes the response using the caller's schema.
    pub fn request<T: DeserializeOwned>(&mut self, payload: &[String]) -> Result<T, RequestError> {
        let frame = encode_request(payload.to_vec())?;
        let response = self.exchange(&frame)?;
        serde_json::from_slice(&response[..response.len() - 1]).map_err(RequestError::Decode)
    }

    fn exchange(&mut self, frame: &[u8]) -> Result<Vec<u8>, RequestError> {
        self.reader
            .get_mut()
            .write_all(frame)
            .map_err(RequestError::Io)?;
        read_frame(&mut self.reader)
    }
}

fn encode_request(payload: Vec<String>) -> Result<Vec<u8>, RequestError> {
    let mut frame = serde_json::to_vec(&Request::cli(payload)).map_err(RequestError::Encode)?;
    if frame.len() > MAX_FRAME_BYTES {
        return Err(RequestError::RequestTooLarge);
    }
    frame.push(b'\n');
    Ok(frame)
}

fn read_frame(reader: &mut impl BufRead) -> Result<Vec<u8>, RequestError> {
    let mut frame = Vec::new();
    reader
        .take((MAX_FRAME_BYTES + 1) as u64)
        .read_until(b'\n', &mut frame)
        .map_err(RequestError::Io)?;
    if frame.last() != Some(&b'\n') {
        return Err(RequestError::InvalidFrame);
    }
    Ok(frame)
}

pub(super) fn call(path: impl AsRef<Path>, payload: Vec<String>) -> io::Result<Response> {
    let frame = encode_request(payload).map_err(|error| match error {
        RequestError::Encode(error) => io::Error::from(error),
        error => io::Error::new(io::ErrorKind::InvalidInput, error),
    })?;
    let response = Endpoint::new(path.as_ref())
        .connect(CLIENT_TIMEOUT)?
        .exchange(&frame)
        .map_err(|error| match error {
            RequestError::Io(error) => error,
            error => io::Error::new(io::ErrorKind::InvalidData, error),
        })?;
    serde_json::from_slice(&response)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection_pair() -> (Connection, UnixStream) {
        let (client, peer) = UnixStream::pair().unwrap();
        for stream in [&client, &peer] {
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
        }
        (
            Connection {
                reader: BufReader::new(client),
            },
            peer,
        )
    }

    #[test]
    fn request_and_response_limits_exclude_the_delimiter() {
        let overhead = encode_request(vec![String::new()]).unwrap().len() - 1;
        let mut argument = "x".repeat(MAX_FRAME_BYTES - overhead);
        let request = encode_request(vec![argument.clone()]).unwrap();
        assert_eq!(request.len(), MAX_FRAME_BYTES + 1);
        argument.push('x');
        assert!(matches!(
            encode_request(vec![argument]),
            Err(RequestError::RequestTooLarge)
        ));

        let mut response = vec![b'x'; MAX_FRAME_BYTES];
        assert!(matches!(
            read_frame(&mut &response[..]),
            Err(RequestError::InvalidFrame)
        ));
        response.push(b'\n');
        assert_eq!(read_frame(&mut &response[..]).unwrap(), response);
        response.insert(0, b'x');
        assert!(matches!(
            read_frame(&mut &response[..]),
            Err(RequestError::InvalidFrame)
        ));
    }

    #[test]
    fn persistent_connection_keeps_buffered_responses_and_literal_arguments() {
        let (mut connection, peer) = connection_pair();
        let worker = std::thread::spawn(move || {
            let mut peer = BufReader::new(peer);
            let frame = read_frame(&mut peer).unwrap();
            let request: Request = serde_json::from_slice(&frame).unwrap();
            assert_eq!(request.source, "cli");
            assert_eq!(request.payload, ["command", "你好\nworld", ""]);
            peer.get_mut().write_all(b"1\n2\n").unwrap();
            let frame = read_frame(&mut peer).unwrap();
            let request: Request = serde_json::from_slice(&frame).unwrap();
            assert_eq!(request.payload, ["status"]);
        });
        assert_eq!(
            connection
                .request::<u32>(&["command".into(), "你好\nworld".into(), String::new()])
                .unwrap(),
            1
        );
        assert_eq!(connection.request::<u32>(&["status".into()]).unwrap(), 2);
        worker.join().unwrap();
    }

    #[test]
    fn dropping_the_guard_interrupts_an_in_flight_request() {
        let (mut connection, peer) = connection_pair();
        let guard = connection.guard().unwrap();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = connection.request::<Response>(&["begin".into()]);
            result_tx.send(result).unwrap();
            // Keep the socket alive while the peer checks for shutdown.
            connection
        });
        let frame = read_frame(&mut BufReader::new(&peer)).unwrap();
        let request: Request = serde_json::from_slice(&frame).unwrap();
        assert_eq!(request.payload, ["begin"]);
        drop(guard);
        assert!(matches!(
            result_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            Err(RequestError::InvalidFrame)
        ));
        let _connection = worker.join().unwrap();
        assert_eq!((&peer).read(&mut [0]).unwrap(), 0);
    }
}
