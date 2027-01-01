pub mod archive;
pub mod binary_patch;
pub mod catalog;
pub mod detect;
pub mod disc;
pub mod download;
pub mod error;
pub mod installer;
pub mod state;
pub mod switch;
pub mod sync;
pub mod update;

pub use error::{CoreError, Result};
