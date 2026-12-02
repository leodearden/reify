//! Conversion of trajectory stdlib `Value`s to and from the pure-Rust core
//! types (profile → `MultiJointSpline`, `ModalResult` → `ModalModel`,
//! mechanism → `MechanismModel`, `EndEffectorTrackData` → `Value`), plus the
//! profile-sampling accessors built on that conversion.

#[cfg(test)]
mod tests;
