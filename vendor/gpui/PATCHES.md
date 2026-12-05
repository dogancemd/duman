# Local GPUI patches

This is GPUI 0.2.2 from crates.io (Apache-2.0, see `LICENSE-APACHE`), used
through `[patch.crates-io]` in the workspace `Cargo.toml`. The `examples` and
`tests` folders and their manifest entries were left out.

## Changes

- `src/platform/windows/directx_devices.rs`: keep the Direct3D 11 device
  created while probing the GPU adapter instead of creating a second one.
  Ported from upstream GPUI 0.3 (`gpui-pre-windows` 0.3.10). Device creation
  takes ~500 ms on an RTX 5070 Laptop GPU, so this saves about that much at
  every launch.
- `src/taffy.rs`: type two float literals as `f32`. Rust 1.96 warns that
  the old `f32` fallback will become a hard error (rust-lang/rust#154024).

Drop this copy when moving to a GPUI release that includes both changes.
