# donut3d — a real window with real 3D, from Axle

Opens an **SDL2** window and software-renders a spinning, shaded 3D torus
into a GPU texture each frame — rotation, perspective, a z-buffer, and
Lambert shading, all in Axle. This is the GPU-window counterpart to the
terminal [`donut-shell`](../donut-shell) demo, and the first program to
drive a real C library through Axle's project/dependency system.

## Prerequisites

SDL2 (development library) installed, and `SDL2.dll` (Windows) /
`libSDL2.so` (Linux) / `libSDL2.dylib` (macOS) reachable at run time.

On Windows with vcpkg:

```bash
vcpkg install sdl2:x64-windows
```

Then point the manifest at its `lib` directory (see `axle.toml`) and put
`SDL2.dll` next to the built binary (`target/`), or on `PATH`.

## Build & run

```bash
axle run            # from this directory (builds target/donut3d, then runs)
# or:
axle build tests/programs/donut3d
cp <sdl2>/bin/SDL2.dll tests/programs/donut3d/target/
./tests/programs/donut3d/target/donut3d.exe
```

Close the window to quit.

## How it works

```
axle.toml   [link] libs = ["SDL2"], paths = ["<sdl2>/lib"]
config      window size, torus geometry, projection, animation
sdl         FFI bindings to SDL2 + raw-pixel / pointer helpers
scene       the z-buffered software renderer (writes ARGB pixels)
main        init SDL, create window/renderer/texture, the frame loop
```

Each frame: clear the pixel buffer and z-buffer, walk the torus surface
(two angles), rotate / project / depth-test each point, shade it by
`normal · light`, and write an ARGB pixel. The buffer is uploaded to a
streaming texture (`SDL_UpdateTexture`) and presented
(`SDL_RenderCopy` + `SDL_RenderPresent`). Events are polled into a raw
scratch buffer; `SDL_QUIT` ends the loop.

## Why this binds cleanly (and raylib would not)

SDL2's API is **handle- and pointer-based**: every window / renderer /
texture is an opaque pointer, and everything else is scalars, strings, or
pointers to buffers — exactly what Axle's FFI marshals. No C structs
cross by value. The pixel buffer and the `SDL_Event` are raw `libc`
allocations addressed through typed pointers (`ptr<i32>` / `ptr<f64>`) in
`unsafe` blocks.

A library whose API passes structs **by value** (e.g. raylib's
`Vector3` / `Color` / `Camera3D`) would need a thin C shim flattening
those into scalar arguments first.

## Notes / limitations

- `axle.toml`'s `paths` is machine-specific (no `pkg-config` / vcpkg
  integration yet) — edit it for your SDL2 install, or pass
  `--lib-path <dir>` to `axle build` / `axle run`.
- Runtime DLL/so deployment is manual for now (copy it next to the
  binary).
