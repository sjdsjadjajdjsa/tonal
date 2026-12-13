# softbuffer 0.4.8, patched for Tonal

Tonal uses this copy through `[patch.crates-io]` in the top-level `Cargo.toml`.
Only the macOS backend (`src/backends/cg.rs`) differs from the crates.io release,
in two places marked `Tonal:`:

1. Frames are tagged with the main display's colour space instead of device RGB.
   With device RGB, Core Animation colour-converted every whole frame on the CPU
   (vImage), which was most of the cost of any animation. Colours are no longer
   converted for wide-gamut screens, so saturated colours look slightly more vivid
   there; greys are unchanged.
2. The last presented frame is kept and handed back with age 1, so Slint's software
   renderer redraws only what changed instead of the whole window. Each frame costs
   one copy: Core Animation gets a copy and the kept buffer starts the next frame.

Measured on an Apple Silicon Mac with the seek bar animating: about 13% CPU before,
about 5% after, with no change in memory.

To update: copy the new release from crates.io here, drop `benches`, the
dev-dependencies and the bench target from `Cargo.toml`, and apply the two changes
again.
