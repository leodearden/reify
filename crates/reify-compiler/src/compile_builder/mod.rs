// phase submodules populated in later steps

pub(crate) mod aliases_phase;
pub(crate) mod auto_type_param_phase;
pub(crate) mod ctx;
pub(crate) mod defs_phase;
pub(crate) mod dot_chain_lint;
pub(crate) mod entities_phase;
pub(crate) mod enums_phase;
pub(crate) mod fields_phase;
pub(crate) mod forall_walk;
pub(crate) mod functions_phase;
pub(crate) mod hash;
pub(crate) mod names_phase;
pub(crate) mod post_passes;
pub(crate) mod pre_pass;
pub(crate) mod priv_redundant_lint;
pub(crate) mod purpose_application;
pub(crate) mod reserved_name_lint;
pub(crate) mod resolution_context;
pub(crate) mod shadow_lint;
pub(crate) mod sketch_unsupported;
pub(crate) mod specialization_scope_check;
pub(crate) mod stdlib_shadow_lint;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod traits_phase;
pub(crate) mod units_phase;
