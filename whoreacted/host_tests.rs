//! Test root for the logic that makes no host call. The plugin crate itself only compiles for
//! wasm (the SDK's allocator), so CI runs this with `rustc --test`.

#[path = "src/pure.rs"]
mod pure;
