//! Network layer for Mocky Mail: talking to mail servers and the system
//! keyring.
//!
//! Decisions (what to show, when to retry, what is safe) live in
//! `mail-core`; this crate only moves bytes. Every network call has a
//! timeout, every connection is TLS-encrypted and certificate-checked with
//! the operating system's trust store, and credentials never appear in
//! errors, logs or `Debug` output.

pub mod config;
pub mod dav;
pub mod discover;
pub mod error;
pub mod ews;
pub mod google;
pub mod graph;
pub mod imap;
pub mod net;
pub mod outgoing;
pub mod rest;
pub mod secrets;
pub mod security;
pub mod sieve;
pub mod smtp;
mod tls;

pub use config::{
    AuthKind, Credentials, Security, ServerConfig, ServerSuggestion, suggest_servers,
};
pub use discover::discover_servers;
pub use error::{ErrorKind, SyncError};
