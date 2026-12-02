//! Store validity, walked exhaustively over small designs: after every
//! short sequence of requests a host can make on a family of snapshots, a
//! core built on the session's store answers every path of every snapshot
//! of the family as a core on an empty store does (contract 4.2, 5.1, 6).
//! What it covers, its bounds and how to read a failure:
//! .claude/skills/eval-core-store-validity/SKILL.md.

mod families;
mod family;
mod gate;
mod probe;
mod reached;
mod session;
mod walk;
