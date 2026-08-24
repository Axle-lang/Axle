# sdl3-axle — SDL3, rewritten in Axle

A window, an event queue, a clock, 3D maths and a complete software 3D
renderer — written in Axle, calling nothing but Win32. **Not a binding.**
There is no `SDL2.dll` to copy, no vcpkg, no `[link] libs = ["SDL2"]`.
Nothing under `tests/programs/` drives SDL any more: this replaced it, and
the two programs that used to bind SDL2 through raw FFI now sit in
`examples/` beside the rest.

The scope is what a 3D game needs, which is roughly what SDL3 covers
minus audio and gamepads: initialisation, a window, input, timing,
asset loading, and — since SDL deliberately stops there — the vector
and matrix maths and the rendering pipeline every SDL-based game has to
bring itself.

```bash
axle build tests/programs/sdl3-axle/examples/spinning_cube -O 2
./tests/programs/sdl3-axle/examples/spinning_cube/target/spinning_cube.exe
```

A textured cube on a tiled floor, lit, depth-tested, at a locked 60 fps.
WASD to move, `Tab` to capture the mouse and look around, `Escape` to
quit.

## Using it

```toml
# your-game/axle.toml
[package]
name = "your-game"

[dependencies]
sdl3 = { path = "../sdl3-axle" }
```

`[link] libs = ["gdi32", "winmm"]` propagates from this crate to your
binary automatically, so a consumer declares nothing.

```axle
use sdl3::{Sdl, SdlError, WindowFlags, Events, Clock, SoftDevice, Camera, Color};

fn main() : i32 {
    try {
        return run();
    } catch e : SdlError {
        Console::println(e.message);
        return 1;
    }
}

fn run() : i32 ! SdlError {
    let sdl = new Sdl()?;
    let win = sdl.createWindow("game", 1280, 720, WindowFlags::resizable())?;
    let clock = new Clock();
    let events = new Events();
    let device = new SoftDevice(1280, 720);
    let camera = new Camera();

    let running = true;
    while (running) {
        events.pump(win, clock.ticks());
        while (events.hasNext()) {
            let e = events.next();
            match e.kind {
                EventKind::Quit => { running = false; }
                _ => {}
            }
        }
        device.setCamera(camera);
        device.beginFrame(Color::black());
        device.drawMesh(mesh, model, texture, material);
        device.endFrame(win);
    }

    device.close();
    events.close();
    clock.close();
    win.close();
    sdl.close();
    return 0;
}
```

**Failure and teardown are both the compiler's business.** A subsystem
that cannot start raises `SdlError` from its *constructor*, so there is
no half-built object to test — an `Sdl` or a `Window` that exists is one
that opened. And anything holding an OS handle or a libc block
implements `Closeable`, so a path that drops one without `close()` is
**E0511**, not a leak found later. Teardown is still written, in reverse
order of construction; what changed is that forgetting it no longer
compiles.

## The map: SDL3 to sdl3-axle

