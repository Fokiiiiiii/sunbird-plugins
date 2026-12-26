//! Test root for the modules that make no host call. The plugin crate itself only compiles for
//! wasm (the SDK's allocator), so CI runs these with `rustc --test`.

#[path = "src/pure.rs"]
mod pure;
#[path = "src/special.rs"]
mod special;
#[path = "src/tables.rs"]
mod tables;
