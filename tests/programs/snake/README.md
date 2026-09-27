# Snake

A real-time terminal Snake game written in Axle, laid out as a real
multi-file project: one concern per module, wired together with local
`use` imports.

## Build & play

```bash
axle run tests/programs/snake
# or: axle build tests/programs/snake -o snake.exe && ./snake.exe
```

Steer with the arrow keys or `WASD`; press `Q` to quit. Eat the `*` to
grow and score; you lose on a wall or on yourself.

## Architecture

The sources are grouped into folders by role. A `use` that crosses
folders is written from the source root with a `crate::` prefix (like
Rust); the compiler folds the whole set into one program (dependencies
first) and builds a single binary.

```
src/
  main.axle           game loop: render → sleep → input → tick
  config.axle         board size, speed, direction codes
  platform/
    term.axle         sleep + raw key polling (FFI to conio) + ANSI control
    input.axle        decode a waiting keystroke into a direction
  model/
    point.axle        a mutable grid coordinate
    snake.axle        the snake body (two i32[] buffers, tail-first)
    food.axle         random food placement on a free cell
    game.axle         the rules: eat / grow / collide / end
  gfx/
    render.axle       draw one frame into a StringBuilder, blit from home
```

The dependency graph is acyclic (`config` / `platform` / `point` are
leaves, `game` sits above the model, `render` / `main` on top), so the
modules compose cleanly with no forward-reference surprises.

## How the terminal pieces work

- **Raw input** binds the C runtime's `_kbhit` (is a key waiting?) and
  `_getch` (read one key, no echo) via `@link(symbol = …)` — plain FFI against
  libraries the binary already links. Arrow keys arrive as a two-byte
  `0`/`224` prefix plus a scan code.
- **Timing** binds the runtime's `__axle_sleep` for the frame period.
- **Drawing** emits ANSI escape sequences (`\u{1b}[…]`) to clear, home
  the cursor, and hide/show it. Each frame is the same size, so the
  renderer overdraws from the home position — no full clear, no flicker.