| SDL3 | here |
|---|---|
| `SDL_Init` / `SDL_Quit` | `new Sdl()` / `sdl.close()` |
| `SDL_GetError` | `catch e : SdlError` → `e.message` |
| `SDL_CreateWindow` | `sdl.createWindow(title, w, h, flags)` |
| `SDL_WindowFlags` | `WindowFlags::resizable()` and friends |
| `SDL_DestroyWindow` | `win.close()` |
| `SDL_PumpEvents` | `events.pump(win, stamp)` |
| `SDL_PollEvent` | `events.hasNext()` / `events.next()` |
| `SDL_Event` (a union) | `Event` (one flat struct + `EventKind`) |
| `SDL_LoadBMP` failure | `IOException` from `Bmp::read`; `Bmp::load` answers a checker |
| `SDL_LoadFile` failure | `IOException` from `AssetFile::readAll` |
| `SDL_GetKeyboardState` | `events.isKeyDown(Scancode::W)` |
| `SDL_Scancode` | `Scancode` — same numbering, same meaning |
| `SDL_GetMouseState` | `events.mouseX()` / `mouseY()` / `isButtonDown` |
| `SDL_SetWindowRelativeMouseMode` | `events.setRelativeMouse(true)` |
| `SDL_GetTicks` | `clock.ticks()` |
| `SDL_GetPerformanceCounter` | `clock.counter()` / `clock.frequency()` |
| `SDL_Delay` / `SDL_DelayPrecise` | `clock.delay(ms)` / `clock.delayUntil(us)` |
| `SDL_GPUDevice` | `SoftDevice`, behind the `RenderDevice` trait |
| `SDL_BeginGPURenderPass` … `SDL_SubmitGPUCommandBuffer` | `beginFrame` … `endFrame` |
| `SDL_PushGPUVertexUniformData` (the MVP) | `setCamera` + the `model` argument of a draw |
| `SDL_LoadBMP` | `Bmp::load(path)` |
| `SDL_LoadFile` | `AssetFile::readAll(path)` |
| `SDL_Rect` | `Rect` |
| *(SDL ships no maths)* | `Vec2` `Vec3` `Vec4` `Mat4` `Quat` `Aabb` `Plane` `Frustum` |
| *(SDL ships no renderer for 3D)* | `Mesh` `Primitives` `Texture` `Camera` `Material` `DirectionalLight` |

Kept from SDL's design: the event queue **decoupled from OS messages**
(message → normalised → queued → the game polls); the fixed `kind` /
`timestamp` prefix on every event; the **scancode vs keycode** split, so
`Scancode::W` is the key above `Scancode::S` on an AZERTY keyboard too;
and SDL3's flattening of window events into distinct top-level kinds.

Dropped: the multi-platform driver vtable and `bootstrap[]` (see below),
`dynapi`, every callback API (`SDL_AddTimer`, `SDL_SetEventFilter`,
`SDL_AddEventWatch`) — where SDL calls back, this polls — and the 2D
`SDL_Renderer`, which has no depth buffer and no 3D transform and so
cannot draw a 3D game.

## Layout

Layers, bottom to top. A module never reaches upward.

```
src/
  kernel/   raw.axle      every `unsafe` in the library, in one file
            blob.axle     an owned libc block whose address outlives the call
            wide.axle     UTF-8 to UTF-16 for the Win32 `W` functions
  sys/      win32_types   the Win32 records, as `extern "C" struct`
            win32_layout_check   their sizes and offsets, asserted
            win32_kernel  win32_user  win32_gdi  win32_mm   (one block per DLL)
  core/     init  timer  event  keyboard  mouse  pump
  video/    window  display  +  windows/{class, window, pump, keymap, relative, const}
  math/     vec  mat  quat  geom
  render/   device (trait)  color  vertex  mesh  texture  camera
            soft/{target, present, raster, shade, device_soft}
  io/       file  bmp
examples/   hello_window  spinning_cube  donut3d  mario3d  math_check  proc_check
```

**The examples come in two kinds, and the split is the point.**
`spinning_cube` drives the 3D pipeline — camera, meshes, textures, lights,
the rasteriser. `donut3d` and `mario3d` drive none of it: both own their
renderer and take `SoftDevice::pixels()`, an `i32[]`, filling the window's
framebuffer themselves. A program that already has a renderer should not have
to adopt one to get a window, so the library stays a framebuffer underneath
and says so by shipping two programs that use it that way. `hello_window` is
the smallest thing that opens and closes cleanly; `math_check` and
`proc_check` assert rather than draw, so they can run with no display.

**Objects vs values.** What has identity and a lifetime is a class:
`Sdl`, `Window`, `Events`, `Clock`, `SoftDevice`, `Mesh`, `Texture`,
`Camera`, `RenderTarget`, `Blob`. What is data is a value struct:
`Vec3`, `Mat4`, `Quat`, `Color`, `Vertex`, `Material`, `Event`, `Rect`,
`Aabb`. Free functions appear only in the raw kernel, where the carrier
is context rather than subject.

