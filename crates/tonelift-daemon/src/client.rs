// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Client side of the protocol: one connection, one request at a time.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::protocol::{Device, PresetInfo, Reply, Request, Response, State, Status, Summary};

/// Longest the daemon may take to answer (rebuilding the sink takes about a second).
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub enum ClientError {
    /// No daemon is listening.
    NotRunning,
    /// The connection broke: the daemon stopped or restarted.
    Io(std::io::Error),
    /// The daemon refused the request; the connection is still good.
    Daemon(String),
    /// The daemon answered something unexpected.
    Protocol(String),
}

impl ClientError {
    /// The connection can no longer be used; connect again.
    pub fn is_disconnect(&self) -> bool {
        matches!(self, ClientError::NotRunning | ClientError::Io(_))
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::NotRunning => f.write_str("the Tonelift daemon is not running (start it with `tlift start`)"),
            ClientError::Io(e) => write!(f, "lost the connection to the Tonelift daemon: {e}"),
            ClientError::Daemon(e) => f.write_str(e),
            ClientError::Protocol(e) => write!(f, "unexpected answer from the Tonelift daemon: {e}"),
        }
    }
}

impl std::error::Error for ClientError {}

pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    pub fn connect(path: &Path) -> Result<Self, ClientError> {
        crate::server::check_socket_path(path).map_err(|e| ClientError::Protocol(format!("{e:#}")))?;
        let stream = UnixStream::connect(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => ClientError::NotRunning,
            _ => ClientError::Io(e),
        })?;
        stream.set_read_timeout(Some(REPLY_TIMEOUT)).map_err(ClientError::Io)?;
        stream.set_write_timeout(Some(REPLY_TIMEOUT)).map_err(ClientError::Io)?;
        let writer = stream.try_clone().map_err(ClientError::Io)?;
        Ok(Client { reader: BufReader::new(stream), writer })
    }

    /// Connects to the daemon at the usual socket (see [`crate::paths::socket`]).
    pub fn connect_default() -> Result<Self, ClientError> {
        Self::connect(&crate::paths::socket())
    }

    pub fn request(&mut self, request: &Request) -> Result<Reply, ClientError> {
        self.send(request)?;
        self.receive()
    }

    fn send(&mut self, request: &Request) -> Result<(), ClientError> {
        let mut line = serde_json::to_string(request).map_err(|e| ClientError::Protocol(e.to_string()))?;
        line.push('\n');
        self.writer.write_all(line.as_bytes()).map_err(ClientError::Io)
    }

    fn receive(&mut self) -> Result<Reply, ClientError> {
        let mut answer = String::new();
        match self.reader.read_line(&mut answer) {
            Ok(0) => return Err(ClientError::Io(std::io::ErrorKind::UnexpectedEof.into())),
            Ok(_) => {}
            Err(e) => return Err(ClientError::Io(e)),
        }
        match serde_json::from_str::<Response>(&answer) {
            Ok(Response::Ok(reply)) => Ok(reply),
            Ok(Response::Error(e)) => Err(ClientError::Daemon(e)),
            Err(e) => Err(ClientError::Protocol(format!("{e}: {}", answer.trim()))),
        }
    }

    /// Sends a request that changes something; returns the new revision.
    pub fn change(&mut self, request: &Request) -> Result<u64, ClientError> {
        match self.request(request)? {
            Reply::Done { revision } => Ok(revision),
            other => Err(unexpected(other)),
        }
    }

    /// The daemon's protocol version and pid.
    pub fn hello(&mut self) -> Result<(u32, u32), ClientError> {
        match self.request(&Request::Hello)? {
            Reply::Hello { version, pid } => Ok((version, pid)),
            other => Err(unexpected(other)),
        }
    }

    pub fn status(&mut self) -> Result<Status, ClientError> {
        match self.request(&Request::Status)? {
            Reply::Status(s) => Ok(s),
            other => Err(unexpected(other)),
        }
    }

    pub fn state(&mut self) -> Result<State, ClientError> {
        match self.request(&Request::Get)? {
            Reply::State(s) => Ok(s),
            other => Err(unexpected(other)),
        }
    }

    pub fn devices(&mut self) -> Result<Vec<Device>, ClientError> {
        match self.request(&Request::Devices)? {
            Reply::Devices { devices } => Ok(devices),
            other => Err(unexpected(other)),
        }
    }

    pub fn presets(&mut self) -> Result<Vec<PresetInfo>, ClientError> {
        match self.request(&Request::Presets)? {
            Reply::Presets { presets } => Ok(presets),
            other => Err(unexpected(other)),
        }
    }

    /// Turns the connection into a stream of status summaries (see [`Request::Subscribe`]).
    pub fn subscribe(mut self) -> Result<Subscription, ClientError> {
        self.send(&Request::Subscribe)?;
        // Updates come only when something changes, so there is no reply deadline; a
        // daemon that goes away closes the socket, which ends the wait.
        self.reader.get_ref().set_read_timeout(None).map_err(ClientError::Io)?;
        Ok(Subscription { client: self })
    }

    pub fn spectrum(&mut self, bands: usize) -> Result<Vec<f32>, ClientError> {
        match self.request(&Request::Spectrum { bands })? {
            Reply::Spectrum { levels } => Ok(levels),
            other => Err(unexpected(other)),
        }
    }
}

fn unexpected(reply: Reply) -> ClientError {
    ClientError::Protocol(format!("{reply:?}"))
}

/// A live stream of status summaries from the daemon.
pub struct Subscription {
    client: Client,
}

impl Subscription {
    /// Waits for the next summary (the first one comes at once). A disconnect error means
    /// the daemon stopped.
    pub fn recv(&mut self) -> Result<Summary, ClientError> {
        match self.client.receive()? {
            Reply::Summary(s) => Ok(s),
            other => Err(unexpected(other)),
        }
    }
}
