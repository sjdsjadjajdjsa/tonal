# softbuffer 0.4.8, patched for Tonal

Tonal uses this copy through `[patch.crates-io]` in the top-level `Cargo.toml`.
Only the macOS backend (`src/backends/cg.rs`) differs from the crates.io release,
in two places marked `Tonal:`:

1. Frames are tagged with the colour space of the window (that is, of the screen
   it is on), checked before every frame, instead of device RGB. With device RGB,
   or any space that doesn't match, Core Animation colour-converts every whole
   frame on the CPU (vImage), which was most of the cost of any animation. The
   space used to be read once from the main display at startup, so a window on
   another screen, or a display profile that changed while Tonal ran, brought the
   conversion back (about 8% of the main thread on a live theme). Colours are not
   converted for wide-gamut screens, so saturated colours look slightly more vivid
   there; greys are unchanged.
2. Frames go to the screen at most 60 times a second. Without this, animations
   redraw the whole window at the display's refresh rate (255 Hz on some
   monitors). With a song playing and the pointer over the player bar, CPU went
   from about 54% to about 23%.

Don't hand frames back with an age above 0 (reusing the last frame so Slint only
redraws what changed). Tried in 0.12.0: Slint's partial redraws drew icons and
images slightly differently from frame to frame where animations overlapped them,
so the player bar and equalizer flickered under the pointer.

To update: copy the new release from crates.io here, drop `benches`, the
dev-dependencies and the bench target from `Cargo.toml`, and apply the two changes
again.
