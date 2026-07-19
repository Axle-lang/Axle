# mario3d — a 2D platformer in an SDL2 window

A side-scrolling Mario-style platformer written in Axle and drawn into an
**SDL2** window: the game renders into a CPU framebuffer (filled
rectangles) that is uploaded to a streaming texture each frame. Run, jump
between platforms and pipes, collect coins, stomp goombas, mind the pits,
and reach the flag.

## Controls

| Key                 | Action                       |
|---------------------|------------------------------|
| `←` `→` or `A` `D`  | move                         |
| `Space` / `W` / `↑` | jump                         |
| `Esc` / close       | quit                         |

Stomp a goomba from above to beat it; a side hit costs a life. Coins and
beaten goombas raise the counter. Reach the green flag to win.

## Prerequisites

SDL2 installed and its shared library next to the binary. With vcpkg on
Windows:

```bash
vcpkg install sdl2:x64-windows
```

`axle.toml` points `[link] paths` at the vcpkg `lib` directory; copy
`SDL2.dll` next to `target/mario3d.exe` (or put it on `PATH`).

## Build & run

```bash
axle run            # from this directory
# or
axle build tests/programs/mario3d
cp <sdl2>/bin/SDL2.dll tests/programs/mario3d/target/
./tests/programs/mario3d/target/mario3d.exe
```

## Architecture

```
axle.toml   [link] libs = ["SDL2"]
config      screen, tile size, physics, tile codes, states
sdl         FFI bindings to SDL2 + framebuffer / keyboard helpers
level       the tile grid (ground, pits, pipes, ? blocks) + collision spans
player      pixel-space AABB: run/jump physics, per-axis tile collision
game        the World: input, enemies, coins, goal, lives, camera
render      draw tiles / coins / goombas / the Mario sprite + HUD, scrolled
main        SDL window + the frame loop
```

## How it works

- **Tile world.** The level is a grid of tile codes; ground, pipes,
  bricks and `?` blocks are solid. Collision sweeps the tiles the player
  box overlaps, one axis at a time (move X, resolve; move Y, resolve), so
  the player slides on walls and lands cleanly.
- **Responsive jumping.** A jump press is buffered for a few frames and
  may fire for a few frames after leaving the ground (coyote time).
- **Rendering.** Everything is a filled rectangle in an ARGB framebuffer,
  offset by a horizontal scroll camera that follows the player; the hero
  is a small multi-rectangle sprite. The buffer is uploaded to a
  streaming SDL texture and presented each frame. Keyboard is read from
  `SDL_GetKeyboardState`.

All gameplay is pixel-space `f64`; coins and enemies live in raw parallel
buffers, so there is no per-frame allocation in the loop.

## Notes / limitations

- `axle.toml`'s lib path is machine-specific; runtime DLL/.so deployment
  is manual.
- The HUD is squares (coins / lives), not text.
