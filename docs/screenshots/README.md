# Screenshots

Rendered from the real app against a made-up library of fourteen games (fake PE files
with real DLL names and version resources, so the scanner really scans them). The games
and numbers are invented; nothing here is from a real machine.

To render them again into a folder of your choice, then copy over the ones that changed:

```bash
cargo build -p upscaler-manager --features screenshots
SLINT_BACKEND=winit-software xvfb-run -a target/debug/UpscalerManager --screenshots /tmp/shots
```

The fixture lives in `crates/upscaler-manager/src/fixture.rs` and only builds with the
`screenshots` feature.
