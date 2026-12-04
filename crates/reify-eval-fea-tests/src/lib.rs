//! Integration-test-only crate. `tests/` holds two kinds of FEA test file:
//!
//! - engine-driven e2e files, which compile `.ri` source and evaluate it
//!   through an `Engine` on a synthetic mesh;
//! - seam-level files, which also call a trampoline directly with hand-built
//!   `value_inputs`: `buckling_element_order_dispatch`, `buckling_mode_shape`,
//!   `buckling_option_unsupported`, `modal_compute_node` and the
//!   `solve_elastic_static_{e2e,anisotropic_e2e,heterogeneous_e2e}` files.
//!   A hand-built options value comes from `reify_test_support::stdlib_defaults`,
//!   so each declared default in it is the `.ri`'s.
