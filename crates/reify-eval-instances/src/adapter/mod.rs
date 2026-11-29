//! The evaluator adapter (PRD 5.5): a cell's unit evaluated in rounds over
//! the answers its reads have so far.

mod reader;
mod rounds;
mod state_tests;
mod unbuilt;

pub(crate) use rounds::{Next, Rounds};
pub use unbuilt::Unbuilt;
