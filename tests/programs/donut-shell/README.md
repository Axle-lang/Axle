# donut-shell — native software 3D

A spinning, shaded 3D torus rendered in the terminal in **pure Axle** —
no graphics library, no GPU. It's the classic proof that real 3D is just
maths: rotation, perspective projection, a depth buffer, and lighting.

## Build & run

```bash
axle run tests/programs/donut-shell        # press Q to quit
# or: axle build tests/programs/donut-shell -o donut.exe && ./donut.exe
```

## How it works

For every point on the torus surface (sampled by two angles — `theta`
around the tube, `phi` around the ring) each frame:

1. **Rotate** the point by the two animation angles (sine/cosine
   rotation about the X and Z axes).
2. **Project** it to the screen with perspective (`1/z`), scaling the
   horizontal axis about twice the vertical so the donut stays round in
   a terminal whose cells are ~2:1.
3. **Depth-test** against a `f64` z-buffer (one inverse-depth per screen
   cell), keeping only the nearest sample — this is what carves out the
   hole and the self-occlusion.
4. **Shade** by the Lambert term (surface normal · light), quantised to
   a 0..11 brightness that picks a character from the `.,-~:;=!*#$@`
   ramp and a warm 256-colour fire gradient.

All `f64`: `std::numeric::math::{sin, cos}` and `floorToInt` for the
float→pixel step; the buffers are `malloc<f64>` / `malloc<i32>`.

Modules are grouped into folders; a `use` that crosses folders is written
from the source root with a `crate::` prefix (like Rust).

```
src/
  main.axle          the animation loop
  config.axle        screen, torus geometry, projection, animation
  platform/
    term.axle        sleep + raw key polling (FFI) + ANSI screen control
  gfx/
    color.axle       brightness 0..11 → coloured glyph
    frame.axle       the z-buffered software renderer + the frame buffer
```

## Why software, not raylib

Axle's FFI marshals scalars, pointers and strings — it does **not** pass
C structs by value. raylib's API is built on by-value `Vector3` /
`Color` / `Camera3D` / `Rectangle`, so binding it would need a C shim
layer flattening every struct into scalar arguments, plus linking raylib
and OpenGL. Software rendering needs none of that: the maths is the
engine, and the terminal is the framebuffer.
