# Tetris

A colour terminal Tetris written in Axle, laid out as a real
multi-file project: one concern per module, wired with local `use`
imports.

## Build & play

```bash
axle run tests/programs/tetris
# or: axle build tests/programs/tetris -o tetris.exe && ./tetris.exe
```

| Key            | Action        |
|----------------|---------------|
| `A` / `←`      | move left     |
| `D` / `→`      | move right    |
| `W` / `↑`      | rotate        |
| `S` / `↓`      | soft drop     |
| `Space`        | hard drop     |
| `Q`            | quit          |

Clear lines to score (100 / 300 / 500 / 800 for 1–4 lines at once); the
game ends when a new piece can't fit.

## Architecture

The sources are grouped into folders by role. A `use` that crosses
folders is written from the source root with a `crate::` prefix (like
Rust); the compiler folds the whole set into one program (dependencies
first) and builds a single binary.

```
src/
  main.axle           game loop: render → sleep → input → gravity
  config.axle         well size, timing, action codes, scoring
  platform/
    term.axle         sleep + raw key polling (FFI to conio) + ANSI control
    input.axle        decode a keystroke into an action
  model/
    tetromino.axle    the seven pieces × four rotations, as 4×4 bit-masks
    board.axle        the well: a grid of colour ids, with line clearing
    game.axle         the rules: falling piece, collisions, locking, scoring
  gfx/
    render.axle       draw one frame
    color.axle        colour id → painted two-character cell (ANSI bg)
```

The dependency graph is acyclic, so the modules compose with no
forward-reference surprises.

## How it works

- **Pieces as data.** Each of the seven tetrominoes stores its four
  rotations as a 16-bit mask over a 4×4 box. Bits are read with plain
  integer arithmetic (`(mask / pow2(b)) % 2`), so no bitwise operators
  are needed; `pieceCellCol` / `pieceCellRow` walk the four set bits to
  yield the piece's cells.
- **Colour.** Each piece has a colour id (1–7); `color::cell` paints a
  filled cell as two spaces with an ANSI background colour and a reset.
  Cells are two characters wide so the well reads square in a terminal.
- **Raw input** binds the C runtime's `_kbhit` / `_getch` via
  `@link(symbol = …)` — plain FFI. Arrow keys arrive as a two-byte `0`/`224`
  prefix plus a scan code.
- **Timing.** A ~40 ms frame keeps input responsive; gravity drops the
  piece one row every twelve frames. The whole frame is built into one
  string and overdrawn from the cursor-home position — no flicker.
