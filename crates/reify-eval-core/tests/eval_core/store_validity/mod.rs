//! Store validity, walked exhaustively over small designs: after every
//! short sequence of requests a host can make on a family of snapshots, a
//! core built on the session's store answers every path of every snapshot
//! of the family as a core on an empty store does (contract 4.2, 5.1, 6);
//! and where the host leaves each request live until the next, so that an
//! edited snapshot inherits (contract 4.4), every answer it is told is one
//! too. The gate walks sessions of two asks; `store_validity_wider`, in
//! the offline deep-test lane, walks three.
//! What it covers, its bounds and how to read a failure:
//! .claude/skills/eval-core-store-validity/SKILL.md.

pub(crate) mod families;
mod family;
mod fresh;
pub(crate) mod gate;
mod inheriting;
mod probe;
mod reached;
mod session;
mod walk;
