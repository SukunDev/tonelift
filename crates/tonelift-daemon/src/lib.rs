// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Tonelift's daemon: it owns the audio pipeline (PipeWire sink -> engine -> device) and keeps
// it running whether or not a UI is open. Clients (the TUI, the CLI, status bars) talk to
// it over a Unix socket with the protocol in `protocol`.

pub mod audit;
pub mod client;
pub mod launch;
pub mod paths;
pub mod pipewire;
pub mod protocol;
pub mod server;
pub mod session;
pub mod spectrum;
pub mod store;
#[doc(hidden)]
pub mod testing;

pub use client::{Client, ClientError, Subscription};
pub use protocol::{Reply, Request, Sound, State, Status, Summary};