**Why the rendering seam is a trait and the video seam is not.** SDL
routes every subsystem through a vtable (`SDL_VideoDevice`,
`VideoBootStrap`) because it supports two dozen platforms. On a
Windows-only target that indirection buys nothing and costs a dispatch on
every window operation, so the video seam here is a *file* boundary:
all Win32 lives under `video/windows/`, and porting means adding a
sibling folder. Rendering is different — a second backend is genuinely
reachable — so `RenderDevice` is a real trait with `SoftDevice` behind
it.

## The window procedure

`RegisterClassExW` will not accept a class without an `lpfnWndProc`, and
what that field wants is a *C-callable address*. An Axle function value is
the fat `{ code, env }` pair — that is what lets a capturing lambda and a
bare function share one call shape — and it is not an address `user32` can
invoke. So the class used to be registered with **`DefWindowProcW`
itself**, fetched from `user32.dll` with `GetProcAddress`, and the library
read what it could from the message queue.

`extern "C" (…) => R` is a thin function pointer: one machine word holding
the function's own address, and a named `fn` degrades to it at the
boundary. So `video/windows/win_proc.axle` holds a real window procedure,
and the messages Windows *sends* arrive as messages:

| what | how |
|---|---|
| the window was closed | `WM_CLOSE`, **recorded not obeyed** — the game decides |
| the window was resized | `WM_SIZE`, with the size Windows sent |
| focus gained or lost | `WM_SETFOCUS` / `WM_KILLFOCUS` |
| minimised or restored | `WM_SIZE` with `SIZE_MINIMIZED` |

Input still comes from the queue, which `PeekMessageW` drains every frame:
`WM_KEYDOWN`, `WM_KEYUP`, `WM_CHAR`, `WM_MOUSEMOVE`, the button messages,
`WM_MOUSEWHEEL`. Those are *posted*, and always were reachable.

**Where the state lives.** A window procedure captures nothing — it is
handed a handle and three integers, and Axle has no mutable globals. The
Win32 answer is the window's own user data: a block's address goes in with
`SetWindowLongPtrW` at creation and comes back with `GetWindowLongPtrW` on
every message. That block is an `extern "C" struct`, because two pieces of
code read it at offsets each computes for itself, and it is allocated with
`sizeof<WinProcState>()` so a new field cannot leave the allocation
behind. `WNDCLASSEXW.lpfnWndProc` is declared as the procedure's own type —
`extern "C" (ptr, u32, u64, i64) => i64` — so the class is registered by
naming `windowProc`, and a procedure of the wrong shape is a diagnostic at
that line instead of a stack the OS unwinds wrongly.

**What the procedure may not do.** Throw. The unwind would cross a frame
`user32` owns, which has no landing pad for one — and the compiler refuses
a throwing function at the boundary (E0748) rather than trusting the
author to remember. Anything the procedure does not answer goes to
`DefWindowProcW`, which is what keeps the window behaving like a window.

**What a close now means.** `DefWindowProcW` answers `WM_CLOSE` by
destroying the window; the procedure records it instead. A `Quit` event is
therefore a *request* arriving on a window that is still alive, which is
what lets a game prompt, save, or refuse.

**Proving it without a user.** `examples/proc_check` calls
`Window.selfCheckProc`, which delivers the four sent messages with
`SendMessageW` — synchronous, bypassing the queue — and checks what came
back. It runs headless, in under a second, and it exercises the whole
chain: the class carries our address, the block is reachable from the
callback, the procedure writes through the raw pointer, and the event path
turns the record into events.

**The one remaining cost**: while the user drags the window's edge,
Windows runs a modal message loop and the frame loop does not run. The
procedure now *sees* every `WM_SIZE` that loop generates, so the window is
the right size the instant the drag ends; drawing *during* the drag needs
the game's own render step reachable from inside the procedure, which is a
callback the library does not yet take.

