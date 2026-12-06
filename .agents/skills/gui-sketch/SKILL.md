---
name: gui-sketch
description: Draw a new or changed desktop-app UI, with options side by side, as `mu-gui --shots` scenes and get the owner's pick before building it. Use before implementing any new UI in crates/mu-gui.
---

# Sketch UI as scenes

Visual choices are the owner's. Draw the options, show them, build the one picked.

1. **Add scenes.** A scene is a `Scene` in the area's file under `crates/mu-gui/src/scenes/`: one file per area, and a new state is a new `Scene`, not a new area. Options are scenes named `<thing>: A`, `<thing>: B`.
2. **Draw with what exists.** UI that is not built yet uses the view helpers in `crates/mu-gui/src/views/mod.rs` and the theme values (`theme::ty`, `theme::metrics`). Add no new size or colour. Apple's HIG is the reference.
3. **Render.** On Linux: `offload run --fetch target/shots -- sh -c 'cargo run -p mu-gui --features shots --locked -- --shots target/shots <filter>'`, with the GPUI libraries installed first as `scripts/gui-checks.sh`'s job does. For macOS text rendering use `offload run --os macos --fetch target/shots -- …`. `<filter>` keeps the scenes whose area or name contains it.
4. **Ask.** Show the sheets and ask with `ask`: one option per scene, the PNG paths in the context. Wait for the pick; do not build before it.
5. **Build and clean up.** After the build, delete the option scenes that lost and keep one scene of the built state.
