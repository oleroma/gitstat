//! What the PC and the phone share: the tree layout and the commits it lays out. The PC uses it
//! as a crate; the phone through `phone.rs`, a native library it loads.

pub mod chrono;
pub mod commits;
pub mod github;
pub mod graph;
pub mod health;
pub mod news;
pub mod phone;
pub mod phone_github;
pub mod repo_config;
pub mod status;
