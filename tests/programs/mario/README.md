# Mario

A colour terminal side-scrolling platformer in Axle — a complete
Mario-style game: run, jump, stomp goombas, grab coins, bump `?`
blocks, clear the pits, and reach the flag. Laid out as a real
multi-file project, one concern per module.

## Build & play

```bash
axle run tests/programs/mario
# or: axle build tests/programs/mario -o mario.exe && ./mario.exe
```

| Key                | Action  |
|--------------------|---------|
| `A` / `←`          | move left  |
| `D` / `→`          | move right |
| `W` / `↑` / `Space`| jump    |
| `Q`                | quit    |

Stomp a goomba from above to defeat it (+200); a side hit costs a life.
Coins score 100; a `?` block bumped from below yields a coin (+200) and
becomes spent. Fall in a pit or run out of lives and it's game over;
touch the flag at the end to win.

## Architecture

The sources are grouped into folders by role. A `use` that crosses
folders is written from the source root with a `crate::` prefix (like
Rust); the compiler folds the whole set into one program (dependencies
first) and builds a single binary.

```
src/
  main.axle           game loop: render → sleep → drain input → step
  config.axle         geometry, fixed-point physics, tiles, action codes
  platform/
    term.axle         sleep + raw key polling (FFI) + ANSI screen control
    input.axle        decode a keystroke into an action
  world/
    level.axle        the tile grid, built by coordinate; mutable
    world.axle        the rules: physics, blocks, coins, stomps, deaths
  entities/
    player.axle       the hero: state + its own movement / collision
    enemies.axle      the goombas, stored as parallel fixed-point arrays
  gfx/
    render.axle       HUD + the camera's slice of the world
    color.axle        tile / sprite → coloured glyph (ANSI foreground)
```

The dependency graph is acyclic; the camera follows the player across a
level far wider than the viewport.

## How it works

- **Real, textured sprites.** The hero is a 2×3 figure (red cap, skin
  face, blue overalls) and goombas are 2×2 (brown head with eyes); each
  world cell is two characters wide, so entities are four-character
  figures, not single glyphs. Terrain carries texture rather than flat
  colour — a ground surface is grass over soil (an upper-half block),
  pipes are ridged, bricks show mortar — drawn with 256-colour SGR and
  one-column box-drawing glyphs.
- **Responsive jumping.** A jump press is **buffered** for a few frames
  and may fire for a few frames after leaving the ground (**coyote
  time**), so a press that lands a frame early — or just after stepping
  off a ledge — still jumps. This is what makes it feel playable rather
  than dropping inputs.
- **Fixed-point physics.** Positions and velocities are in subunits
  (one cell = 16). Gravity, the jump impulse, run acceleration, and
  friction move sub-cell amounts each frame for a smooth arc while the
  world stays a tile grid. Collision is a multi-cell AABB resolved one
  axis at a time — move, then snap the whole box out of any wall / onto
  the floor / under the ceiling — spanning every cell the body covers.
  The level is tuned so every pipe (two tall) and pit (four wide) is
  clearable with a running jump.
- **Enemies** walk, fall under gravity, turn at walls *and* at ledges
  (so they keep to their platform), and despawn in pits.
- **Drawing & input.** The frame is built into one string and overdrawn
  from the cursor-home position, so there is no flicker. Raw keyboard
  via FFI (`_kbhit` / `_getch`), timing via `__axle_sleep`.
