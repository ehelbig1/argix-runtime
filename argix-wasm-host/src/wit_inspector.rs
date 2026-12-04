//! Re-export shim for the extracted `argix-wit-inspector` crate.
//!
//! Inspector logic moved to `argix-wit-inspector` so the controller's
//! `argix-compilation` crate can call `inspect_component` without
//! depending on this worker bin/lib (which would invert the dependency
//! direction — worker is the WASM runtime executor, the compiler is
//! upstream of it). All public symbols (`CapabilityWorld`,
//! `ComponentInspection`, `inspect_component`, `validate_capability_level`)
//! continue to resolve via `crate::wit_inspector::*` for runtime.rs and
//! lib.rs callers.

#![allow(unused_imports)]

pub use argix_wit_inspector::*;
