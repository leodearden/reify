//! The evaluator adapter (PRD 5.5): a unit evaluated in rounds over the
//! answers its reads have so far, and driven to its end on the core.

pub(crate) mod drive;
mod reader;
mod rounds;
mod state_tests;
mod unbuilt;
