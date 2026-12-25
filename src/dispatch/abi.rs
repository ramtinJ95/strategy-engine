//! What the engine, its VM in vm.cpp and the strict checker must agree on.
//! The checker binary and build.rs include this file by path, so it uses
//! nothing from the engine.

macro_rules! luau {
    () => {
        "0.748"
    };
}

/// The Luau release both the VM and the checker are built from.
pub const LUAU: &str = luau!();

/// The one line a checker prints for a module it accepts.
pub const CHECKED: &str = concat!("dispatch-check/3 Luau ", luau!(), " ok");

/// How many values a host function takes; vm.cpp is built with it.
pub const ARGS: usize = 5;