## The rendering pipeline

`render/soft/` is a complete rasteriser: near-plane clipping, perspective
divide, viewport transform, back-face culling, half-space triangle fill
with a depth buffer, perspective-correct attribute interpolation, and
Blinn-Phong shading with one directional light. Three details carry it:

- **Clip before dividing.** A vertex behind the camera has `w <= 0`, and
  in Axle a division by zero *traps* — it does not produce an infinity.
  Triangles are clipped against `w >= 0.0001` first, which also stops
  geometry behind the viewer appearing mirrored in front of it.
- **Interpolate over `w`.** Screen-space linear interpolation of a
  texture coordinate is wrong for any surface not parallel to the
  screen. Attributes are carried divided by `w` and divided back by the
  interpolated `1/w` per fragment — the difference between the floor in
  the screenshot and a 1995 warped one.
- **Depth-test before shading.** A fragment that will lose the depth test
  must not pay for a texture fetch and a lighting evaluation.

The depth buffer stores **reciprocal** depth and the test is
`greater wins`, because only the reciprocal interpolates linearly in
screen space.

## Not covered

Audio, gamepads, touch, clipboard, dialogs, IME, threads, and Linux and
macOS. Also, deliberately, any GPU backend.

That last one is a limit of the language rather than a choice. Modern
OpenGL, Direct3D 11 and 12, and Vulkan all require calling a function
address obtained at run time — `wglGetProcAddress` for GL above 1.1, a
COM vtable slot for D3D — and Axle cannot call an address it did not
link. **OpenGL 1.1 remains open**: its entry points are real named
exports of `opengl32.dll`, so a `GlDevice` could be written against the
existing `RenderDevice` trait with the FFI Axle has today.

Threads are blocked the same way: `CreateThread` needs a callback, and
unlike `WNDCLASSEXW.lpfnWndProc` there is no OS-provided function that
does the right thing. The library is single-threaded, which is what SDL
requires for video and events anyway.

Two smaller deviations from SDL's surface: there is no `SDL_GetError`
equivalent at all — a failure is raised where it happens and carries its
own message, so nothing has to be read back out of a global afterwards —
and display enumeration covers the primary monitor only
(`EnumDisplayMonitors` takes a callback; `EnumDisplayDevicesW` does not
and would fit, but is not written).

## Notes for anyone extending this

Three language rules shape the signatures here:

- **A `pub const` does not cross a crate boundary** (`E0035`). Anything a
  consumer needs as a constant is exposed as a static method
  (`WindowFlags::resizable()`) or an `enum` (`Scancode`, `EventKind`),
  both of which do cross.
- **Storing a parameter into a field or an array element needs `own`**
  (`E0513` otherwise) when the parameter is a *reference* or a value that
  owns a resource. A plain value struct — `Vertex`, `Vec3`, `Event` — is
  copied into the slot and needs no keyword.
- **`mut` on a class parameter is rejected as never-mutated** (`E0281`):
  calling a mutating method through it is not a mutation *of the
  binding*.

One shape stays out of reach, and the code works around it on purpose:
**a payload-bearing `enum` cannot carry another payload-bearing `enum`**.
A variant payload takes a scalar, a payload-free `enum`, a `string`, an
owning object, a `Shared`/`Weak` handle or a dynamic array — which is
enough for `Event` to become a real tagged union whenever someone wants
to do that work; it is a flat struct with a `kind` today
(`core/event.axle`) because that is what it was written as.

Releasing a resource is `defer`'s job wherever a function has more than
one way out — `Bmp::read` has six, and one `defer data.close()` covers
them all. The compiler enforces the release either way: every `Blob`,
`Window`, `Sdl`, `Events`, `Clock` and `SoftDevice` implements
`Closeable`, so a path that drops one without closing is **E0511**.
