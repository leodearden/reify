//! The evaluation core driven through its public interface, as a host and
//! as a kind author see it (docs/evaluation-core-contract.md, Part A).
//! Layout: toy.rs holds what several tests share (the toy kinds, the toy
//! kernel, host-side helpers); probe.rs holds the probe, the logging
//! view-opener several tests share; each other module holds the tests of
//! one subject, with any kind only one of its tests uses.

mod belonging;
mod bindings;
mod bodies;
mod budgets;
mod building;
mod children;
mod contents;
mod cycles;
mod debug_mode;
mod ending;
mod failures;
mod growth;
mod hash;
mod inheritance;
mod inherited_children;
mod last_waiter;
mod limits;
mod must_not_compile;
mod nested_views;
mod outside;
mod outside_kinds;
mod probe;
mod reading;
mod rested_on;
mod roots;
mod sections;
mod seeding;
mod sequences;
mod snapshots;
mod store;
mod store_validity;
mod store_validity_wider;
mod structure;
mod t_model;
mod toy;
mod two_places;
mod views;
