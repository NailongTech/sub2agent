//! Runs the Go packages and this crate on the same input and compares.
//!
//! `tests/go` is the Go half. Without `go` these tests check nothing: they
//! say so on stderr, and fail where CI is set.

// clippy.toml allows these in test functions only, not in their helpers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod config;
mod crypto;
mod go;
mod json;
mod names;
mod syncpolicy;
