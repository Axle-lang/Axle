# Changelog

All notable changes to the Axle compiler are documented here. This changelog is
written for people who *use* the language: new capabilities, breaking changes,
notable speedups, and correctness fixes that can change a program's behaviour.
Internal refactors, CI plumbing, and test-infrastructure churn are omitted.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and
the project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Pre-1.0, a minor bump may carry a small breaking change; each one is called out
under **Breaking**.


## [Unreleased]

## [0.26.3] - 2027-01-02 — Eight memory and evaluation fixes, and `&x` only in `unsafe`

### Breaking

- **`&x` needs an `unsafe` block.** Taking the address of a variable, a field or an array element was accepted anywhere, and so was the `*` that reads or writes through it, though nothing checks that the value is still there. Both are refused outside `unsafe { … }` with `E0707`, as a `ptr<T>` is. To migrate, pass the value itself, since an object or an array passed to a function is lent and not copied, or put the lines in `unsafe { … }` when the address is for a C function. `*handle` on a `Shared<T>` stays allowed everywhere.

### Fixed

- **A `let` written through its address reads the same at every optimisation level.** After `let a = 5; unsafe { *(&a) = 6; }`, `a` was 6 at `-O 0` and 5 from `-O 1`.
- **A part of a shared object can no longer be given to a second owner.** With `s : Shared<Spare>`, `self.one = s.card()` was accepted when `card` returns a field of the object, and the card was freed twice. It is now refused with `E0513`, as it already was without the `Shared`. Keep the `Shared` itself, or store a new object made from the card.
- **An enum that carries an array no longer frees objects that belong to somebody else.** After `k[0] = hand.cards[0]; let d = Deal::Full(k);`, the card was freed with `d` and again with `hand`, or read after it was freed. The enum now frees the objects only when every array given to it was their only holder.
- **An argument is read before the text written after it is made.** `show(counter.n, counter.rename())` ran `rename` first, so `show` received the new `n`. Every operand is now evaluated from left to right, whether or not one of them makes a text. Code that relied on the old order prints another value.
- **An array or a text keeps its value when a later operand replaces it.** In `look(note.numbers, note.renumber())`, the function read freed memory when `renumber` stored a new array into `numbers`. So did `note.text + note.rename()`, a text in `==` or in `"${...}"`, and a struct whose array was replaced. Each now reads the value it was given. As long as a program has such a call, every array replaced in that field stays in memory until the program ends (#804). To avoid it, pass a copy: `look([...note.numbers], note.renumber())`.
- **An object passed to a function out of an array no longer stops the array from releasing what is replaced.** With `price(hand.cards[0])` or `hand.cards[0].cost()` anywhere in a program, each `hand.cards[0] = new Card(i);` left the old card in memory. It is now released, unless the function keeps the card or something may replace it during the call.
- **A struct replaced in an array held by a field is released.** `shelf.rows[0] = Row { numbers: new i32[4] };` left the numbers of the old row in memory each time, and so did replacing the whole array. An array of structs in a local variable was already right.
- **An array given away on one path releases its objects on the others.** After `if (c) { hand.cards = k; }`, the objects in `k` stayed in memory each time `c` was false. The same held for an array given to a function that takes it with `own`, to a constructor or to an enum value.

## [0.26.2] - 2027-01-01 — Eight memory fixes for arrays, objects and recursion, and better hovers, colours and import errors in the editors

### Changed

- **The editors colour a program by what each thing is.** VS Code and the JetBrains IDEs share one set of colours, in a dark and a light version: a type, a function, a field, a variable and a constant each have one colour wherever they are written. The colours are there before the first analysis, and nothing is underlined until you follow a name.
- **The language server keeps less in memory.** Files that the entry of the project does not import each kept a copy of the whole project while they were open. At most two programs are kept now, and a file is analysed again when you go back to it.

### Fixed

- **What a recursive function returns is released by its caller.** With `fn rows(n : i32) : i32[] { if (n == 0) { return new i32[40]; } return rows(n - 1); }`, every array it returned stayed allocated until the program ended. The same happened with an object, an array of objects, a `string` and a function value, and with two functions that call each other.
- **An array replaced in a field is released even when functions pass on what a getter returned.** With `fn cellsOf(r : Ring) : i32[] { return r.raw(); }` anywhere in the program, or one call through a trait that returns text, an array or an object, each `self.cells = bigger;` in a class with a getter for `cells` kept the old array until the program ended. Only a result still read after the replacement keeps it now.
- **An array replaced in a field is released when a constructor only reads it.** With `Reader(items : i64[]) { self.n = items.length; }` and `new Reader(list.items)` anywhere in the program, each `self.items = bigger;` kept the old array, and everything it held, until the program ended.
- **Reading one buffer while filling another no longer keeps the arrays they grew out of.** One call such as `pack(from.data, mut out)`, in any function, even one that never runs, was enough to keep every replaced array of that class. They are now released when `from` and `out` cannot be the same object.
- **An object given away on one path and returned on another is released by the caller.** With `fn pick(own c : Card, n : i32) : Card { if (n == 0) { return same(own c); } return c; }`, every object it returned stayed allocated until the program ended, whichever path ran. The same happened when the other path stored the object in a field, and with a name declared in the function.
- **An object made for a call inside `? :` or `match` is released when the call returns a `Shared<T>`.** In `let held = c ? lock : pick(lock, new Item());`, the item stayed allocated until the program ended, and its `drop()` never ran.
- **The objects of an array are released when it is replaced, even if the array was passed to a function.** One call such as `count(shelf.cells)` anywhere in the program was enough to keep every `Cell` that `self.cells = [...]` or `self.cells[0] = new Cell(2)` replaced. Only a function that keeps one of the objects, or that can replace the array while it reads it, has this effect now.
- **An array field that takes one of two new arrays releases the one it held.** After `self.cells = c ? new i32[8] : new i32[9];` anywhere in the program, no array of that field was ever released, and neither were the objects in it. The same happened with `match`.
- **A `finally` can give away an object it makes when the `try` returns.** `try { return a; } finally { eat(new Card(1)); }` stopped the build with an internal error, and so did a `break` or a `continue` that leaves the `try`.
- **Hovering a method shows its own documentation.** It showed the one of the class around it, and a field or an enum variant did the same.
- **Every word of a `use` line can be hovered and followed.** In `use crate::geometry::disc::Disc;`, `geometry` and `disc` lead to their module and `Disc` to its declaration. Paths are shown from the root of the project.
- **An import that leads nowhere is reported once, where it is written.** The editor said `E0014`, `E0015` or `E0017` on every line that used the name, and never why. It says which module or which package is missing, and does not grey out names used in code it could not read.
- **Parameter names are shown in front of the right argument.** The ones of a static method were shifted by one. An argument that already has the name of its parameter shows none.

## [0.26.1] - 2027-01-01 — Large programs build fast again, a wrong read at `-O 2` is gone, and six memory fixes

### Fixed

- **Building a large program no longer takes minutes and gigabytes at `-O 1` and above.** Split into several codegen units, a program where many small functions call each other grew out of proportion: one went from 190 s and 5.2 GB to 6.5 s and 0.55 GB. Version 0.26.0 is the only one concerned; `--codegen-units 1` avoided it.
- **An array replaced in a field is released even when a function reads the field beside an address.** With `fn holds(raw : u8[], n : i64) : bool { unsafe { return raw.length == *(&n); } }` called on `self.data` anywhere in the program, each `self.data = bigger;` kept the old array until the program ended. Only the value whose address is taken is concerned now.
- **An object made for a call inside `? :` or `match` is released when the call hands another argument back.** With a method that ends with `return self`, the item of `let r = c ? desk : desk.add(new Item());` stayed allocated until the program ended, and its `drop()` never ran. The same happened with a function that returns the text it was given. A call that returns a `Shared<T>` still does.
- **A function that reads an object through another one gets the right value at `-O 2`.** `fn deep(m : Mid) : i32 { return m.leaf.v; }` could return garbage when it was not inlined: the write of `v` before the call was removed. The same happened with an element of an array of objects and with a `T[N]` parameter returned as it is.
- **What the operand of `synchronized` makes is released.** In `synchronized (pick(m, new Node())) { … }`, and in a `match` or a block written there, the object made to find the lock stayed allocated until the program ended.
- **The objects of a `T[N]` written in an argument are released.** `sum([new Card(1), new Card(2)])` and `[new Card(1), new Card(2)][k].v` kept their objects until the program ended. A choice between two such arrays, and one given with `own` or handed to a task, still do.
- **An element taken from an array literal and kept by an object is destroyed once.** In `new Hand(first([new Card(1), new Card(2)]))` and `new Hand(own [new Card(1), new Card(2)][0])`, destructors ran again on freed memory, and a class without one could crash.
- **An arm of several statements that ends with a name leaves its object to that name.** After `let p = match (k) { 0 => { log(k); a; }, _ => new Node() };`, neither `a` nor the new object was released, and their `drop()` never ran.

## [0.26.0] - 2026-12-31 — Any function can wait (`async` is gone), constructors named after their class, and a large round of memory fixes

### Added

- **A function that only waits costs no stack when it is launched with `spawn`.** The compiler runs it as a small saved state that goes back to the pool at each wait, so a program can hold a hundred thousand waiting tasks: the peak is about 100 MB where it was 420 MB (Windows, `-O2`). Nothing changes in the source, and a direct call still runs the function where it is called.

  ```axle
  fn session(own client : Socket) : void ! IllegalArgumentException {
      try {
          while (true) {
              let line = client.read(1024);
              if (line == "") { break; }
              client.write(line);
          }
      } catch e : IOException {
          println("lost a client");
      }
  }
  ```

  `spawn session(client)` holds no stack while it waits for the next line.
  - *What may wait this way*: `sleep`; a lock, a semaphore, a latch and a channel; a thread or a process being joined; a socket, a name lookup, a pipe and the standard input; `await`, with or without `.timeout(ms)`; and a call to another function or method that does any of these.
  - *Where the wait may be*: anywhere in a statement, in a loop of any form, in a `try` that has `catch`es, in a branch of a ternary, on the right of `&&`, `||` or `??`, and in an arm of a `match`.
  - *What still takes a stack*, with the same result: a wait inside a `try … finally`, a `defer`, a `catch` or the guard of a `match`; a `synchronized` block, whether or not it waits inside; a wait reached through a function value, a trait, a constructor or a destructor; and a call to a function that waits and returns `T | null`.
- **`--emit=decisions` says whether a launched function keeps a stack, and why.** Each function that waits has a `frame form` line; one that needs a stack names the construct or the call that asks for it.
- **`spawn sleep(ms)` is a timer.** It returns a `Future<void>` to await later, to hold beside others, or to bound with `.timeout(ms)`. It used to be refused (E0710).
- **`Future::all(futures)` joins a set of futures, with no import.** `await Future::all(fs)` waits for the `T[]` at once, and `Future::all(fs)` alone is a `Future<T[]>` to keep, to await later or to bound with `.timeout(ms)`.
- **`Socket.read(max)` and `Socket.write(data)`.** `read` waits for the next chunk, at most `max` bytes, and answers `""` when the peer has closed; `write` waits until every byte has been taken. Both honour `setTimeoutMillis`.
- **A primitive or vector type reaches its statics with `::`.** `i8::from(x)`, `i32::MAX`, `char::from(n)` and `f32x8::splat(0.5)` are written like `Account::open(…)` and `Color::Red`: one path syntax for every static. Diagnostics quote the `::` form.
- **Automatic vectorisation covers more loops**: a `while` that steps a counter by one, temporaries inside the body, a store under an `if`/`else`, and reductions into a scalar local. A vector built from a literal list of reads of one buffer is loaded as one gather.
- `convert`, `laneMin` and `laneMax` accept float lanes.
- **The automatic vectorisation covers shifts and float negation.** A loop that shifts every element by a literal, or by a count the loop never changes (`d[i] = s[i] >> 2`, a rotation by a parameter), and a loop that negates floats (`d[i] = -s[i]`, which keeps `-0.0` and `+0.0` apart) now run on whole vectors, including at `-O1`. A shift by a count read from a buffer stays scalar.
- **The automatic vectorisation also covers `%` by a literal, conversions that have a packed instruction, and comparisons against a literal.** `d[i] = s[i] % 8`, `d[i] = s[i] as f32` over signed integers of up to 32 bits and unsigned ones of up to 16, and `f32` with `f64` run on whole vectors, including at `-O1`. A conditional value that compares against a literal (`s[i] < 100 ? s[i] : k` over `i8`, `u16`, `i64` or `f32` lanes) does too, and an integer `<=` or `>=` costs one vector comparison instead of two. A constant written `2.0 as f32` or `3 as f32` is the float constant, so scaling by one vectorises like scaling by `2.0`. A float into an integer, a 64-bit integer into a float and a 32-bit unsigned integer into a float stay scalar: they have no packed instruction.
- **The automatic vectorisation covers tests joined by `&&`, `||` and `!`, and an element shifted in place.** `d[i] = a[i] > b[i] && b[i] > 0 ? x : y`, an `if (a[i] > b[i] || …) { … } else { … }` store and `d[i] <<= k` (also `>>=`, `>>>=`) select or shift whole vectors, with the same result as the scalar loop on every element. A clause that only the right of `&&` / `||` reads from an array stays scalar, because the scalar loop may never read that element.
- **The automatic vectorisation covers a `bool` bound to a test.** `let m = a[i] > b[i] && b[i] > 0;` followed by `d[i] = m ? x : y`, `if (m) { … }`, `!m` or `m && n` computes the mask once and selects whole vectors, with the same result as the scalar loop on every element, NaN lanes included. A chain of `&&` / `||` is one mask instead of one select per clause, so its length is bounded by the longest expression chain the parser accepts, not by the vectoriser. A `bool` that is reassigned, stored or returned keeps the loop scalar.
- **`--emit=decisions` says why a value is not released.** Each release the compiler leaves out has a line with the reason and what would allow it.
- **`--alloc-stats` lists the blocks still allocated at exit**, by size, and fills each block it frees with the byte `0xDD`, so a read of freed memory shows instead of answering the old value.
- **`--emit=hir` lists the variables of each function**, with their type and what the compiler decided about their storage and release.
- **`--emit=decisions` says what a vectorised loop was built as and why a loop was refused.** An applied loop names its lane count, its remainder, the accumulators of a reduction, fused multiply-adds and the masks its conditions computed; a `bool` that is reassigned or bound to something no comparison computes, a comparison read as a number and a right-hand clause that alone loads a buffer each name their own blocker and remedy.
- **`--target`, `--target-cpu` and `--target-features` list their values on `help`.** `axle build --target-cpu help` prints the processors of the target, `--target-features help` every feature with its description, and `--target help` the supported triples.
- **The editor says whether a function waits, and because of what.** Hover the name of a function, or a call to it: **Waits** · calls `read` (line 12). On a `spawn`, the hover says whether the task keeps a stack while it waits, and why.
- **Every builtin has a real hover.** Vector operations (`i8x16::splat`, `v.sum()`), word accesses (`getU64LE`, `setU32BE`), unchecked accesses and the arithmetic methods (`wrappingAdd`, `checkedMul`) show a signature and what they do. `text.byteAt(i)` shows as `fn string.byteAt(i: i64) : i32` instead of the library function behind it.
- **Hover on the name of a function or a method** in its own declaration shows its signature and its doc comment.
- **A call through a trait shows the method it calls**: `fn rest() : i32`, read from the trait, where the hover only gave the type of the result.
- **`\$` writes a dollar in a string, and `` \` `` a backtick.** `"\${x}"` is the text `${x}`; there was no way to write it.

### Breaking

- **A constructor is named after its class.** `constructor(x : i32) { … }` is refused: write `Point(x : i32) { … }` inside `class Point`, and create the object with `new Point(…)` as before. A member `Other(…) { … }` whose name is not the class's is refused, since it is a method that lost its `fn`, and a struct declares no constructor. Migration: replace the word `constructor` with the name of the enclosing class or exception.
- **`async` is gone: any function may wait, and its caller chooses how to run it.** `f(x)` runs `f` and gives its result, waits included; `spawn f(x)` launches it and gives a `Future<T>`, and only `spawn` and `Future::all` make one. The word is an ordinary name again, and a declaration or a block that opens with it is refused with the spelling to write.

  | Before | Now |
  |---|---|
  | `async fn f(x : i32) : i32 { … }` | `fn f(x : i32) : i32 { … }` |
  | `let r = await f(x);` | `let r = f(x);` |
  | `let t = f(x); … await t` | `let t = spawn f(x); … await t` |
  | `async { … }` | a function holding the block, launched with `spawn` |
  | `await Async::sleep(ms);` | `sleep(ms);` |
  | `let t = Async::sleep(ms);` | `let t = spawn sleep(ms);` |
  | `await Async::all(fs)`, `await all fs` | `await Future::all(fs)` |

  The `Async` class goes with it: remove its `use`. `sleep` and `Future::all` need none.
- **The `...Async` verbs of the standard library are gone.** The ordinary verb waits, and `spawn` is what runs it beside other work.

  | Before | Now |
  |---|---|
  | `await s.connectAsync()` | `s.connect()` |
  | `await server.acceptAsync()` | `server.accept()` |
  | `await s.readAsync(n)`, `await s.writeAsync(data)` | `s.read(n)`, `s.write(data)` |
  | `await dnsResolveAsync(host)` | `dnsResolve(host)` |
  | `let t = dnsResolveAsync(host);` | `let t = spawn dnsResolve(host);` |
  | `HttpClient::getAsync(url)`, `HttpClient::postAsync(url, body)` | a function of yours that calls `new HttpClient().get(url)` or `.post(url, body)` and returns what it needs, launched with `spawn` |
- **A timeout never stops the work it stopped waiting for.** An expired `.timeout(ms)`, or a future dropped unread, used to cut short some of the functions it was waiting on. The function now always runs on to its end, and the value nobody reads is released. Give the work its own deadline when it has to stop.
- **`.timeout(ms)` bounds a wait and `await` waits.** A deadline is written `await f.timeout(ms)`; `f.timeout(ms)` on its own, which used to park the caller behind a method name, is refused (**E0728**). The result and the `TimeoutException` on expiry are unchanged. Migration: put `await` before every `.timeout(ms)` on a `Future<T>`: `let v = f.timeout(50);` becomes `let v = await f.timeout(50);`.
- **A task whose handle is dropped no longer loses its exception silently.** `spawn boom(1);` as a statement, or a handle a function never reads on some path, abandons the task and the runtime discards what it raised; both are now refused with E0005 when the task's function declares an exception. A task whose function declares nothing is unaffected. Migration: `await` the handle under a `try`, or catch the exception inside the task's function and drop it from its `!` set.
- **`CountDownLatch.waitForWithTimeout(ms)` is `waitForMillis(ms)`, and an expired deadline throws.** It returns nothing and throws `TimeoutException` when the count did not reach zero in time, so the `false` answer is gone. `Condition.waitForMillis` declares the same exception. Migration: `if (!latch.waitForWithTimeout(ms)) { … }` becomes `try { latch.waitForMillis(ms); } catch e : TimeoutException { … }`.
- **A primitive or vector type no longer reaches its statics with `.`.** `i8.from(x)`, `u8.MAX`, `char.from(n)` and `f32x8.splat(0.5)` are refused, and the diagnostic names the spelling to write. Migration: replace the `.` after the type with `::`, as in `i8::from(x)`, `u8::MAX` and `f32x8::splat(0.5)`. Instance members keep `.` (`v.sum()`, `n.abs()`).
- **A class meets a trait bound only by declaring the trait.** `class Holder<T : Drawable>` used to accept a class that merely had a matching `draw()`; it now refuses `Holder<Plain>` with E0601 unless `Plain` writes `: Drawable`. Migration: add `: Trait` to the class header. E0606, which refused a structural class leaning on a trait default, is retired.
- **A class method names `self` or is `static`.** `fn zero() : i32` inside a class, a `when` group or a trait contract is refused: write `fn zero(self) : i32` to act on the object, or `static fn zero() : i32` if it needs none. Structs and enums keep their receiver-less associated functions.
- **A conditional method group is written `when T is Bound { … }`.** `when T : Bound` read like a declaration of the bound, and the group only tests it. Migration: replace the `:` after the type parameter with `is`.
- **A store into a buffer parameter needs `mut`.** A vector `store` / `storeCompressed` and a word store such as `setU32BE` write the buffer they are handed, as `buf[i] = x` does: a parameter they write is declared `mut`, or the function is refused with **E0283**. Migration: add `mut` to the parameter and to the argument at each call.
- **`--target-features` refuses an entry that LLVM used to skip with a warning.** An entry with no sign (`avx2`), with a name the target does not define (`avx512`, `AVX2`), with whitespace around it (`+avx2, +fma`), a doubled sign, an empty entry or an empty value stops the build. Migration: write each entry as `+name` or `-name` in the target's lowercase spelling, separated by a single comma, and drop the entries the target has no feature for. The diagnostic offers the features an entry may have meant (`+avx512` offers `+avx512f`, `+avx512bw`, …) and tells an entry without its sign (`avx2`) to write `+avx2`.
- **`--target-cpu` takes a processor, not a feature.** A CPU feature (`avx512`, `+avx2`), an empty value, or a value holding spaces or commas is refused with a diagnostic. Migration: pass features to `--target-features`.
- **A constructor must set a field that holds a function.** A field typed `(i32) => i32` and left unset compiled, and the program crashed at its first call. It is refused with E0740, and so is an unset struct, tuple or enum field with a function or an object inside. Migration: set the field on every path of the constructor, or type it `((i32) => i32) | null` and read it with `??`.
- **An object the caller still owns cannot be given away under another name.** `let b = p; eat(own b);`, with `p` a borrowed parameter or a field read, released the object twice. It is refused as `eat(own p)` is, with E0504 or E0502. Migration: take the parameter as `own`, or give a copy.
- **On a `return`, a `finally` runs before a `defer` written around its `try`.** The innermost block now finishes first whichever way it is left, as it already did at a normal end and on an exception; a `return` ran the `defer` first, so the `finally` met what the `defer` had already closed. Migration: a `defer` that must run before the `finally` moves inside the `try`.
- **An escape that does not exist is refused in a string, as it was in a `char`.** `"\d"` kept its backslash in silence. *Migration*: write `"\\d"`.
- **A `"…"` string ends on its line.** *Migration*: write a text that spans lines between backticks, or with `\n`.
- **`"\u{24}{x}"` is a text**: a dollar written by its code no longer opens a `${…}`.
- **Letters stuck to a number are one error.** `123abc` was read as a number and then a name.
- **An object given away can no longer be read or given twice.** These programs compiled, then read freed memory or released an object twice.

  | Now refused | Code | Write instead |
  |---|---|---|
  | a second name of an object, or a name read out of it, used after `eat(own a)` | E0501 | read what you need before the gift |
  | `two(own a, a)`: one object given and lent in the same call | E0501 | read before the call, or give a copy |
  | a parameter given to `super(own c)` and read after it | E0501 | read it before, or through the base's field |
  | an array or a text used after a function stored it, inside a struct, an enum or a tuple, in an object | E0501 | store a copy |
  | `eat(own s.cards[0])`, with `s` a borrowed parameter | E0504 | declare `s` with `own`, or give a copy |
  | `into.item = (h = other).item`: a field given away through a store | E0502 | store a new object, or give the whole object away |
  | what a borrowed object holds, stored in a longer-lived place through a struct, a tuple or an array literal, or through a local array | E0513 | store a new object |
  | what a method such as `s.get()` returns of its object, stored elsewhere or given with `own` | E0513 | store a new object |
  | an element a method such as `s.at(i)` returns, given with `own` | E0513 | give a new object |
- **`*p` only lends the object of a `Shared<T>`.** `read(*p)` and `(*p).n` work. `let b = *p;` is refused with E0513, and `*p = new Box();` with E0001. *Migration*: `let b = p;` for a second handle, `p = share new Box();` for another object.
- **A variable is assigned on every path before it is read**, for a `T[]`, an enum, a function and a task too (E0010). A path that forgot it crashed, or read an old value. *Migration*: give it a value where it is declared.
- **A `mut` tuple or `T[N]` parameter writes the caller's value.** What the function wrote was lost. It is refused in a constructor, a lambda, an `extern "C"` function and a launched function (E0793), and such a function cannot be used as a value (E0792).
- **A struct or a tuple that holds a `T[N]` or a tuple of objects, texts or handles is no longer copied in silence.** Write `copy value` to have two of them, or `own value` to give it away (E0794).
- **A field declared again by a derived class keeps its type** (E0003). The base's methods read it with the first type. *Migration*: rename the field.
- **`void` is not the type of a value.** A parameter, a field, a variable or an element of type `void`, and a `void` call used as a value, are refused with E0001. A function that returns a value and ends on a `void` call is refused with E0009.
- **A `const` or an enum value whose shift leaves its type is refused.** `const TOP : i32 = 1 << 31;` became negative. *Migration*: `-1 << 31`, or a `u32`.
- **`new` builds a class only.** On an enum or a trait it is refused with E0741. *Migration*: `Color::Red`, or a class that implements the trait.
- **`Shared<T>[N] | null`, and the same over a trait, is refused** (E0001): nothing released it. *Migration*: use a `T[]`.
- **A read that fails throws.** `readLine` and `FileInputStream.read` answered as at the end of the file; they now throw `IOException`. A TLS connection cut before its end throws too, where an HTTP body read as complete.
- **A part of a borrowed object is refused by `spawn`, however it is reached.** `spawn read(b.cell)` was already an error when `b` is a parameter the function only borrows. `spawn read(b.get())`, `spawn read(cells[0])` and a local holding either compiled, and the task could read an object its owner had released. They are now E0509 too, and so is the same call with `Thread::run` or `Thread::create`. The rule does not depend on an `await` that follows.

  | You want | Write |
  |---|---|
  | the task to have its own object | `spawn read(b.get().clone())` |
  | to give the object away | `fn start(own b : Box)` |
  | both sides to keep it | a `Shared<Cell>` field, or a `Shared<Box>` parameter |

### Changed

- **Blocking calls no longer pile up without end.** When every worker is busy, at most 131,072 blocking calls (an `accept`, a socket read, a name lookup) wait for one. The next is refused at once with an `IOException`, or with the call's own "no" answer when it declares no exception. A call still waiting for a worker when its `timeout` expires is not made.
- **A large program compiles faster and in less memory.** A program of 116,000 lines builds at `-O3` in 8.3 s instead of 9.0 s, with a peak of 1.7 GB instead of 2.0 GB: the checks and analyses that come before LLVM take a quarter less time, and each part handed to LLVM copies less library code. The program produced behaves the same.
- **A loop that comes after other loops keeps fewer bounds checks.** The compiler used to stop looking for a proof sooner in a loop that had others before it. A table filled by one loop and read by the next, `while (i < n) { … t[i] … }`, no longer checks `t[i]` when the first loop proves that `n` stays within the table.
- **`--alloc-stats` counts in `frees` only the blocks it handed out.** A `free` of null, or of memory it never saw, used to count as a release and could hide a leak. The second is reported as `foreign_frees`.
- **A large burst of tasks starts sooner.** When a loop launches many tasks, each worker takes several at a time from the queue. It used to take one and wake another worker for the next, so the start of a burst was spent waking threads.
- **A task that reads the standard input or a pipe lets the others run.** `Scanner`, `BufferedReader` and the file streams held the thread until the bytes came, so a program whose other task printed the question never asked it.
- **Division and remainder of a 32-bit integer by a constant are cheaper at `-O2` and `-O3`.** `v / 10` and `v % 10` on an `i32` use the sequence the back end picks for the operand's width instead of a 128-bit product, which makes digit-extraction loops about 10% faster.
- **A derived class's constructor no longer zeroes the object first when its base constructor sets every base field.** A base constructor that calls a method on `self` keeps the zeroing, since an override could read a field not yet written.
- **A guard on a shifted counter proves more bounds checks.** `if (x - 3 >= 0) { a[x - 3] }`, `if (x - n >= 0)` with `n` a bounded counter, and the same value passed to a function now elide the bounds check when the subtraction cannot wrap; a guard that could be satisfied by a wrapped value still keeps it.
- A table indexed by an unsigned byte or halfword read from a buffer (`table[src[i] as i64]` over a `u8[]`) is not bounds-checked when the table was checked to hold 256 (or 65536) elements before the loop: the type bounds the index.
- An index into a field filled from a local array literal (`let table : f64[] = [1.0, 2.0]; self.grad = table;`) is checked against the literal's length, as it already was for `new T[N]`.
- A wide struct that a function only reads is handed over behind a pointer to a copy made for the call, instead of field by field, which removes the per-field work of every such call. Nothing changes in what a program computes; a narrow struct, a `mut` or `own` parameter and a function used as a value keep their convention.
- **A vector reduction answers the same bits on every target.** `sum`, `min` and `max` over a vector are computed in lane order: a sum of `-0.0` stays `-0.0`, and a `NaN` result follows lane order rather than the target's.
- **Compiler diagnostics read in plain words, and say each thing once.** A report prints its message in the header and a short note under the offending code (`used here, after the call that took it`) instead of repeating the message there. Messages name the problem in one sentence, and nearly every one now carries a `Help:` line saying what to write instead.
- **`dyn` is an ordinary word.** It is no longer reserved: a trait name is the type of any value implementing it, so `dyn Shape` has nothing left to refuse, and `dyn` can name a variable or a function.
- **The language server uses about eight times less memory on a project with several files open.** Its files share one analysis instead of holding one each. With eight files of a project open, the server went from 411 MB to 48 MB, and from 546 MB to 63 MB after three saves.
- **Hover answers while you type.** Until the edited text is analysed, it reads the text from before the edit, for any word the edit did not touch. On a file of 2 000 lines, a hover right after a keystroke went from about 1.3 s to about 3 ms.
- **A save reads the project once**, however many of its files are open. Three saves in a row with eight files open settle in about 4 s instead of 18 s.
- **Reference counts appear at once, and only over what a file declares.** The program is walked for the first count only: 113 counts went from 44 ms to 6 ms. A `use` line no longer carries one, and the count over a generic method covers every instance.
- **The hover on a local or a parameter speaks of its owner**: who holds the value and when it is released. A number no longer gets a paragraph about its register.
- **Hover labels use the words of the language.** `new Point()` reads "new object" instead of "stack allocation", and a release the compiler adds reads "one holder less" instead of "refcount decrement".
- **Error messages say what is wrong in plain words, and what to write.** Every message, label and hint of the compiler was read again. What changes most:
  - *A name that does not exist* gets the near one (``Did you mean `total`?``), for a variable, a function, a type, a module, a method, a field or a variant. With no near name, the help lists the members that can be used from there.
  - *A call with the wrong number of arguments* names the function, does not count `self`, and shows the declaration: ``It is declared `Account.deposit(amount : i64)` ``.
  - *A form used for another* is named: a class called without `new`, a method read like a field, a field called like a method, `s * 2` on a `string`, a method that lost its `fn`, a parameter written `i32 a`, a `where` clause.
  - *A private member* is called private: `` `audit` is private to `Account` ``, with the marker to add.
  - *A type is shown as you write it*: `Point` and `T`, where some messages said `Point*` and `T0`.
- **One syntax mistake gives one error.** What is left of a malformed statement or class member is skipped, so a wrong token in a parameter list or a literal no longer reports the lines after it.
- **A character, a string or a number the compiler cannot read gets a message about it**, on the exact place, where most said `unexpected character` followed by half the file:
  - a missing quote: `` this string is never closed: add a `"` at its end `` on its own line, and the lines after it are read normally;
  - `''`, `'ab'`, `"\q"`, `"\u{zz}"`, a `/*` or a `${` nothing closes: each says what is wrong and what to write;
  - `1e10`: `` an exponent needs a decimal point before it: write `1.0e10` ``.
- **Reading a source takes about half the time and 40 % of the memory.** On the standard library, tokens and syntax tree together go from 12 ms to 7 ms, and the tokens from 9.3 MB to 3.6 MB at the peak.
- **`HashMap` and `HashSet` no longer grow when a key they already hold is stored again.**
- **An array that a copy loop fills whole is not zeroed first.**
- **A `catch` with several classes reaches its handler through one `switch`**, not one comparison after another.

### Fixed

- **`null` can be stored in a nullable number, struct, enum or tuple.** `limit = null` on an `i32 | null`, `Options { limit: null }`, `limits[0] = null` and a `null =>` arm stopped the build with an internal error.
- **A variable, a field or a parameter may be a `Future<T> | null`.** It holds a task or nothing, and is awaited after its `null` test; the type stopped the build with an internal error.
- **A name that starts with `is` can follow a `!`.** `!isnew`, `!isnull` and `!is3D` were refused.
- **A file that starts with a byte order mark compiles.**
- **`axle fmt` keeps a string written inside a `${…}`.** `` `${f("x")}` `` came out between double quotes, which no longer parsed; it stays between backticks.
- **The VS Code extension colours strings between backticks**, with their `${…}` and escapes.
- **A `finally` reads live values on every way out.** On a `return`, a `break` or a `continue`, what is declared around the `try` was released before the `finally` ran, which then read freed memory. It is released after it, as on an exception.
- **A `finally` or a `defer` that throws on a `return` leaves the function once.** The exception went back into the `try` being left: its `catch` could take it, or the same `finally` ran again without end.
- **A `finally` or a `defer` that takes over an exit releases what that exit held**: the exception in flight when it returns, the object the `return` had made when it throws, and every `defer` registered before it still runs.
- **A variable declared in a `defer` or a `finally` is released.** What such a block allocated for itself was kept on some exits until the program ended.
- **A lock taken inside a `try` is released before its `finally` on a `return` too**, as when the block completes.
- **A `close()` written under a condition in a `finally` no longer counts for every path.** `E0511` accepted it on a `return`, though the resource stayed open when the condition was false.
- **An object taken out of an enum by a `match` stays readable after the enum is replaced.** `match (h.slot) { Slot::Full(p) => { h.replace(8); read(p); } … }` read freed memory, and so did a `match` on a variable the arm assigns. The replaced object is now kept until the program ends; one the arm no longer reads is still released at once.
- **An object given as an argument stays alive when a later argument replaces it.** `join(h.part, h.replace(8))` freed the first part before `join` read it. The replaced object is now kept until the program ends, as when a `let` holds it.
- **A closure keeps the `Shared` it captured.** Once the captured variable took another object, or its block ended, the closure read a freed one.
- **A closure given to a function that stores it stays alive** when the function that made it returns.
- **An argument keeps the value it read when a later one assigns the variable.** `f(x, make(x = 5))` handed `f` the new `x` when `make` returns an object. The same held for the left side of an operator, the target of `+=` and the index of a store.
- **Calls run in the order they are written when one of them waits.** In `first() + second()` with a `second` that waits, `second` ran before `first`, and still ran when `first` threw. A call's arguments, a store's target and value, and an array's or a tuple's elements were reordered the same way.
- **A name that takes its own object on one path and somebody else's on another releases the right one.** `let x = c ? new Node(1) : theirs;`, `if (c) { x = theirs; }` or a `match` that yields either never released the object made here. Two forms released the lent one instead, which its owner then released again.
- **A variable replaced by a call that reads it frees the object it had.** `o = copyOf(o)` kept both the old object and the new one. So did a variable that starts with a small inlined call and is then filled in a loop.
- **An early `return` releases what a variable holds, even when the variable is written again further down.** In `var a = new Node(1); if (c) { return; } a = new Node(2);`, the first object stayed allocated when the function left by the `return`.
- **A class with no field can be shared.** `share new Empty()` crashed on the first use of its handle.
- **A `Matcher` stays usable after its `Pattern` is released.** It read the pattern's memory once the pattern was gone.
- **An object checked against `null` and given with `own` is freed once.** After `if (found == null) { return; }`, `new Holder(own found)` left two owners and the program crashed.
- **A `Shared` element read at an index that is a call is counted.** `return self.slots[next()];` handed out a reference nobody had counted, and the program stopped on a reference count error.
- **`drop self.items[i]` frees the element once.** The array released it again with the object. Written outside the class (`drop held.items[0]`) or under a condition, it also stopped the release of every other element.
- **An array field returned through a function outlives a store into the field.** `return same(self.data);` left the caller reading freed memory once the field was replaced. The array is now kept. The replaced arrays are not freed yet: they stay allocated until the program ends.
- **Two variables can be swapped in a loop.** `let t = a; a = b; b = t;` in a loop body freed an array still in use, from the second turn.
- **A lambda can call a method on a `Shared` it captured.** Each call lowered the reference count, and the object was freed too early.
- **A struct returned by a function that also takes a `Shared` no longer frees the shared object as if it were the struct**, which crashed.
- **An array put in a struct that is then stored or given away is freed once.** `let p = Pack { xs: xs }; shelf.kept = own p;` freed `xs` at the end of the function, while `shelf` still held it.
- **A closure kept in a name before it is returned is released by whoever receives it.** `let add = (x) => x + k; return add;` kept what it captured until the program ended; only `return (x) => x + k;` gave it back.
- **A loop that stores one array or object into another frees each of them once.** In `for (k of 0..n) { if (k == 1) { return a[0]; } a = b; }`, `a` and `b` are one array from the second turn, and leaving the loop freed it twice. The same held for `break`, `throw`, a chain `a = b; b = c;` and a value stored through a call.
- **A value made in a block can be read after it.** `var a = p; for (..) { let c = make(); a = c; }` freed the last `c` with its block, while `a` still read it. Such a value may now stay allocated until the program ends.
- **A name that starts on a parameter and is then given a new object frees it once.** `var b = p; b = new Node(1); return eat(own b);` freed the new object twice.
- **A `string` awaited without a name is released.** `(await spawn f(x)).length` left the text to nobody, so a loop over it grew without bound; only `let t = await spawn f(x);` gave it back.
- **A `string` written again across a wait releases the text it replaces.** `s = s + x` in a function that waits kept every intermediate text until the program ended.
- **An object lent to a function that waits stays its caller's.** `await read(o)`, where `o` is not `own`, released `o` when the call finished: reading it afterwards, or lending it a second time, used freed memory. The caller now keeps it and releases it once.
- **An object lent to `await spawn f(o)` is released.** Awaited on the spot, the launch left `o` to nobody and its `drop()` never ran; through `let t = spawn f(o); await t;` it already did. The same holds when what `f` returns may be `o` itself or a part of it.
- **An object lent to a task awaited with a deadline is released once the task ends in time.** `await (spawn f(o)).timeout(ms)` left `o` allocated for the life of the program. It still does when the deadline fires, or when a `catch` around the wait goes on while `o` is in scope: the task may still be reading it.
- **An object lent to a task launched in the arm of a `match` read as a value outlives the task.** `let r = match (k) { 0 => 0, _ => { let f = spawn read(o); f.isAlive(); 1; } };` released `o` while the task was still reading it.
- **A `spawn` may read its argument out of an object made in place.** `spawn read((new Box(6)).cell)` stopped the compiler with an internal error, and `spawn read(make().cell)` left what `make` returned allocated for the life of the program. The object now lives as long as the task reads it and is then released. When nothing awaits the task, the object of a `make().cell` still stays allocated.
- **An array lent to a task is not released under it when the function raises ahead of the `await`.** `let f = spawn sum(xs); risky(); await f;` freed `xs` when `risky` raised, with the task still reading it. The same held for a `.timeout(ms)` that expired.
- **A task whose variable takes a new `spawn` no longer leaks its result.** After `var g = spawn a(); g = spawn b();` nobody could await the first task and what it returned was never released. It still runs to its end, and its result is then released.
- **A task whose variable takes another task no longer leaks its result.** `g = h;` between two tasks left the one `g` named to nobody.
- **A `Thread` prepared and never run gives back what it was handed.** The arguments of `Thread::create(f, x)` stayed allocated for the life of the program when nothing called `run()`.
- **A detached `Thread` gives its place back.** A program that launched threads without joining them kept a record of each one.
- **A join kept in a variable releases its array.** `let j = Future::all(fs); let got = await j;` never gave `got` back; only a join awaited where it was written did.
- **An object awaited from a handle kept in a variable is released.** `let h = spawn f(x); return await h;` never gave the object back to anyone; `return await spawn f(x);` did. The objects inside an array a task returns are released the same way.
- **An array returned around objects somebody else holds releases none of them.** With a `held(h)` that hands back an object of `h`, a function ending in `return [ held(h) ];` made its caller release that object with the array. `h` released it again and the program crashed.
- **A string a function hands back is no longer freed too early.** With `fn second(a : string, b : string) : string { return b; }`, a function ending in `return second(s, t);` freed `t` and returned it: the caller read a released buffer. The same went for a result kept under another name, chosen by an `if`, read out of a struct, or stored by a loop in a variable declared outside it.
- **A join nobody awaits releases what its tasks return.** The results, and the array that held the tasks, stayed allocated for the life of the program.
- **A socket, a file or another library handle given to a `spawn` is closed.** The launching function closes it once it has awaited every task it lent it to; it used to stay open for the life of the program.
- **An object given to a `spawn` that returns a `string` is released.** The launch took the object and nobody freed it: its `drop()` never ran.
- **`spawn f();` releases what `f` returns.** An object returned by a task whose handle no name holds was never released.
- **A function with more than 128 `spawn`s releases what it lends to them.** Past that count, no object given to a task of that function was released.
- **`match` and `for (x of xs)` bind the right value in a function that waits.** After a wait, a name bound by a `match` arm, or by a loop over an array, held stray memory.
- **Two tasks of one thread no longer share a lock.** A `ReentrantLock` taken with `tryLock` in one task and held across a wait was also granted to a second task running on the same thread, so both entered the section at once; the second is now refused, and only the task that took the lock may `unlock` it. The same holds for a `ReadWriteLock` hold taken without waiting. A task that holds such a lock when a `.timeout(ms)` on it expires runs on to its `unlock`, so the lock is not left held forever.
- **A variable named `all` can be awaited with a deadline.** `await all.timeout(ms)` was read as the retired `await all` form and refused.
- **`continue` and `break` work in the arm of a `match`.** A `for (x of xs)` whose only `continue` sat in an arm never moved to the next element and never ended, and a `match` that jumps away in one arm and yields a value in the others was refused.
- **Two diagnostics and two hover texts say `T | null`, the way the language writes a nullable type.** The hints of a `null` pattern on a non-nullable value and of `??` on a non-nullable left side, and the hover of `if` and `??`, named the internal `Nullable<T>` form, which does not parse.
- **A constructor that reads a field before writing it no longer sees stray memory.** `self.count = self.count + 1` as the first use of a field relied on the object being zeroed, and the zeroing was skipped when every field was written. Such a constructor keeps the zeroing.
- **`MIN % -1` stops the program at every optimisation level.** The minimum of an integer type taken modulo `-1` has no quotient, so the program stops with "integer division: divisor is zero, or MIN / -1 overflows"; an optimised build used to fold a constant one to `0` and carry on, so the outcome changed with `-O`.
- `--target-features -avx2` takes a value that starts with `-` instead of reading it as an option.
- A loop that reduces a buffer and then writes the same elements (`total = total + a[i]; a[i] = 0;`) now reads the value the source read, not the one the same iteration stored.
- A record read at a stride (`s[3 * i + m]`) now guards the whole record range its vector load covers, not only the member the source names: a buffer one element short is refused or calls the source loop.
- A value computed in a loop from a variable the loop's own test changes (`while (i++ < n) { let k = i * 2; … }`) is computed on every pass again. It was moved ahead of the loop and kept its first value.
- A struct parameter passed by address (`mut` or read-only) is no longer attributed `memory(none)`, so the optimiser cannot drop the store that fills the caller's storage or the private copy.
- A misspelled `--target-cpu` (`haswel`) or a processor with no 64-bit mode (`pentium4`) is now refused with a diagnostic that names the closest processor. It ended the compiler with an LLVM error.
- **The editor no longer reports on imported declarations as if you had written them.** A `use` line got unused-parameter warnings and greyed text that belonged to the stdlib function it names, and the outline and the workspace symbols listed the import.
- **The hover on `defer` says when it runs**: at the end of the enclosing block. It said at the end of the function.
- **Signature help on a trait call names the exceptions as you write them**, `IOException` and not `IOException*`.

*Memory freed too early, or twice.* Each of these crashed, or read another value.

- **An object replaced while something still reads it is kept until the read ends**: a part read into a variable, a part stored in another object or in an array, a `defer` that reads it, and an object returned out of a field or a `Shared` handle.
- **A `Shared` field passed to a function that replaces it stays alive during the call.**
- **`Shared` handles copied in a loop, or put in a tuple, are counted.**
- **An array no longer frees a row its caller still holds**, nor an element dropped twice at a computed index.
- **Taking the first element off a list keeps the rest.** `let first = self.head; self.head = first.next;` freed the elements left in the list.
- **An array field set by a choice between a local array and a new one is freed once.**
- **A named object given to an outer variable in a branch lives as long as that variable.**
- **A text put in `[...a, s]`, in `a + b` or in a returned struct is no longer freed by the function that made it.**
- **A base constructor that throws stops the derived one.** The rest of the derived constructor ran on an object that was not built.

*Memory never freed.* These grew with each turn of a loop.

- **A value replaced in a field is released in many more cases**: a field declared by a base class, filled by a struct literal, given its value by an `own` parameter or a function, walked by a `for`, tested against `null` first, or replaced in the arm of a `match`.
- **A `Shared` or a `Weak` put in a field by a constructor that then throws is given back.** The object it named was never released.
- **The fields of a base class are released when the derived constructor throws after `super(...)`.** Everything the base had built was lost.
- **A field of a base class that the derived constructor sets again after `super(...)` releases its first value.** The object, the array, the text or the `Shared` the base had stored was lost.
- **An array releases the objects it alone holds**, after it was passed to a function, filled from named objects, or replaced by a literal. So does a `T[N]`, nested or held in a struct.
- **An object made in the middle of an expression is released**: in an argument, a struct literal, the arm of a `match`, a branch of `?:`, a constructor or a deferred call. It is released too when a later argument throws.
- **A closure written in an argument releases what it captured** once the call is over.
- **An object taken with `own` is released when something throws before the function gives it away.**
- **An `own` parameter returned or given away on one path only is released on the others**, in a task too: in `if (c) { return a; } return b;`, the one that is not returned was never freed.
- **The objects a tuple or an enum holds are released**, with their `drop()`: returned, received from a task, or built in an argument.
- **A variable that starts at `null`, or without a value, releases what it is given.**
- **An object held through its base class runs its own `drop()`.**
- **A `Shared` returned by a method and used without a name lowers its count.** So does a variable given another `share x`.
- **Texts built at run time are released** through a trait call, a constructor argument or a choice.
- **What a task returns is released when another function launched it.** After `fn start() : Future<Node> { return spawn work(); }`, `let r = await start();` never destroyed `r`; only a `spawn` written in the function that awaits did. The same holds for a function that returns an array of tasks, awaited one by one or through `Future::all`.
- **A task result nobody awaits is released** when it is an array, when it is an object the task was given with `own` and hands back, when its handle was copied over another one (`g = h;`), when its handle is left in a local array (`let fs = [spawn a(), spawn b()]; await fs[0];`), or when it comes from a wait given up just after it ended.

*Valid programs that were refused, or stopped the compiler.*

- **Generic classes** build inside a generic function, behind a trait, and as shared elements given to a `spawn`.
- **`match`, `?:` and `catch`**: a `match` whose arms all return in a function that returns `T | null`, an inline `catch` in a branch of `?:`, and one over a struct that holds an object.
- **Parameters**: a `mut` parameter handed only to a constructor, or that may be `null`.
- **Variables**: a `Shared<T>` filled by branches, and a `Closeable` that starts at `null`.
- **Calls**: a `void` method through `?.`, an inherited method through a `Shared<T>`, `E::from(x)` inside a method of `E`, and `read(*p)`.
- **A task that owns its argument can be returned.**
- **A string literal may hold `\0`.**

*Wrong results.*

- **`let c : i64 = 1 << n;` shifts 64 bits.** It shifted 32 when `n` was a variable.
- **A loop left from the arm of a `match` no longer stops at `-O2` with a false out-of-bounds error.**
- **A fixed array given another one keeps its bounds check.**
- **A `@float(strict)` function keeps its mode** when it is called from a function that has another one.
- **A text too long for a string says so**, instead of reporting that memory ran out.

## [0.25.0] - 2026-12-14 — A new license, a JetBrains plugin and a round of security fixes

### Added

- The language server tells the words that say who owns a value or may write it (`own`, `mut`, `var`, `drop`) with a new `ownership` semantic token modifier, and colours the segments of a `use` path (modules, then constants, types and functions by their spelling). The VS Code themes get a softer keyword colour, pink ownership words, a distinct struct colour and the type colour for primitive types.
- Hovering a name or a module in a `use` line describes it: the project module and its file, the stdlib module and what it exports, or the imported declaration with its doc. The hover of a builtin call such as `println` shows its declared signature, and go-to-definition lands on the declared name instead of its first keyword.
- A JetBrains plugin (`editors/jetbrains/`, shipped as `axle-lang-jetbrains.zip`) for every IDE of the IntelliJ platform from 2024.3: colouring, the language server's diagnostics, completion, navigation, rename, formatting, inlay hints and code lenses, run configurations for the `axle` subcommands, a new-project action and the toolchain actions.

### Breaking

- **`shellQuoteWindows` throws `IllegalArgumentException`** on a `%`, a CR or LF, or a backslash directly before a quote, instead of returning a line `cmd.exe` would read as something else; a trailing run of backslashes is doubled. A caller wraps the call in `try`/`catch`, or passes the arguments through `ProcessBuilder`.
- **`std::ffi::runtime` is split by theme.** The grab-bag module becomes five: `std::ffi::panic` (`panicMsg`), `std::ffi::path` (`pathKind`, `pathMtimeMs`, `pathMkdir`, `pathMkdirs`, `pathRemoveRecursive`, `getCwd`, `setCwd`, `getExePath`, the `PATH_*` and `CWD_MOVED` constants), `std::ffi::file` (`fileOpen`, the `OPEN_*` codes), `std::ffi::env` (`envGet`, `envIsSet`, `envSet`, `envUnset`, the `ENV_*` constants) and `std::ffi::args` (`argCount`, `argAtInto`, the `ARG_*` constants). Names and signatures are unchanged: move each `use std::ffi::runtime::name;` to the module that now holds `name`. The libc bindings keep their paths, and `use std::ffi::libc::libc_malloc;` names the group without the `mem` segment.

### Changed

- The HTTP client forwards only `Accept*` and `User-Agent` headers when a redirect leaves the origin (it removed just `Authorization`, `Cookie` and `Proxy-Authorization`), does not replay a body to another origin on a 307 or 308 (the redirect response is returned), and refuses a redirect from `https` to `http`.
- In a `use` path every module segment of a project import is its own link: it opens that module, or shows the folder holding the modules below it, instead of always opening the last file.
- **Axle is licensed under the GNU Affero General Public License, version 3
  (`AGPL-3.0-only`).** The `LICENSE` file, the crate manifests (`license`), the
  VS Code extension manifest and the Windows installer say so. The runtime and the
  standard library — what the compiler links into every program — carry the Axle
  Runtime Library Exception (`LICENSE-RUNTIME-EXCEPTION`), so the Axle code you write
  and the binaries made from it can be released under any license, proprietary
  ones included. Releases up to and including 0.24.0 were published under the MIT
  License and stay available under it.

### Fixed

- A target feature string that disables an SSE level above the baseline (`-sse4.2`, `-sse3`) no longer switches off 128-bit vectors: `@vectorize(width: 4)` was refused and automatic vectorisation fell back to scalar code on such a target. Only `-sse`, `-sse2` or `-neon` removes the baseline.
- A class that lists only a sub-trait (`class C : Relay<i32>` over `trait Relay<T> : Source<T>`) is now held to the supertrait's contract with `T` bound to `i32`: a `pull()` that returns another type is refused (E0029) instead of compiling into a call that reads the wrong type.
- An `impl Trait for T` block now accepts a body that only reads a parameter its trait declares `mut` (a handle), as a class clause already did; a `mut` struct parameter, which is passed by address, is refused by both.
- A port in `axle.toml` whose axis lists no value (`os = []`) is refused with a message naming the port and the axis, instead of being read as a port that matches nothing.
- A float written into an integer variable by `let` or by an assignment now gets the same explanation as a call argument or a `return` (the conversion is lossy; write `x as T` or name a rounding), instead of a generic type mismatch. The text says "cannot use" where it said "cannot pass".
- E0501 on a read after a value was stored into another object now says it was stored, instead of naming an `own` argument the program does not contain.
- `padStart` and `padEnd` return the string unchanged for a target length far below `i32`'s range, instead of computing a wrapped pad count and asking for gigabytes; `StringBuilder` growth no longer loops forever on a request above 2^62 bytes.
- A redirect whose `Location` is an absolute URL no longer makes the HTTP client read a released string on the next hop.
- `axle profile` and `axle toolchain status` build in a directory they create exclusively (owner-only on Unix) instead of one named from the pid in the shared temp directory, so a neighbour can no longer plant a link there.
- A profiled program (`axle profile`) no longer writes its dump through a symbolic link planted at the dump's name, and creates it readable by its owner alone.
- `std/log` writes a control character of a message as an escape (`\n`, `\r`, `\xNN`) and doubles a backslash, so a logged string can no longer forge extra log lines.
- `sqlEscapeLiteral` documents the servers it holds for (standard-conforming literals); on a server where a backslash escapes, pass a bound parameter.
- On Windows, a batch target spelled with trailing dots or spaces (`build.bat.`) gets the `cmd.exe` argument encoding like `build.bat`.
- A void call used as a `return` value in a value function, an array index, a `new T[n]` count, a dereference or a negation operand is refused with a diagnostic instead of failing in code generation; `let x : f32 | null = 1.5` compiles; `-128 / -1` on `i8` reports one diagnostic.
- Hovering a keyword such as `unsafe` no longer describes a compiler-generated local; a binding answers only when the cursor is on its own name.
- `FileOutputStream` refuses `FileOpenMode::READ` instead of silently dropping every write; `write`, `flush` and `close` (also on `BufferedWriter` and `PrintWriter`) raise `IOException` when the bytes did not reach the file, `FileInputStream.skip` answers the bytes really skipped, and `Path.copy` refuses a source that cannot seek instead of writing an empty file.
- `hashCombine` mixes the bit pattern of a negative accumulator (logical shift); `Path::from("..").extension()` is empty; `findFirstOf3` no longer matches past the end of the string; `Socket.connectWithin` spends one deadline across the name lookup and every address instead of one per address.
- The editor no longer offers declaration words, exception classes or compiler-internal names inside a function body, and offers nothing while a new name is being typed after `var`, `let`, `const`, `fn`, `class` and the other declaring words.
- A `${…}` hole in a string ends at the `}` that closes it: a `}` inside a nested
  string or character literal, or one closing a brace opened in the hole, no longer
  cuts the hole short.
- A float literal that underflows to zero (`1.0e-400`) is now refused as out of
  range instead of silently becoming `0.0`; `0.0` and `0.0e5` are unchanged.
- After a syntax error at file level, parsing resumes at the next `exception`
  declaration or `impl` block instead of skipping it, so one mistake no longer
  hides the declaration that follows.
- A diagnostic that has to name a type the compiler could not resolve says
  `<unresolved type>` instead of printing an internal `TypeId(N)`.
- `axle build --incremental` no longer serves an instrumented binary for a plain
  request (or the reverse) when the two differ only in the profiler hooks.
- A `[port.<name>] dirs` entry must be one plain directory name: an absolute path,
  a `..` or a path separator is refused with an error naming the port.
- A dependency whose `[port]` table cannot be resolved contributes none of its
  backends to the editor's view, instead of all of them in one namespace.
- `axle fmt` re-parses its output before writing and replaces the file through a
  temporary file, so a formatter defect or an interrupted run cannot leave a
  broken or truncated source.
- `axle run <file>` builds in a directory it creates exclusively under an
  unpredictable name, and `axle toolchain install` keeps the working sysroot until
  the new one is in place.
- On Windows `std::ffi::libc::fs::fseek` / `ftell` use `_fseeki64` / `_ftelli64`,
  so file offsets past 2 GiB are no longer truncated.
- `std::text::uuid` draws from the operating system's entropy source; the
  clock-seeded generator is only the fallback when it refuses.
- `axle fmt` keeps comments, CRLF line endings, `(a,)` tuples, `- -x`, `& &x` and extern blocks as written, prints a NUL character as `\0`, and refuses (rather than rewrites) a file whose output would change the program; `[fmt]` values out of range and a malformed manifest are refused with a message.
- The language server's rename refuses an override family, a global, a comment and a string, and renames a shorthand struct field; it serves `rangeFormatting` with minimal edits, counts only LF, CRLF and CR as line breaks, and no longer hovers a keyword inside a multi-line block comment.
- A `[port.<name>] dirs` entry with a path separator is reported as escaping the project directory.
- A diagnostic that prints the `string` type spells it `string`, not `String`.
- Standard library: `nextPowerOfTwo32` / `nextPowerOfTwo64` saturate instead of wrapping into the sign bit; `crc32` and `adler32` checksum the bytes of a string, not its code points; CSV fields keep non-ASCII bytes and quote a carriage return; `Regex.find` keeps `^` and `` context and no longer panics on a multibyte match; `Path.copy` onto itself no longer truncates the file; `urlPort` accepts digits only and `urlQuery` stops at `#`; base64 accepts `=` only as trailing padding; a blocking wait shorter than a millisecond rounds up instead of waiting forever.
- `axle fmt` on a symbolic link rewrites the file the link names and keeps the link.
- After an unclosed `(` inside a statement, parsing resumes at the next declaration instead of skipping past the end of the enclosing block.
- `bytesToString` clamps `len` to the array it reads, and a socket
  `readInto` with no room to write into raises `IOException` instead of answering
  `0` (end of stream).

## [0.24.0] - 2026-11-29 — Bounded integers, range values, `var`, `==` as content equality and no implicit lossy conversion

### Added

- **Bounded integer types.** `i32<0..28>` is an `i32` slot that holds `0` through `27`, and
  `i32<0..=27>` spells the same window inclusively; every integer type from `i8` to `u64` takes
  one, with literals, negative literals or integer constants as bounds. A window belongs to a
  parameter, a local, a field or a return value, and it is a contract the compiler proves at
  compile time, never a check it runs: a function taking `v : i32<0..28>` is guaranteed to
  receive `0` through `27`. Every store into one — a `let`, an assignment, an argument, a field,
  a return — is accepted only when the compiler can show the value inside the window, by an `if`
  guard (`if (x >= 0 && x < 28)`, or an early `return` on the opposite test), `x % 28` on a
  non-negative `x`, `x.min(27).max(0)` or a value read from another bounded slot (a local, a
  parameter or a field). A constant outside the window is `E0808` and any other store it cannot prove is `E0820`, in `axle check`
  and live in the editor, at every optimisation level. `x as i32<0..28>` is `E0821`, and a bounded
  integer on an `extern` declaration or an `extern "C"` function is `E0822`. An empty window is
  `E0805`, a bound outside the base type or not an integer constant `E0806`, a window on a
  non-integer `E0807`, and a window where no store checks it (an array element, a type
  argument) or `++` / `--` on a bounded slot `E0809`.
- **A range is a value and a type.** `Range<i32>` is writable on a parameter, a field, a local
  or a return; its fields read as `r.start`, `r.end` and `r.inclusive`; and `for (i of r)` walks
  a range held in a variable, a field or a call result, which was `E0517`. A held inclusive range
  that ends at its type's maximum is walked in full, like the same range written in the header.
- **Integer intent methods say what an overflow means.** The plain `+ - *` wrap modulo
  2^bits. `a.wrappingAdd(b)`, `wrappingSub`, `wrappingMul` and `wrappingNeg()` spell that
  wrap on purpose; `saturatingAdd`, `saturatingSub` and `saturatingMul` clamp to the nearest bound;
  `checkedAdd`, `checkedSub` and `checkedMul` answer `T | null`, `null` when the exact result
  does not fit. The receiver and the operand are the same integer type (a literal takes it when
  it fits): another type is `E0810`, a wrong argument count `E0811`.
- **A conversion that loses nothing is implicit, wherever a value flows.** `u8` into `i16`,
  `u32` into `i64`, `i32` into `f64` and `f32` into `f64` need no spelling in a `let`, an
  argument, a `return`, a ternary branch or a `match` arm: every source value is a target value.
  An unsigned source is zero-extended, so `4000000000` stays positive in an `i64`. The two
  branches of a ternary meet on the type both reach (`c ? 1 : x` with `x : i64` is an `i64`).
- **Written conversions on the target type: `T.from(x)`, `T.clamp(x)`, `T.exact(x)`.**
  `i8.from(200)` is `null` and `i8.from(100) ?? 0` is `100`: the type is always `T | null`,
  and for a float it is also `null` for a `NaN`, an infinity and a fraction. `i8.clamp(200)` is
  `127` and `i8.clamp(-500)` is `-128`. `i8.exact(n)` is `n`, or an abort naming the value and
  the range. Refused with `E0815` (not a number), `E0817` (not one argument), `E0818` (target
  not an integer) and `E0819` (`exact` of a float).
- **`i32.MIN` and `i32.MAX`, for every integer type** (a member of another name is `E0816`), and
  a character's code point: `c.code` reads it as a `u32`, `char.from(n)` builds one (`null` for a
  negative number, one past `U+10FFFF` or a surrogate), and `'a' as i32` converts.
- **`s += t` appends to a `string`.** It is `s = s + t`, so anything `+` renders can be appended
  (`s += 7`). The target is a variable or a field chain; an indexed target is refused, since it
  would be evaluated twice.

- **`E::from(raw) : E | null`.** Every enum whose variants carry no payload converts its
  representation back: `Level::from(raw)` answers the variant whose value is `raw`, or `null`.
  `as` keeps converting only where it always succeeds (`Level::High as i8`). An enum cannot
  declare its own `from`.
- **`Trait::method(value)` names the trait a call means.** Two traits may now each give a type a
  method of the same name: both blocks are accepted, a call through the qualified form, a value
  typed by the trait or a bound reaches its trait's body, and only a bare `value.method()` that
  names neither is refused (`E0785`, at the call).
- **A class, struct or enum gives two homonym trait methods one body each: `fn Shape::v(self)`.**
  A method may name the trait it serves before its name (`fn geo::Shape::v` with a module path).
  A call through the trait, `Shape::v(value)` or a bound runs that body; a bare `value.v()` takes
  the only such method, and is `E0785` when there are two. Naming a trait the type does not
  implement, or one without that method, is `E0801`.

### Breaking

- **A lossy numeric conversion is never implicit, at a call or a `return` as at a `let`.** A call
  argument, a returned value, a ternary branch or a `match` arm that was silently narrowed or
  rounded now needs a spelling: an `i64` into an `i32` parameter, `return big;` from an `i32`
  function, an `i32` into an `f32` or an `i64` into an `f64` parameter, `f64` into `f32`. Write
  `x as i32` (wraps, truncates or saturates, unchecked), `i32.clamp(x)` (nearest bound),
  `i32.from(x)` (`null` when it does not fit) or `i32.exact(x)` (aborts when it does not fit).
  The message is the existing type mismatch (`E0001`).

### Fixed

- **An `own` value handed on after an early `return` is released on the path that returns.**
  `fn f(own a : Node, n : i32) { if (n == 0) { return; } g(own a); }` leaked `a` when `n` was
  0: the hand-off, written in the body's own block, read as happening on every path.

- **A division by zero names the failure, not the instruction.** An `i32` division whose operands
  are proven non-negative said `unsigned division: divisor is zero`; every integer division now
  says `integer division: divisor is zero` (with `, or MIN / -1 overflows` where that case exists).

- **Programs `axle check` accepted and the build then failed on are refused by `check`.**
  - a literal `match` arm of another kind than the scrutinee (`1 =>` on an `f64`, a `string` or an
    `i32 | null`), and an integer arm that does not fit the scrutinee (`300 =>` on a `u8` matched
    44 silently);
  - an ordering against `null` or a `void` call (`null < 3`);
  - `x[i]` on a value with no elements (a `string`, an `i32`);
  - `x += y` on a target that is neither a number, a vector nor a `string` (a struct, a class, an
    array);
  - a generic instance over a trait nobody implements (`ArrayList<Shape>`), refused with `E0605`
    like a local of that trait.

- **A collection of structs no longer passes `axle check` and then fails to build.**
  `ArrayList<P>` with `add` and `get` compiles: a generic method the program never calls is no
  longer emitted. A call that compares, hashes or orders struct elements (`indexOf`, `contains`,
  `sort`, any `HashSet<P>` insertion) is refused by `check` with `E0804`.

- **A call through a trait reaches the implementers of that trait only.** A value typed by a trait
  that extends `Closeable`, calling `close`, no longer counts every `Closeable` among its cases: a
  program that also named `Process` (or another native handle class) was refused with `E0610`.

- **A struct or enum naming a trait in its header satisfies a `<T : Trait>` bound.** It was refused
  with `E0601`, and only an `impl` block written inside the trait made it pass.

### Changed

- **A float literal takes the width of the `f32` beside it.** With `a : f32`, `a * 0.5`, `0.25 + a`,
  `1.0 / a`, `a * -0.5` and `let b : f32 = 1.0 / 3.0;` are `f32` arithmetic: the `as f32` these
  lines needed is no longer required (it is still accepted). A literal with nothing beside it stays an
  `f64`, and a typed `f64` value beside an `f32` stays a type error.

### Breaking

- **`dyn` is no longer written.** A trait name is the type of any value implementing it:
  `fn draw(s : Shape)`, `Shape[]`. `dyn Shape` was the same type and is now a parse error whose
  hint writes `Shape`; `dyn` stays reserved.

  Migration: delete `dyn ` in front of every trait name.

- **One plain method cannot answer two traits that declare the same method (`E0802`).** When
  `Shape` and `Score` both declare `v` and neither extends the other, a class implementing both
  writes `fn Shape::v(self)` and `fn Score::v(self)`.

  Migration: split the shared method into one `fn Trait::v` per trait.

- **A trait that redeclares a method of a trait it extends keeps its signature (`E0803`).**
  `trait InputStream : Closeable` may declare `close` again, to document it for streams; a
  different receiver, parameter, return type or `!` set is refused.

  Migration: copy the inherited signature onto the redeclaration, or drop it.

- **`extends` names a base class; `:` lists the traits a type implements.**
  `class Sprite : Node, Renderable` is now `class Sprite extends Node : Renderable`, and
  `exception NotFound : IOException` is `exception NotFound extends IOException`. A class named in
  a `:` list is `E0033`, with the `extends` spelling. An enum's representation moves to `as`:
  `enum Level : i8, Area` is `enum Level as i8 : Area`; the old place is a parse error that names
  `as`. `extends` is a word only after a class or exception name.

  Migration: move the base class of each class out of its `:` list into `extends`, the base of
  each exception from `:` to `extends`, and an enum's tag type from `:` to `as`.

- **An `impl` block is written at module level: `impl Trait for Type { fn … }`.** The block written
  inside a trait (`impl i32 : Doubler { double => self * 2, }`) is a parse error that names the
  new form. The methods are ordinary methods with the trait's signatures (`E0029` otherwise),
  `{ unsupported "msg" }` is the body of one the type cannot offer, and the trait is one the crate
  declares (`E0800`, the orphan rule). A type the crate declares names the trait in its own header
  instead (`E0784`).

  Migration: move each block after its trait as `impl Trait for Type`, writing each arm as a
  method — `double => self * 2` becomes `fn double(self) : i32 { return self * 2; }`; for a struct
  or enum of your crate, add the trait to its `:` list and the methods to its body.

- **`===` is reference identity, and `!==` is its negation.** `a === b` asks whether two names hold
  the same object, array, `Shared<T>`, `Weak<T>` or trait object (a nullable of those included). On
  a value — a number, `bool`, `char`, `string`, enum, struct, tuple or `T[N]` — it is **E0772**.
  `===` no longer means "equality with nothing converted".

  Migration: replace `a === b` on values with `a == b`; keep `===` where you meant "the same
  object".

- **`==` is content equality.** A `struct`, an enum with a payload and a class are compared through
  their `equals`; without one, `==` is **E0761** (hint: `@derive(Eq)`, or `===` for identity). An
  enum with a payload was compared by tag alone (`Shape::Circle(1) == Shape::Circle(2)` was true);
  two objects were compared by address. `@derive(Eq, Hashable)` now applies to `struct` and `enum`
  too (field by field; tag then payload).

  Migration: `@derive(Eq)` the type, or write `a === b` where the object itself was meant.

- **`var` replaces `let mut`.** A binding the body reassigns is declared `var n = 0;`, and
  `var (a, b) = pair();` for a destructuring. `let mut` is a parse error whose hint names `var`.
  `mut` now has one meaning: on a parameter or a receiver, the callee writes what the caller passed.

  Migration: replace `let mut` with `var` (a file-scope `let mut` included). `axle fmt` prints the
  new keyword, and the editor offers *Make it a `let`* on a `var` nothing reassigns.

- **A `let` keeps what its name designates.** For an object, a `T[]` or a `Shared<T>` that is the
  handle: `b.x = 5`, `xs[0] = 1` and a `mut self` call through a `let` are accepted, and `b = other`
  is **E0004**. For a value — a struct, a tuple, a `T[N]` — it is the whole value: writing a field or
  an element of it, calling a `mut self` method on it or granting it `mut` is **E0004** too.

  Migration: declare `var` a struct, tuple or `T[N]` binding the body changes in part.

- **Changing part of a copy read out of a place says `copy` (`E0799`).**
  `var it = items[i]; it.x = 1;` changed a copy and left the element as it was. It is refused; replacing the whole value
  (`it = other`) is not.

  Migration: `var it = copy items[i];` to keep a copy you change, or write the place itself,
  `items[i].x = 1;`.

- **A parameter is never reassigned (`E0004`).** `fn f(n : i32) { n = n - 1; }` is refused, with
  every prefix, `mut` and `own` included. A `mut` parameter held by value (a struct, a tuple, a
  `T[N]`) keeps its whole-value store: `p = P { … }` writes the caller's value, as `p.x = …` does.

  Migration: copy the parameter into a local of its own name at the top of the body,
  `var left = n;` (`var left = copy p;` for a struct the body changes in part, `E0799` otherwise). A
  local cannot take a parameter's name (`E0003`).

- **`mut` on a number, a `bool`, a `char`, a `string` or an enum parameter is refused
  (`E0797`).** Nothing the callee did reached the caller through it.

  Migration: remove the `mut`.

- **A call site writes the right a parameter claims (`mut x`, `own x`).** An argument that is a
  variable, a parameter, a field or an element is written `reset(mut p)` for a `mut` parameter and
  `keep(own b)` for an `own` one, whatever the type: a struct, an object, an array or a
  `dyn Trait`. A `Shared<T>` takes no marker: the callee takes a reference of its own and the
  caller keeps its. Leaving the word out is `E0798`; writing one the parameter does not claim is
  `E0795` (`own` on an object or an array used to be `E0795` everywhere). A value built in the argument, a
  receiver and a number, `string` or enum take no marker.

  Migration: add the word the compiler names in front of the argument.

## [0.23.0] - 2026-11-22 — `share` and `unshare` need a right to the value, `Closeable` closed on every path, and a long round of release fixes

### Breaking

- **`share x` needs a value the function owns whole (`E0521`).** `share` gives the object to a
  counted handle that releases it, so nothing else may still release it. Sharing a parameter the
  function only borrows (`fn lend(n : Node, …) { r.keep = share n; }`), a `self` / `mut self`
  receiver, a field (`share o.child`), an element (`share xs[0]`) or a local naming one of them
  compiled and released the object twice at run time. These are refused.

  Migration: declare the parameter `own n : Node` (or the receiver `own self`) so the function owns
  what it shares, or create the object counted from the start with `share new Node(…)` and store
  the `Shared<Node>` where the field or element was.

- **`unshare s` needs a reference the function holds (`E0521`).** `unshare` releases the reference
  it is given, whether or not it recovers the object. A `Shared<T>` parameter holds its caller's
  reference (`own s : Shared<T>` included: the caller's handle stays live), and a field
  (`unshare h.s`) or an element (`unshare xs[0]`) holds its container's. Each compiled and released
  that reference twice, aborting on a strong-count underflow or freeing the object under a live
  handle. These are refused.

  Migration: unshare the handle where it is held, in the caller, or copy it into a local first
  (`let mine = s; let o = unshare mine;`). The copy holds a count of its own, so its `unshare` is
  accepted and answers `null` while the parameter's caller, the object or the array still holds
  the handle. `own` on the parameter does not change this.

- **A field handed over through a local is refused like the field itself (`E0502`).** `let c =
  h.n;` names the object the field holds, so passing `c` to an `own` parameter or an `own`
  constructor parameter, or storing it into another object's field, gives `h.n` a second owner
  while `h` still releases it. `take(h.n)` was already refused; `let c = h.n; take(c)` compiled and
  the object was never released. It is refused at `c`. An enum field read this way is refused when
  handed to an `own` parameter; handed to an `own` constructor parameter it still compiles.

  Migration: the direct form is refused too, so restructure: keep the value in its holder and read
  it there, hand over the whole holder, or give the new owner a value of its own.

- **The end of `for (i of lo..hi)` is evaluated once, when the loop starts.** The start already
  was, and so is a computed array iterable. `hi` used to be read again on every pass, so a call in
  it ran each iteration (`for (i of 0..queue.size())`), and a body that shrank a variable or a
  field `hi` reads shortened the loop. The trip count is now fixed at entry.

  Migration: where the per-pass re-read was wanted, write the loop as
  `let mut i = 0; while (i < queue.size()) { …; i = i + 1; }`.

- **`E0511` is checked on every path.** A `Closeable` resource must be closed wherever its
  owner's life ends: each `return`, each `break` / `continue` that leaves the block declaring it,
  and the end of that block. A `close()` that only one branch reaches, or that sits inside a loop
  that may run zero times, no longer satisfies the rule, and a `return` before the `close()` is
  refused. An `own` parameter of a `Closeable` type is held to the same rule inside the callee.
  Handing the resource on still counts: `return f`, passing it to an `own` parameter, or storing
  it into a field. A throw is not followed, and a `Shared<T>` is not tracked.

  Migration: declare the resource with `try (f : File = new File(path)) { … }`, which closes at
  every exit of its block, or write `defer f.close();` right after the declaration. A `defer`
  closes when its block ends, so keep it in the block that declares the resource.

- **A read a `continue` reaches in a `for` update is checked.** In
  `for (…; …; i = i + step) { if (c) { continue; } step = 1; }` the `continue` skips the assignment,
  and the read of `step` in the update compiled to a read of an uninitialised value. It is refused
  with `E0010`.

  Migration: assign the variable before the loop or before the `continue`.

- **A `while (true)` left by a `break` in a nested `for` update can end.** The `break` leaves the
  `while (true)`, so a non-void function whose only exit is that loop ran past its end with no
  `return`. It is refused with `E0009`.

  Migration: add the `return` after the loop.

- **A `break` in a `for` update leaves the loop around that `for`.** It skips what the outer body
  does after the inner loop, including a `close()` there, and is refused with `E0511` when it
  skips one.

  Migration: close the resource before the inner loop, or move the `break` into the inner body.

- **Rebinding a `Closeable` that is still open is `E0511`** (`p = open2();` while `p` holds an
  unclosed resource).

  Migration: `p.close();` before the new assignment.

### Added

- **`axle build --emit=checks`.** Writes the bounds-check inventory: every
  guard the program still pays for, with its function, file and line. Under
  each indexed access are the reasons the analyses gave for not proving it in
  range; the guards outside an indexed access (a growing buffer's copy, a bulk
  copy, a loop's hoisted check, a word read or write) follow. The header counts
  the accesses kept (and how many sit in loops), the other guards, and the
  accesses proven and waived.

### Changed

- **An array of arrays releases its inner buffers.** A local `T[][]` whose slots are each filled
  with a fresh `new U[n]` (or a call that hands its buffer over), and are otherwise only read or
  written through (`grid[i][j]`, `grid[i].length`, `grid[i][j] = v`), now frees every inner
  buffer when it is released, and frees the one a store overwrites. Before, the inner buffers
  leaked unless each was freed with `drop grid[i]`. Any other use of a row — bound to another
  name, stored elsewhere, handed to a function that keeps it, or the whole array re-bound — still
  leaves the rows to the author, as does a `T[][]` class field or enum payload. A `drop grid[i]`
  empties its slot, so existing hand releases keep working and are never repeated.

- **A plain `new` put into a `Shared<T>` slot is `E0034` everywhere.** The diagnostic, with its
  `share new` hint, was raised at a `let` and a `return` only. A store, an argument, a struct
  field, an enum payload and a `super(...)` argument now give it too, where they gave a generic
  type mismatch.

- **A `break` or `continue` in a loop's test, update or `for` init belongs to the enclosing
  loop.** With no enclosing loop it is refused with `E0008` / `E0013`; it used to pass unflagged.

- **A buffer filled by a two-level loop nest is no longer zeroed first.**
  `for (y of 0..H) { for (x of 0..W) { buf[y * W + x] = … } }` over a `new T[H * W]` (or
  `buf[i]` through a `let i = y * W + x;`) writes every cell exactly once, so the allocation skips
  its zero-fill, as it already did for a single fill loop.

- **Appending to a growable buffer no longer checks its index.** The store
  `self.data[self.len] = v` behind `ArrayList.add`, and the same shape in a user class with a
  doubling grow helper, is proven in range on both sides and runs without a bounds check. Five
  shipped benchmarks lose one or two bounds checks each.

- **An assignment before every `break` survives the loop.** A local assigned before each
  `break` of a `while (true)` or `for (;;)`, or in a `do … while` body before its test and its
  `break`, was refused with `E0010` when read after the loop, and a constructor field assigned the
  same way with `E0740`; both now compile.
- **An exhaustive `match` whose every arm assigns counts as assigned.** `let mut x : i32; match e { A => x = 1, B => x = 2 }` followed by a read of `x` was refused with `E0010`, and a constructor assigning a field in every arm of a `match` with `E0740`; both now compile. An arm that does not assign, or a `match` that does not cover its scrutinee, is still refused.
- **`min` / `max` bound an index.** `let a = (x + k).min(w - 1).max(0);` on `i32` or `i64`
  proves `0 <= a < w`, so `px[a]` loses its bounds check when a guard such as
  `if (w <= px.length)` dominates the loop. The clamped read of a stencil no longer pays a
  check per load.
- **A loop calling a method through a trait can hoist its bounds checks.** When every class
  implementing the trait method leaves the loop's arrays alone, the per-element checks become
  one check before the loop, as they already did for a direct method call.
- **A literal inclusive range costs what an exclusive one does.** `for (i of 0..=100)` no longer
  pays a wrap test per iteration; a bound at the type's maximum or known only at run time keeps it.
- **`f32` rounding to an integer stays in single precision.** `floorToInt`, `ceilToInt`, `round`
  and `truncToInt` on `f32` no longer widen to `f64` first; every result is unchanged.

### Fixed

- **A value stored into a `Shared<T>` parameter is released.**
  `fn take(s : Shared<Node>) : i32 { s = share new Node(9); return s.v; }` never released the new
  `Node`: the parameter holds its caller's reference, and nothing released what the callee put in
  its place. The callee now releases each value it stores into the parameter, at the next store
  or when it returns, on every path, including a store inside a branch or a loop. Returning the
  parameter hands its value to the caller, and the caller's own value is still released once, by
  the caller.
- **An `own` parameter whose element or field address is taken under `unsafe` is released.**
  `fn find(own xs : i32[]) : i32 { unsafe { let base : ptr = &xs[0] as ptr; … } }` never
  released `xs`: taking the address counted as handing the array on, so neither the caller nor
  the callee freed it. The callee now treats the pointer as it does for a local array: the
  parameter is released once the pointer's last read is done, and kept when the pointer itself is
  returned. As for a local, a pointer stored into a field or an element does not keep the
  parameter alive, so it must not be used after the function returns.
- **An enum or a struct literal handed to an `own` constructor parameter no longer crashes.**
  `let o = new Other(Slot::Full(new Node(1)));`, with `constructor(own s : Slot)`, crashed when
  `o` was released: the `Node` was placed in the function's arena, and `Other`'s destructor then
  released it as an ordinary allocation. The same happened to an object inside a struct literal
  (`new Holder(Pair { n: new Node(1), k: 2 })` with `own p : Pair`). What the kept value carries
  now stays an ordinary allocation, released once by the object's destructor.
- **A struct literal that takes one field and carries another releases the field it took.**
  `let two = Two { a: new Node(1), b: named };` released neither field: `named` keeps its own
  release, and the `Node` built for `a` was never released. The struct's destructor now runs
  over the fields the literal took, with `b` emptied first.
- **A store into a field a struct literal carried no longer frees the value twice.**
  `let mut two = Two { a: new Node(1), b: named }; two.b = new Node(2);` released `named`'s value
  at the store while `named` released it again at the end of its scope, and the program crashed.
  The store now releases nothing it displaces, and the new `Node` it puts in `b` is released by
  the struct's destructor, also when the store runs on one path only. A buffer or a `string`
  stored the same way, or a second object stored into the same field, is still not released.
- **An object returned out of a field of a local object is released by the caller.**
  `fn leafOf() : Leaf { let b = new Branch(new Leaf(5)); let t = b.leaf; return t; }`, or
  `return b.leaf;`, kept `b` alive for the object it handed out, so neither `b` nor the `Leaf`
  was ever released. The field is now emptied before `b` is released, and the caller owns the
  `Leaf`. A holder passed to a call, a name copied into a second one, or a class with its own
  `drop()` keeps the holder alive as before.
- **An index under `for (i of 0..xs.length)` traps when the loop rebinds `xs`.**
  `for (i of 0..xs.length) { s = s + xs[i]; xs = ys; }` with a shorter `ys` read past the end
  of `ys` with no trap: the loop counts to the length `xs` had on entry, and `xs[i]` carried no
  bounds check. A body that may rebind the array it counts over, by name or through its
  address, now keeps the check, and `xs[1]` stops the program with
  `index 1 out of bounds for length 1`.
- **A value handed on along one path only is released on the others.** A local stored into a
  field or an array slot, parked by a constructor (`if (c) { let b = new Box(a); … }`), put in
  an enum payload, or turned into a `Shared<T>` with `share` under a condition was released by
  nobody on the path that skipped it; only a move into an `own` parameter was followed. Each of
  these now releases the value on the paths that keep it. A buffer parked in an object built on
  every turn of a loop and then refilled (`let held = new Bytes(buf, k); buf = new i8[8];`)
  releases the last buffer at the end of the function.
- **An `own` parameter handed on along one path only is released on the others.**
  `fn f(own a : Node, c : i32) : i32 { if (c > 5) { return eat(a); } return 0; }` released `a`
  on neither path, so the `Node` leaked whenever `eat` was skipped. A parameter handed on only by
  calls, constructors, stores, enum payloads or `share` is now released on the paths that keep it.
- **A name given a value of its own on some paths, then handed on, releases each value once.**
  `let b = a; if (c) { a = new Node(2); } eat(a);` left the value `a` and `b` shared unreleased:
  which value `a` hands on depends on the path. The compiler now records which one left, and
  releases the other at the end of the function.
- **A cancelled `async fn` releases the value a name stored into after a wait was copied from.**
  `let b = a; await Async::sleep(n); a = new Node(2);` cancelled at the wait leaked the first
  `Node`, on every path or with the store under a branch.
- **A `drop` in a `defer` after a reassignment releases both values.**
  `let mut a = new T(1); a = new T(2); defer { drop a; }` released only the second value. A
  reassignment written in the same block, before the `defer`, now releases the value it replaces.
- **A local returned into a nullable return type is released by the caller.**
  `fn make() : T | null { let l = new T(); return l; }` left the returned object unreleased.
- **A scratch buffer read through a pointer in a returned value is released.**
  `let p = bufferPtr(store); return stringFromBytesRaw(p as ptr, n);` copied the bytes and never
  released `store`; `std::text::version`'s prerelease and build accessors leaked the same way.
- **A builder method's result bound to a name no longer frees the builder twice.**
  `let c = b.addArg("x").setDirectory(d);` on a `ProcessBuilder` made `c` a second owner of
  `b`'s handle, and the program crashed when both went out of scope. The same reading let
  `return sb.append(x)` keep `sb` in the frame it was returned from, so the caller read a
  released `StringBuilder`. A name bound to a stdlib method that hands its receiver back is
  now the receiver under a second name, released once.
- **A value awaited through a `Future` field is released.** `let p = await holder.f` left the
  task's result unreleased even when every store into `f` was a `spawn` or an `async fn` call:
  the result's destructor never ran and its memory was lost. The field now counts as a launch
  handle when each store into it is one; a store from a parameter, a field, a call or an address
  taken still leaves the result with its producer, as before.
- **An argument of an awaited `async fn` that returns a view of it is released.**
  `let n = await view(h);`, with `async fn view(h : Holder) : Node { …; return h.node; }`, left
  both `h` and its node allocated, and so did `await view(new Holder(…))`. The caller now
  releases the argument at the end of its scope, as it does for the same call made without
  `async`. A future stored and awaited later still leaves the argument unreleased.
- **A loop that passes a borrowed field along a long chain of copies is checked to the end.**
  The ownership checks walked a loop body at most eight times; a field alias handed down more
  links than that, or two aliases swapped each iteration, could reach a call that moves it
  without the error being reported. Such a program is now refused with the error it owes
  (`E0765` for a receiver field moved through the alias), and a swap of two aliases compiles
  as before.
- **A bounds check is no longer dropped after a store through another name.** From `-O1` up,
  a proven `i < b.size()` or `i < b.data.length` survived a store that changed it through an
  alias (`let q = b; q.len = 0`), a field path (`h.bag.len = 0`), a pointer (`*p = 0`), the
  guarded name itself (`b.len = 0`, `b.len -= 4`), or a method that shrank the size with
  `-=`, `--` or through another argument. The program then read a stale value or out of
  bounds where `-O0` stopped on the index. A method writing another instance's field through a
  field path (`h.ring.buf = …`) also kept that instance's class invariant, and its masked
  accesses read out of bounds.

- **A function that fills a buffer and returns it releases its caller's arguments.** With
  `let out = new i64[2]; out[0] = …; return out;`, a caller writing `return halvesOf(bytes, n)`
  kept `bytes` alive in case the result named it, and leaked it on every call.

- **A nullable result is released by its caller.** A function returning `null` or a new object
  (`fn maybe(k) : Holder | null`) handed back an object nobody released, whether the caller bound
  it to a name or passed it straight to a parameter.

- **A struct that returns the buffer it filled is released by its caller.** With
  `let xs = new i64[n]; …; return SB { xs: xs, n: n };`, the caller never released the struct, and
  every buffer leaked.

- **A list built as `head = new Cell(t, head)` is released.** A function that accumulated a list
  that way and returned it handed its caller a list nobody released, element by element.

- **Reading an array field of numbers into a local no longer leaks the field's buffers.** A
  method that wrote `let data = self.data;` and only indexed `data` made the field count as shared
  across the whole program: every buffer a later store replaced, and the last one at teardown,
  was never released. Such a local is a view while it is read in place and nothing stores into
  the field under it. An array of objects read that way still keeps its buffers, a leak rather
  than a second release.

- **A call result read through a field releases the result in more places.** `got += make().tag`,
  `h.tag = make().tag` and a struct result that owns a buffer (`makeSB(k).n`) released nothing the
  call returned.

- **A field read straight off a call result releases the result.** `let s = make().surface;`,
  `n = n + make().size` and `total(make().surface)` never released the object `make()` returned, nor anything it
  owned; the same held for `source.graph().surface` over a `Shared` result. The result is
  released at the end of the enclosing scope, so the field read stays valid until then.

- **`--alloc-stats` no longer counts one string release too many.** A counted string released
  inside the runtime (an exception's message, thread teardown, `printf`) left its address
  behind, and a runtime-built string later handed the same buffer was counted as a release with
  no allocation. Every string release is now counted by the recycler itself.

- **`b = a.me()` followed by a move of `b` on one path no longer leaks `a` on the other.** When
  `me` returns its receiver, the store makes `b` another name for `a`'s object; the object is now
  released once on the path that keeps it, with the value the store replaced.

- **A cancelled `async fn` releases an object it moved on one path or copied into a second name.**
  `let b = a; await …` or `if (c) { eat(a); } await …` left the object behind when the task was
  cancelled at the suspension; the frame now clears the slot where the value leaves and releases
  what it still holds on cancel. One form still leaks on cancel: a copied name given a new value
  after the suspension.

- **An object picked by `?:` and lent to an awaited task no longer crashes the compiler.**
  `let c = first ? new Cell(4) : new Cell(9); let f = spawn read(c); await f;` stopped with an
  internal error when `c` was read after the `await`, and leaked otherwise. The object is now
  released once after the join, whichever arm ran.

- **An `async fn` that reassigns a moved or aliased local after an `await` no longer crashes.**
  A local copied into another name (`let b = a;`) or moved on one path only, then given a new
  value after a suspension, was freed a second time when the coroutine finished, and the program
  aborted. Each value is now released once. The same function also releases the values it used
  to leak: a dropped local stored into, a name of a shared value stored into under a branch or
  twice. A coroutine cancelled while it holds such a local leaks it.

- **A counter started near its type's maximum keeps the lower-bound check of its index.** At
  `-O1` and above, a 64-bit local stepped by a constant (`i = i + 1001;`) was taken never to go
  negative, whatever value it began from. Started close enough to the maximum, it wrapped on the
  first step, passed an `i < a.length` guard, and read below the array without a diagnostic. The
  step is now admitted only when the counter's starting values leave room for it; a counter that
  begins from another variable or an array length keeps its check.

- **A name moved on one path, then handed a borrowed value, frees what it held.** After
  `let mut a = new i64[4]; if (c) { sink(a); }` with `sink` taking `own`, a store `a = other;`
  of a value the function does not own leaked the first buffer on the path that did not move it.
  The store now frees it there, and the end of the scope still leaves `other` to its owner. A
  stored value that reads `a` itself (`a = pick(a, other)`) keeps the leak.

- **A wrapped counter divides with signed rounding.** At `-O1` and above, a local stepped by a
  constant (`counter = counter + 1001;`) and then divided or reduced by a power of two
  (`counter / 8`, `counter % 8`) was rewritten into a logical shift or a mask, on the assumption
  that it could never go negative. Integer `+` wraps, so a counter started near its type's
  maximum turns negative after one step, and the shift returned a large positive quotient. Such a
  division now keeps its signed rounding; one whose dividend is known non-negative on every run
  is still reduced.

- **An object whose constructor calls one of its own methods is released again.** A
  constructor such as `constructor(n : i32) { ...; self.fill(i); }` was read as keeping a copy of
  `self` in the method it called, so the object was moved off the stack and then released by
  nobody, with every buffer it owned. A call that only lends `self` no longer counts as a copy;
  a callee that keeps its argument, or returns it, still does.

- **An object whose constructor calls a method of a struct field is released.** A
  constructor such as `constructor(o : Options) { self.install = Install { … }; let root =
  self.install.root(); … }` was read as keeping the object in the struct method it called, so the
  object was allocated on the heap and released by nobody, with everything it owned. A struct
  method that keeps nothing and returns a `string`, a number or a struct of those now only
  borrows the field; one that stores its receiver or returns a pointer into it still keeps the
  object.

- **A struct method is read for what it does with its arguments.** A call to a method of a
  `struct` was treated as one whose callee could not be found, so every argument handed to it
  was assumed kept: a value passed to `spot.measure(buffer)` was never released by its caller.
  The method's body and parameters now answer, as they do for a class method.

- **A value dropped on one path, then replaced, is freed on the other.** `let mut a = new
  Node(c); if (c > 5) { drop a; } a = new Node(2);` leaked the first object on the path that
  skipped the `drop`, and so did the same with a second name (`let b = a;`) dropped in the
  branch. After `let b = a; drop b;` or `eat(b);` on every path, `a = new Node(2);` now gives
  the new object to `a`, which frees it; it leaked before.

- **A second name keeps its object when the first is replaced on one path.** After `let b =
  a;`, a store into `a` under a branch or in a loop (`if (c > 5) { a = new Node(2); }`), or two
  stores in a row, leaked the replaced objects, and the first one too unless `b` was handed on.
  Each object is now freed once: the first by `b`'s side (or by the function `b` was passed to),
  each replacement by the next store or at the end of the scope. A replaced name that is itself
  passed on, returned, or copied after the store, and an array whose elements own memory, keep
  the leak. Inside an `async fn` these shapes keep the leak, and so does a value dropped on one
  path then replaced.

- **A function returning one object out of an array releases the rest.** `return items[1]` out
  of an array of objects (built in the function, or received as an `own` parameter) kept the
  whole array and every object in it alive. The returned object is now taken out of the array,
  the array and the other objects are freed, and the caller frees the one it received. The index
  must be a literal or a variable; a computed index keeps the leak.

- **An array re-bound while a second name holds it frees both arrays.** After `let b = a;
  a = mk();` the old array was freed by nobody. `b` now frees it, with its objects, and `a`
  frees the new one. A re-binding under a branch or in a loop keeps the leak.

- **A method that returns `self` no longer frees its receiver twice.** `let b = a.me();
  eat(b);`, where `me` hands back its receiver and `eat` takes an `own` parameter, released `a`
  at its scope exit after `eat` had released it, and `return a.me();` could hand out an object
  living in the returning function's frame. The compiler now reads such a result as a second
  name for the receiver: moving it moves the receiver, on every path or on one, and returning
  it keeps the receiver alive. A result that may be one of several arguments is never released
  through any of them when it moves on (a leak rather than a double free).
- **A `drop` in a `defer` or a `finally` releases on the exits before it.** `let a = new
  Node(); if (c) { return 1; } defer { drop a; }` leaked `a` on the early `return`, and so did
  the same `drop` in a `finally` for an exit taken before the `try`. When the variable is
  declared in the block holding the `defer` or the `try` and never reassigned, an exit taken
  before that point releases it, and the deferred body releases it on every exit after.
- **An array of objects passed to an `own` parameter, or re-bound to a new array, releases its
  objects.** `fn total(own items : Item[])` freed the array but not the `Item`s in it, and
  `a = mk();` on an array of objects freed the old array without its objects. When every caller
  hands over an array whose objects nothing else names, the callee now frees them with the array;
  a re-bound array frees the old objects at the store when no other name for one of them is
  still in use. A caller that keeps such a name, anywhere in the program, keeps the leak.

- **A `break` or `continue` in a `for` update releases what the outer loop held.** The jump
  leaves the loop around the `for`, but the objects that loop's body had declared were not
  released on that path and leaked. They are now freed there.

- **A loop that calls a function overwriting a `mut` struct parameter keeps its bounds checks.**
  In `for (i of 0..n) { t = t + h.data[i]; reset(h); }`, where `reset` does
  `h = Holder { data : [1, 2, 3, 4] }`, the loop's guard was hoisted before the loop against the
  array `h.data` held at entry, so an iteration reading the replaced array was no longer checked.
  Each iteration is checked again.
- **A `drop` through a copy of a name, on one path only, no longer leaks on the other.**
  `let a = new Node(c); let b = a; if (c > 5) { drop b; return 1; } return 0;` left the object
  unreleased on the path that skipped the `drop`. The scope exit now releases it there, and
  releases nothing more on the path that dropped it, whichever of the two names the `drop` used.

- **A value with two names is released when one of them is given a new value.**
  `let mut a = new Node(c); let b = a; if (c > 5) { return eat(b); } a = new Node(2);` left the
  first object unreleased on the path that did not move it. The store now leaves that object with
  `b`, released at the end of the block unless it was moved, and `a`'s new object is released on
  its own. The store must be a statement of the block that declares the names, run once.

- **A `string` returned out of an array the function owns no longer keeps the array alive.**
  `fn pick(own words : string[]) : string { return words[0]; }`, and the same `return` out of a
  local array literal, left the whole array unreleased. The returned string is now a copy and
  the array is released.

- **A `string` returned through a second name on an owned array no longer keeps the array alive.**
  `let w : string[] = words; return w[0];` left `words` unreleased where `return words[0];` did
  not. The returned string is now a copy through any chain of names, and the array is released.

- **A string-array literal handed to an `own` parameter compiles at `-O 2`.**
  `let words : string[] = ["ab", "cd"]; take(words);` stopped at `-O 2` with an internal codegen
  error (`lvalue: Local(…) not bound`); it now compiles at every level.

- **An `extern "C" fn` with a body keeps the C calling convention.** In a whole-program build an
  exported free function was declared with LLVM's private `fastcc`, which C code calling the
  symbol does not use. Exports, like natives and `main`, now always use the C convention, on
  their definition and on every call from Axle code.

- **A borrowed place rebound on one path only is still tracked.** A local bound to a field of
  `self` or to a borrowed parameter and then rebound inside an `if`, a loop or a `match` kept no
  alias on the other path, so handing it to an `own` parameter (`E0765`), launching it (`E0509`) or
  returning it (`E0513`) went unreported. The alias now stands until a rebinding that runs on
  every path.
- **A borrowed place bound at the end of a loop body is tracked on the next turn.** A local
  bound to a field of `self` or to a borrowed parameter after the statement that hands it on, in
  the same loop body, was not seen as that place when the next turn reached the statement, so
  `E0765`, `E0509` and `E0513` went unreported and the program freed the object twice.
- **A `drop` of a local copied from a rebound alias no longer refuses the field.** `let a = h.buf;
  a = new i32[2]; let b = a; drop b;` released the fresh buffer, but a later read of `h.buf` was
  refused with `E0506` as though `b` still named it.
- **A binding the body re-initialises is readable by a `do … while` test.** The ownership check
  read the test before the body, so `do { a = new Node(); } while (a.v < 3);` after `a` had been
  handed away was refused with `E0501`.
- **An exception thrown by a struct, enum or primitive behind a trait is no longer lost.** When a
  trait had a class implementer that never throws and a value-type implementer that does, the call
  through the trait was taken as unable to raise, so the caller's `catch` never saw the exception.
  The compiler now follows every body a trait call can reach, the ones reached through a value's
  coercion box included.

- **A narrow loop counter no longer loses its bounds check.** An `i8`, `i16` or `i32` index stepped
  by `i += 1` outside a loop header that compares it in its own type was assumed to stay
  non-negative. At `-O2` it wrapped to a negative value and read the bytes before the array with no
  trap. The lower-bound check now stays unless the counter's type is wide enough never to wrap in a
  run, or its own `while` / `for` header guards the step.
- **A name given away on one path and grown in place on the other is released once.**
  `if (c) { eat(b); } else { b = grow(b); }`, with `grow(own b)` returning a new object, released
  `b` at the end of the scope on the path that had given it away, a double free. The name now
  carries a flag that says which path moved it, and the statement `b = grow(b)` is ordered
  against it: the callee owns the old value, and the name owns the new one.
- **A constructor that raises releases the fields it already wrote.** `self.data = new i32[8]`
  or `self.slot = Slot::Full(new Node(1))` followed by a `throw`, or by a call that raises, left
  what the field held allocated: the half-built object's block was freed, its fields were not.
  A field written as a statement of the constructor's own body is now released on the way out,
  without running the author's `drop()`. A field written inside a branch, a loop or a `try` still
  leaks, never double frees.

- **`spawn new C()` no longer frees an object its constructor parked.** A constructor that stored
  `self` in a registry or a collection and then raised had its object freed by the spawn, leaving a
  dangling reference. The spawn now follows the same rule as a plain `new`: the block is released
  only when nothing else may name it.

- **A buffer handed to an `own` parameter is released unless the returned value names it.**
  `buf = grow(buf, n)` where `grow` copies elements or the length out of its `own` buffer and
  returns a fresh one leaked the old buffer once per call, and so did an `own string[]` the callee
  only read lengths from. The callee now releases the parameter at every exit, unless the value it
  returns, or a name bound to part of it, may name its storage.

- **A payload read out of a field into a local is released with its holder.** `let s = h.slot;`
  where `slot` holds an enum owning an object or a string left the payload unreleased for the whole
  run. When `s` is only matched in place and nothing the function runs can release the holder, the
  holder's destructor now releases the payload; a copy that leaves the function still keeps it.

- **An enum passed to an `own` parameter is released by the callee.** A function taking
  `own s : Slot` and matching on it left the payload unreleased, since the caller had given
  the enum up and the callee never took it over. The callee now releases it at every exit,
  unless it returns, parks or passes the enum on.

- **A payload built into a named local and stored into an enum field is released with its holder.**
  `let n = new Node(1); self.slot = Slot::Full(n);` left the object (or array) unreleased for
  the life of the program; it is now released when the holder is, as `Slot::Full(new Node(1))`
  already was. A local read again after the store keeps leaking rather than being freed twice.

- **A buffer replaced while a task still reads it is released once the task is awaited.**
  `s = [..]` after `spawn f(s)` leaked the old buffer. When the function awaits every task
  launched on `s` before it returns, the old buffer is now released after those awaits.
  A body with a `try`, or an assignment inside a nested block or a loop, still leaks it.

- **An object handed to an `own` parameter on some paths only is released on the others.**
  A name passed to an `own` parameter behind `&&`, in a condition, or in a `let` or a `return`
  inside a branch leaked on every path that never made the call. The caller now releases it
  exactly on those paths, and never where the callee took it.

- **A name assigned the value of another, then handed to an `own` parameter on one path, no longer
  leaks.** `b = a;` followed by a conditional `eat(b)` leaked the value `b` held before the
  assignment and the value both names share on the path that skipped the call. The old value is
  released at the assignment and the shared one once, on whichever path ends.

- **A binding declared in a `for` header and handed to an `own` parameter inside the loop is
  released on the paths that do not hand it on.** The binding leaked when the loop body skipped
  the call.

- **A buffer or object dropped inside a branch that leaves is released on the other path.**
  `if (c) { drop buf; return 0; }` followed by a later use leaked `buf` whenever `c` was false.
  A name that stands alone and is never reassigned now releases at its scope exit on the path that
  skipped the `drop`, and never where the `drop` ran.

- **A buffer an `async fn` hands to an `own` parameter on one path is released on the other.**
  The binding leaked whenever the branch that moved it was skipped. The flag that tells the two
  paths apart now lives in the coroutine frame, so it survives a suspension.

- **An object a function means to hand on is released when the function leaves without it.**
  `let t = new Leaf(x); check(x); return t;` leaked `t` when `check` raised, and so did the
  same shape ending in `h.a = t` or in a call that takes `t` by `own`, or an early `return`
  above the line that hands `t` on. On those paths the object is now released; on the path
  that hands it on it goes to its new holder as before.

- **An object a function returns, stored into an array field, is released with its holder.**
  `self.items[i] = make(v)`, where `make` returns a fresh object, left every such element behind
  when the holder was destroyed, while `self.items[i] = new Item(v)` released them. Both now
  release each element once, and so does a call through a trait whose every implementation
  returns a fresh object.

- **An object whose constructor stores `self` elsewhere is no longer placed in the arena.**
  `constructor(mut reg : Registry) { reg.last = self; }` hands the object to `reg`, which outlives
  the allocating function; the arena rewound it under the holder, whose destructor then freed it.
  Such an object now lives on the heap, owned by the holder.

- **A move followed by `break` or `return` inside a loop is no longer refused as `E0505`.**
  `for (…) { if (c) { eat(a); break; } }` leaves the loop on the path that consumed `a`, so no
  later turn reads it; the check used to send that path back to the loop header. A move followed
  by `continue`, or by nothing, is still refused, and so is a read of `a` after the loop.
- **An object whose constructor stores `self` somewhere that outlives the frame is no longer
  placed on the stack.** `reg.last = self;` in a constructor made its holder free a stack slot
  (`free(): invalid pointer`); such an object now stays on the heap and its holder releases it.
- **An object a task is launched on and the function awaits is released.** `let c = new Counter();
  let f = spawn bump(c); …; await f; return c.n;` leaked `c` whenever the function named it after
  the launch, launched it twice or read it in the loop that joins each turn. The function now
  releases it after the awaits, on every normal exit. A path that raises between the launch and
  the await still leaves it unreleased, and an object whose task is never awaited on some path, is
  awaited under `.timeout(ms)`, or sits in a function with a `try` is left as before.
- **An object lent to a `spawn` through one of its fields is released.** `spawn work(j.ds)`, where
  the launching function never names `j` again, leaked `j` and `j.ds`; the task now takes the
  whole object and releases it once the target returns.
- **A function's result handed to an `own` parameter on one branch is released on the other.**
  `let b = make(); if (c) { eat(b); }` leaked `b` whenever `c` was false; the result of a call
  that returns a fresh value is now released on the path that did not move it.
- **A buffer or object moved through a copy of its name on one branch is released on the other.**
  `let b = a; if (c) { eat(b); }` (or `eat(a)`) leaked the value whenever `c` was false; the two
  names are one value and one flag now says which path gave it away.
- **A value stored after an `own` move is released.** `b = grow(b, ..)` (and any
  `eat(a); a = new Node(2);`) left the new value unreleased; it is now released once, at the
  scope's exit or the next replacement. The http client's read loops no longer leak a buffer per
  growth.
- **A heap object whose constructor raises is freed**, unless the constructor stored `self`
  somewhere before raising (then it is left, as it was). The fields the constructor wrote as
  statements of its own body are released with it, as the entry above says; a field written
  inside a branch, a loop or a `try` leaks.
- **A `share new` whose constructor raises releases its block**, under the same condition as a
  heap object (the constructor kept no copy of `self`).
- **`new C(f())` no longer leaks when `f()` raises.** The arguments of a construction are now
  evaluated before its memory is taken, so a raising argument leaves nothing behind.
- **A constructor that declares what it throws is released when it raises, wherever its object
  goes.**
- **A caught exception's message kept in a `string | null` local is released.**
- **An object or buffer passed to an `own` parameter on one path only is released on the other.**
  `let a = new Node(1); if (c) { eat(a); }` leaked `a` when `c` was false, and a later
  `a = new Node(2);` overwrote it unreleased; the program now releases the value on whichever
  path still holds it, including the one a loop iteration or an `else` arm skipped. A value
  obtained from a call, or copied from another name, is still released only where the move is
  unconditional.
- **`-O3` no longer stops the compiler inside LLVM** with `Instruction Combining … did not reach
  a fixpoint` on valid code.
- **Declaration order no longer decides subtyping.** A class declared below the code that uses
  it is accepted where its trait or its base is expected (`Shared<Sum>` for `Shared<Kern>`, a
  `Der` for a `Base`); this was refused with `E0001`.
- **The fallback of an expression `catch` takes the caught type.**
  `let r : i64 = risky() catch _ { 0; };` was an internal codegen error; a literal fallback now
  takes the width of the expression it replaces.
- **An accessor returning a `Closeable` field no longer asks the caller to close it.**
  `let r : Res = self.pick();` over a field was refused with `E0511`; a result that is a view of
  its receiver carries no `close()` obligation. A fresh resource bound to a local still does.
- **`drop a; a = new T(..);` releases the new object.** The object stored after a `drop` was
  never released; it is now released once, at its scope's exit or its next replacement.
- **Leaks closed.** Each of these is now released once:
  - an owned temporary handed to a borrowed parameter in the middle of an expression
    (`peek(new A()) + peek(new B())`, an `if` condition, a nested call argument);
  - a value stored into a borrowed parameter (`fn f(a : i32[]) { a = new i32[1]; }`);
  - the payload of an enum held in a class field, when the field is replaced and when the object is
    torn down;
  - an object returned from a local that was reassigned (`a = new Node(2); return a;`);
  - a scalar buffer a constructor only reads, when the new object is returned.
  - the array a field held before it was replaced, when some function reads that field through a
    local bound to an accessor (`let raw = buf.raw();`) and cannot itself rewrite it.

## [0.22.0] - 2026-11-16 — `copy` and `own` on structs, `mut` required for any write through a parameter, and `f32` math in single precision

### Added

- **`copy a` and `own a` on a struct.** `let b = copy a;` gives `b` a value of its own: every
  array the struct holds is duplicated, its strings are cloned and its `Shared<T>` handles are
  shared, so writing through `b` never shows through `a`. `let b = own a;` hands the value
  itself to `b` and copies nothing; `a` is dead and reading it is `E0501`. Both work as an
  argument (`keep(copy a)`, `keep(own a)`) and anywhere a value is written. `copy` is a word
  only in front of a value: a variable or a function named `copy` keeps working. An object
  field is duplicated by the `clone()` its class declares (`pub fn clone(self) : Cell`, written
  by hand or by `@derive(Clone)`). An array of structs or of such objects is copied element by
  element, and a field that may be `null` stays `null` or gets a copy of what it holds. A
  struct holding an object of a class without `clone()`, a function value or a `Weak<T>` cannot
  be copied (`E0796`); `own` accepts it.
- **Read-and-write opens by a name that is not ASCII.** `std::ffi::runtime::fileOpen` takes
  two more modes, `OPEN_UPDATE` (`"r+b"`: an existing file, read and rewritten in place,
  nothing truncated) and `OPEN_RECREATE` (`"w+b"`). On Windows, `std::ffi::libc::fs::fopen`
  reads the name through the ANSI code page, so `fopen("rf_§_é.bin", "w+b")` created
  `rf_Â§_Ã©.bin`, which `Path` could neither see nor delete; a file read and written by
  position now opens through `fileOpen` under the name `Path` uses.

### Changed

- **A program built on libraries compiles faster, and checks less of them.** `axle build`
  now drops, before checking, the functions of a dependency that your program never reaches.
  Your own crate is still checked in full, called or not. An error in a dependency function
  nothing reaches is therefore no longer reported by a build of your program: run
  `axle check` on the library, or build it on its own, to check it whole. On a game built on
  two library crates the analysis phase drops by about a fifth.

### Breaking

- **A trait implementation must honour each parameter's `own` / `mut` / borrowed convention.**
  A class method that declared `own b` where the trait lends `b`, or a borrow where the trait
  hands `b` over, was accepted. A call through the trait trusts the contract while the class body
  runs, so the first released a value the caller still owned (a use-after-free) and the second
  leaked it. Both are now `E0029`. A read-only parameter still honours a `mut` one. Migration:
  declare the convention the trait declares.

- **A malformed escape in a character or string literal is a lex error.** `'\q'`, `'\u{110000}'`
  and `"\u{}"` were read as `?` without a word, so the program held a character its author never
  wrote. They are now refused where they stand. Migration: write the character you meant, or
  `\\` for a literal backslash. A string keeps an escape it does not define (`"a\qb"` is still
  the four characters written); only its `\u{…}` must name a Unicode scalar value.

- **A `${…}` hole holds exactly one expression.** `"${a b}"` read `a` and dropped `b` without
  a diagnostic; the token after the expression is now refused. Migration: split the hole
  (`"${a}${b}"`) or write the expression you meant.

- **A read-only parameter can no longer be written through a local that names it.**
  `fn reset(c : Counter) { let d = c; d.n = 0; }` wrote the caller's object although `c` is
  declared without `mut`; it is now `E0283`, like `c.n = 0`. So are a `mut self` call on a
  local bound to an object `c` holds (`let inner = c.cell; inner.bump();`), a write through a
  cursor moved along `c`'s links, and the same through a `for` variable or a `match` binder
  reading `c`. Migration: declare the parameter `mut`, or bind the local to a new object. A
  value copied out of the parameter (a number, a string, a struct) is not an alias and stays
  writable. A reassignment does not release the alias: `d = new Cell(1)` after `d = c.cell`
  still counts `d` as `c`'s object, so bind the fresh object to a new local.

- **A struct that holds an array, an object or a `Shared<T>` is no longer copied by a bare
  assignment.** `let b = a;` on such a struct made two values name one buffer: an element
  written through `b` changed `a`. The line is now `E0794`, and so is the same read in a
  store (`h.inner = a;`), a literal (`Outer { inner: a }`), a returned field
  (`return h.inner;`) and an argument to an `own` parameter. Migration: write `copy a` to
  duplicate the value, or `own a` to hand it over. A struct of plain data (numbers, `bool`,
  `char`, `string`, enums that hold nothing, and structs of those) is copied as before, and a
  parameter without `own` is still passed with no gesture: `total(a)` is unchanged. The same
  read as a tuple member (`(a, 1)`) or in an arm of a conditional (`c ? a : b`) is refused too.

- **A struct that holds an array, an object or a `Shared<T>` is refused as the element of a
  stdlib collection.** `ArrayList<Buf>` reported two unrelated errors about `Buf | null` and
  equality; it is now `E0604`, which says why: the collection does not release what the
  struct holds. Hold the struct's resource as a `Shared<T>`, or store a class in a
  `Shared<T>`.

- **Writing through a parameter asks for `mut`, whatever its type.** A class, an array or a
  `Shared<T>` passed without `mut` could be written by the callee, and the signature did not
  say so: `fn reset(c : Counter) { c.n = 0; }` compiled and changed the caller's object. A
  field or element write through such a parameter, a call to a `mut self` method on it and
  passing it on to a `mut` parameter are now `E0283`, as they already were for a struct.
  Migration: declare the parameter `mut` (`fn reset(mut c : Counter)`,
  `fn fill(mut xs : i32[])`, `fn worker(mut c : Shared<Counter>)`). The caller writes nothing
  more: `reset(c)` is unchanged. A raw `ptr<T>` parameter is not concerned.

- **`InputStream.readBytes` declares its buffer `mut`.** The contract is
  `readBytes(self, mut buf : i8[], offset, len)`: the stream fills the buffer. A class that
  implements `InputStream` spells the parameter the same way.

### Changed

- **Nested loops over a table compile much faster at `-O2` and `-O3`.** A loop that reads an
  array through a computed index is copied eight times by the optimiser. Every loop of a nest
  around such a read took that factor too, so four nested loops were copied 4096 times and a
  twenty-line function became tens of thousands of instructions. Only the innermost loop is
  copied now. A large voxel game went from about a minute to under 5 s at `-O3`.

- **A sine or cosine of an `f32` in a `@float(fast)` loop is computed four at a time.** A loop
  such as `b[i] = a[i].sin()` was widened by the optimiser and then undone into one call of
  the scalar routine per element. In a function marked `@float(fast)`, at `-O2` and above, the
  loop now holds the vector arithmetic itself. The results are within a few units in the last
  place of the scalar routine, not bit-identical, which is why the annotation is required: a
  function without it computes exactly what it did.

- **Math on an `f32` runs in single precision.** `x.sin()`, `cos`, `tan`, `asin`, `acos`,
  `atan`, `sinh`, `cosh`, `tanh`, `exp`, `ln`, `log2`, `log10`, `pow` and `cbrt` on an `f32`
  used to widen the value to `f64`, call the double-precision routine and narrow the result.
  They now call the single-precision routine directly, which is faster and drops two
  conversions per call. The last bit of a result can differ from what the detour through
  `f64` gave; write `(x as f64).sin() as f32` to keep the old value.

### Fixed

- **A buffer grown inside its own loop reads its new length.** `let mut buf = new i8[64];`
  followed by a loop that replaces it under a guard (`if (…) { … buf = bigger; }`) kept reading
  `buf.length` from the first buffer, freed by the growth, at every optimisation level: the
  program's answer changed from one run to the next. Each block now reloads the slot it reads.

- **A buffer allocated before a loop is no longer overwritten by one the loop body allocates.**
  `let flat = new u16[n];` followed by a loop whose body allocates `new u64[n]` gave the body's
  buffer the same memory as `flat`, at every optimisation level: its zero-fill erased `flat`, and
  both read each other's values. Each iteration now starts allocating where the function stands.

- **Reassigning an enum local releases the payload it replaces.** `s = Slot::Full(new Node(2))`
  over a `Slot::Full(new Node(1))` ran no destructor for `Node(1)`, and the block leaked. The
  same held for `s = Slot::Empty`, a loop that rebinds `s`, a value returned by a function and
  `s = t`. The old payload is released by the variant it carried, and a payload a `match`
  binder moved out is left to the binder. An enum field of a class is still not released
  when replaced.
- **A local store whose value raises no longer frees the old value twice.** `buf = make(9)`
  inside a `try`, with `make` throwing, freed `buf` before calling `make` and again at scope
  exit (`DOUBLE FREE`, exit 127). The old value is now released after the store, so a value
  that raises leaves the local holding it.

- **A buffer grown by a method that reads its own length is no longer copied empty at `-O2`.** `self.data = self.copyBigger()`, where `copyBigger` allocates `self.data.length + 4` slots and copies the old ones across, returned a buffer of the wrong size with zeros in it once the optimiser ran; `-O0` and `-O1` were right. The length of a `T[]` was declared to LLVM as never changing, which let it answer the first read with the zero a fresh allocation starts with. The claim is gone; a counted loop over an array it wrote in its own body may keep a bounds check it used to lose.

- **An `own` parameter stored into a field releases the child it displaces.** `fn swapIn(mut
  t : Pair, own r : Wrap) { t.a = r; }` left the replaced `Wrap` allocated for the life of the
  process; it is now released when the store happens.

- **An `own` `dyn Trait` value launched on a thread is released once.** `Thread::run(work, job)`
  with `own job : Job` left the object allocated when `Job` was a plain trait.

- **A loop over a buffer no longer loses its per-iteration reclaim once auto-vectorised.** A
  reduction such as `total = total + buf[j]` over a buffer declared in the loop body made the
  loop keep every turn's buffer until the function returned.

- **A `return` whose value throws no longer frees a local twice.** In
  `let n = make(); return g() + 1;`, `n` was released before `g()` ran, and released again when
  `g()` threw: a double free, or a `catch` around the `return` reading `n` after it was freed.
  The value is now computed first and `n` released after it, so `n` is freed exactly once on
  either path.

- **A `throw` whose value throws no longer frees a local twice.** In
  `let n = new Node(..); throw mkBoom();`, `n` was released before `mkBoom()` ran, and again
  when `mkBoom()` threw (`shared refcount: strong count underflow`). The same held for
  `throw Fussy(..)` when `Fussy`'s constructor throws, inside a `try` whose `catch` reads a
  local, and inside a `finally`. The thrown value is now computed first, then the locals are
  released, then it is thrown.

- **A `ternary` or `match` choosing between two `Shared<T>` handles no longer releases one of
  them twice.** `let c = flag ? a : b;` took no count of its own, so `c`'s release at scope exit
  freed an object `a` or `b` still held (`shared refcount: strong count underflow`). Each arm now
  hands over a count of its own, so the chosen handle is released once whichever arm ran, in a
  `let`, an assignment, a `return` or a function's last expression.

- **Storing into a `Shared<T>` field releases the handle it replaces.** `self.cur = share new
  Node(..)` in a method kept every previous `Node` alive for the program's lifetime, and so did
  `h.cur = null`. The displaced handle is now released after the new value is computed, so a
  right-hand side that reads the field still sees the old object.

- **A `Shared<T> | null` or `Weak<T> | null` field is released with its object.** A parent's
  `child : Shared<Child> | null`, a linked list's `next` and a tree's `left` / `right` were never
  decremented, so a whole structure built from nullable handles leaked once its root went.

- **A hand-written `drop()` is followed by the release of the fields it does not touch.** As the
  documentation promised, the compiler now runs the user's body first, then releases each owned
  field the body leaves alone, then the base class's `drop()`. Before, a class with a `drop()`
  leaked every buffer, object and handle it owned, and the `drop()` of an owned field never ran. A
  field the body releases or hands away itself is left to the body. Inside a `drop()`, a local
  object and a `drop x;` are now released like anywhere else, and a derived `drop()` runs before
  its base's even when its last statement is a call.

- **The last statement of a `void` function no longer keeps what it reads alive.** `k.table =
  o.table;` or `a = share new Node(2);` as a function's last line was read as the function's
  value, so `o`, or the new handle, was never released.

- **A call whose owned result is discarded releases it.** `make();` for a function returning a
  `Shared<T>` or an object leaked that result at every call.

- **A discarded owned result ending a `try`, `catch`, `finally`, `if`, loop or plain block is
  released too.** `try { l.removeAt(0); } catch …` and `if (c) { make(); }` leaked the removed
  element or the returned handle: only a call ending a function body was released.

- **A `Shared<T>` handle passed to a constructor no longer keeps the local it came from alive.**
  `let n = share new T(); return new Holder(n);` never released `n`'s own count.

- **An object stored into a nullable owned field of a local is no longer freed twice.** With
  `cur : Node | null`, `m.cur = new Node(..)` followed by any other statement placed the `Node`
  in the frame's arena, which the field's release then freed again (heap corruption at exit).

- **An object is released when the `Shared<T>` handle it holds is kept elsewhere.**
  `let o = new Owner(t); let k = new Keeper(o.table);` never released `o` nor anything it
  owned, and neither did `return o.table`, `return new Keeper(o.table)` or passing `o.table` to
  an `async fn`: the handle leaving was read as a pointer into `o`, which kept `o` alive. A
  handle takes a count of its own wherever it lands, so `o` is now released at its own scope
  exit. A program that rebuilt such an object on each use grew by its whole graph every time.

- **A generic function called through a module or crate path is specialised.** `dep::ident(42)`
  for a `pub fn ident<T>(v : T) : T` was refused (`Type mismatch: declared i32, initializer is
  T0`), though the bare `ident(42)` compiled: a path call targeted the generic template instead
  of its per-call instance. A path call now goes through the same lowering as a bare one, so its
  turbofish (`dep::ident<i32>(x)`) and its lambda or literal arguments are read the same way too.

- **A comparison of a widened unsigned value against a negative constant answers correctly.**
  With `x : u8`, `(x as i32) < -1` was true and `(x as i32) >= -128` false: the width-narrowing
  fold read the widening as a sign extension and compared at `u8` against the constant's
  unsigned bit pattern. The fold now reads the extension off the source type, so the
  comparison stays at `i32` whenever narrowing would change its answer.

- **A `HashSet` under a steady add/remove stream keeps its capacity.** A set whose table filled
  with tombstones grew by 4× (or 2×) at every rehash, even when it held only a few live elements,
  so a long-lived churning set grew without bound. Like `HashMap`, it now evicts tombstones at the
  same capacity when the live elements fill at most half of the table.

- **A class or struct that owns a resource is refused as a collection element wherever it is
  declared.** `ArrayList<Node>` with `Node` declared below `main` compiled, while the same
  program with `Node` declared above was refused with `E0604`: the leak the refusal exists to
  stop went through when the declaration came later. Migration: none for a program that already
  compiled with the declaration above its use; a program with the declaration below its use now
  needs the element written as `Shared<T>`, as the refusal already asked.

- **A struct, enum or primitive is accepted into a trait-typed slot by assignment, a field store
  and a call through a trait-typed receiver.** `let a : Show = P { v: 1 }; a = P { v: 2 };`,
  `holder.item = P { v: 2 };` and `sink.take(P { v: 1 })` for a `take(self, s : Show)` contract
  were refused with `E0001` ("Cannot assign P to a slot of type Show", "Argument type mismatch"),
  though the same value was accepted by a `let`, a `return` and a call to a named method. Every
  place a value meets a declared type now boxes it the same way.

- **The language server places a cursor past the end of a line on that line.** A position whose
  column runs past the line's text (an editor sends one after trimming whitespace) was read as
  the first character of the next line, so hover and go-to-definition answered for the wrong
  token. It now clamps to the end of the line it names.

- **A hand-written regrow whose copy loop starts above zero keeps the new slots it skipped.**
  `let old = self.data; let mut i : i64 = 2; self.data = new i64[16];
  while (i < 8) { self.data[i] = old[i]; i = i + 1; } drop old;` was folded into one in-place
  grow, which kept elements `0` and `1` of the old buffer where the loop left them zero. The
  fold now applies only when the counter enters the loop at `0`.

- **A `mut` parameter of a `Shared<T>` that is only mutated through a `mut self` call is
  accepted.** `fn fill(mut g : Shared<Grid>) { g.deposit(1); }` was refused with `E0281` ("never
  mutated; drop the `mut`"), and without the `mut` it is `E0283`, so the signature had no legal
  spelling. The call now counts as the mutation it is.

- **An unused division keeps its trap.** `let q = a / b;` with `q` never read was deleted as dead code,
  and with it the abort on a zero divisor. A division that can still trap is now kept.

- **`x % n` read through `abs` no longer misreads an unsigned value.** The `if (v < 0) { v = 0 - v; }`
  idiom was collapsed to a signed `abs` for an unsigned local too, so a remainder above the signed
  range came back changed. Only signed locals are collapsed.

- **A `return` written before a `drop` no longer leaks the buffer.** `if (early) { return 1; }`
  above `drop a;` left `a` unreleased on the early path; that exit now releases it, and the
  `drop` releases it for the exits after.

- **A struct holding an enum or a nested struct beside an array releases the array.**
  `Tagged { kind: kind, buf: [1, 2] }` built from a variable of an enum type, or from a struct
  of numbers, never released `buf`: the value read into the literal was taken for a borrowed
  buffer. It is now recognised as owning nothing.

- **An array of structs releases what its elements hold.** `[Buf { buf: [1], n: 1 }, …]` and
  `new Buf[n]` left every element's arrays allocated, and a `new Buf[n]` filled from function
  calls (`xs[0] = make(1);`) was refused with an internal compiler error. Each element is now
  released with the array, and a slot written a second time releases what it held.

- **A fixed-size array stored into a `T[]` field is refused instead of crashing the
  compiler.** `let a = [7, 8]; Buf { buf: a }` and `h.buf = a;` ended in an internal error.
  They are now `E0001`, with the fix in the message: `[...a]` copies the elements into a new
  buffer the field owns.

- **An array of structs stays released when it is used.** Passing it to a function that only
  reads it, writing a field of an element (`xs[0].data = [7];`) or overwriting a slot at a
  computed position (`xs[i % n] = make(i);`) no longer leaves what its elements hold
  allocated.

- **A struct built over an array of strings or of objects releases the array.**
  `Names { names: ["ada", "bob"] }` kept its array allocated until the program ended.

- **A function that takes a struct with `own` releases it.** `fn keep(own b : Buf)` left the
  arrays of `b` unreleased when it returned without handing `b` on.

- **A struct built around a call releases what the call returned.**
  `Outer { inner: make() }` never released the arrays inside `inner`.

- **Replacing an array field of a struct releases the array it held.** `b.buf = [8, 9];` kept
  the old array allocated until the program ended, for every struct. It is released at the
  store when no other value names it.

- **A struct built with a string literal releases its other fields.**
  `Named { name: "static", buf: [1, 2] }` never released `buf`: the literal was taken for a
  borrowed buffer, and the whole value lost its release.

- **A read-only `self` can no longer call a `mut self` method through a trait.** The rule
  announced in 0.20.0 was not applied when the call went through a trait-typed value; it is
  now `E0283` there too.

## [0.21.0] - 2026-11-11 — IEEE-754 floats, stricter struct parameters and `drop`, and Windows builds without Visual Studio

### Breaking

- **A `mut` struct parameter is refused where it could only write a copy.** A constructor,
  an `async fn`, an `extern "C"` function, a lambda and the target of a `spawn` work on a copy
  of their arguments, so `constructor(mut p : Point) { p.x = 1; }` compiled and left the
  caller's `Point` unchanged. Declaring such a parameter is now `E0793`, and so is spawning a
  function that declares one. Take the struct by value and return the new one.

- **A read-only struct parameter can no longer be passed to a `mut` parameter.**
  `fn relay(p : Point) { set(p); }` with `fn set(mut p : Point)` let `set` write `relay`'s
  private copy; the caller of `relay` saw nothing. It is now `E0283`, like a direct write
  through `p`. Declare `relay`'s parameter `mut p`.

- **Float `/` and `%` follow IEEE-754.** A float division by zero no longer stops
  the program, and `x / 0.0` is no longer a compile error (**E0019**): `1.0 / 0.0`
  is `+Inf`, `-1.0 / 0.0` is `-Inf`, and `0.0 / 0.0` and `x % 0.0` are `NaN`, for
  `f32`, `f64` and float vectors alike, and in a `const` initialiser. Integer
  division and modulo are unchanged: a zero divisor is still an error, at compile
  time for a literal and at run time otherwise. A program that relied on the abort
  must test the divisor itself (`if (d == 0.0) { ... }`) before dividing. Under
  `@float(fast)` a division whose result is `±Inf` or `NaN` is undefined.

- **A write through a struct parameter is refused (E0283).** `fn shift(p : Point) { p.x = 1; }`
  and `p.bump()` with `bump(mut self)` used to compile and write a private copy, so the caller
  saw nothing. They are now `E0283`, as they already were for `self`. Migration: declare the
  parameter `mut` (`fn shift(mut p : Point)`) to write the caller's value. A class or an array
  parameter is an address and its writes still reach the caller; reassigning a parameter as a
  whole (`n = n + 1`) is unchanged.

- **`return call();` in a `void` function is refused (E0001).** `fn forward() : void { return touch(); }`
  returned the callee's empty value and broke code generation. Migration: call the function on its
  own line, then write a bare `return;`.

- **A `drop` that covers only some paths is refused (E0506).** `if (cond()) { drop a; }` on a
  non-nullable local used to compile and leak on the path that did not drop. Migration: drop on
  every path, leave the release to the scope end, or declare the local `T | null` and assign `null`
  on the path that releases.

- **Reading the variable of a `for … of` after a call that modifies the collection is refused (E0501).**
  `for k of set { set.remove(k); print(k); }` compiled and read freed memory. The variable names an
  element the collection owns, so it is dead after any call that may write the collection (`remove`,
  `set`, `clear`, …), as a value handed to an `own` parameter is. Modifying the collection in the loop
  stays allowed: read what you need from the element first. Only a collection held in a local or a
  parameter is checked.

- **`elementAt` on a slot `nextSlot` did not return no longer reads released memory.** On `ArrayList`,
  `HashSet` and `HashMap` it read an unwritten slot or a removed key. It now aborts with a message;
  use `elementAtChecked` to get an `IndexOutOfBoundsException` instead.

### Added

- **`axle toolchain install`: Windows without Visual Studio.** On a machine that has only
  the Axle installer, `axle toolchain install` downloads the Windows SDK and MSVC runtime
  import libraries from Microsoft (after you accept Microsoft's licence) into a folder of
  your user profile: the libraries a link reads and nothing else, instead of the Build
  Tools. `axle toolchain status` reports where the system libraries of a link come from
  and then links a program to prove it; `axle toolchain path` prints the folder. A folder
  you prepared yourself is named with `AXLE_SYSROOT`, and an incomplete one is refused,
  naming what it lacks.

- **A constant is computed from other constants.** `const PAGE : i32 = 2 * BASE;`,
  `const MASK = (1 << 4) - 1;` and `const BIG : i64 = BASE * 1099511627776;` now compile:
  a file-scope `const` and a class `static` field take literals, operators over
  constants and the names of other constants, declared above or below. A constant is
  typed as a local binding is: `const X : f64 = A / B;` over two `i32` constants
  divides as integers and widens the quotient, the declared type reaches only an
  expression made of literals, two constants meet as two locals would (an `i32` with an
  `i64` at `i64`, never a signed with an unsigned), the value enters its slot by the
  rule a `let` applies, and an `f32` constant holds single precision. `+`, `-` and
  `*` over a result that does not fit are errors, shifts wrap like the instruction
  (`1 << 31` is the sign bit of an `i32`, `>>>` shifts the unsigned image), a constant
  that depends on itself, a function call and a `let mut` are errors (**E0720**), and
  one mistake is reported once.

### Changed

- **A build no longer pays for the code it does not run.** `axle build` and `axle run` now
  decide which functions `main` can reach and analyse only those, instead of every function
  of every crate the project depends on. On a game that depends on an engine crate, the
  build went from about 4.4 s to about 2.7 s and its peak memory from 724 MB to about 580 MB.
  Diagnostics are unchanged: every function is still checked, called or not. `--emit` dumps
  still show every function.

- **Faster builds on programs that use the standard library.** Semantic analysis no
  longer re-derives one whole-program table once per function, and the
  interprocedural non-negativity pass reads the shape of the program once instead
  of once per tour: on a mid-sized project semantic analysis dropped from about
  5.9 s to 2.8 s, and the whole build from about 7.1 s to 4.1 s. Compiled
  programs are unchanged.

### Fixed

- **An object lent to a trait-typed parameter is released by its owner.**
  `fn measure(s : Shape) : i64 { return s.area(); }` called with a local `Circle` left that
  object allocated forever: the call through the trait was read as "some unknown function
  may keep it". The compiler now looks at every type that implements the trait. When none
  keeps the value, the caller still owns it and releases it, or keeps it off the heap
  altogether.

- **A method called through a trait can no longer leave a pointer to a dead frame.** When an
  implementer stores its receiver somewhere longer-lived (`reg.last = self;`), a call
  `s.area(reg)` on a trait-typed local could place the object in the caller's frame, and the
  registry then named memory that was gone once the function returned. The receiver is now
  treated like any other argument: kept when one implementer keeps it.

- **Wrapping a buffer in a standard-library object no longer releases it twice.**
  `let bs = new ByteArrayInputStream(data, 2);` hands `data` to the stream, which releases it.
  The caller released it as well when both went out of scope, and the program aborted. The
  caller now knows what a standard-library constructor or method keeps: `data` belongs to the
  stream after the call, and using it afterwards is refused (`E0501`) as it is for a class of
  your own.

- **A diagnostic prints a nullable type the way you write it.** Messages showed `i64?`,
  a form the language does not accept. They now show `i64 | null`, and `(i64 | null)[]` for
  an array of nullables, so the expected type can be copied out of the message. The editor's
  completion details follow.

- **A literal written into a `T | null` slot takes the slot's payload type.**
  `let n : i64 | null = 7;`, `return 7;` from a function returning `i64 | null` and
  `self.count = 7;` on an `i64 | null` field were refused (`declared i64?, initializer is
  i32`): the literal kept its default width where a plain `i64` slot would have retyped it.
  They compile now. The same literal passed as an argument to an `i64 | null` parameter
  was accepted but stopped the build with an internal LLVM verification error; it is
  passed correctly. A *value* of another width is still refused: the nullable wrap does not
  widen.

- **A Windows machine without the Microsoft libraries is told so.** A build on a machine
  with neither Visual Studio nor a sysroot stopped on the linker's `could not open
  'kernel32.lib'`. It now names the missing libraries, every place searched, and the two
  ways out.

- **A function that hands back one variant's payload no longer leaks the others.**
  `fn pick(s : Slot, n : i64) : Guard { return match s { Slot::A(x) => x, Slot::B(y) => new Guard(n) }; }`
  released nothing when called with a `Slot::B`: the caller had given the enum up, and the
  function ignored the payload it did not return. The function now releases it.

- **A struct can be passed to its own method.** `self.dot(self)` inside a struct method, or
  `let copy : Q = self;`, failed with an LLVM verification error and no source line: the
  receiver's address was passed where the struct value was expected. `self` is now read and
  copied wherever the struct itself is expected.
- **A `Shared<T>` held by an object passed to a thread as a trait is counted atomically.** When
  a thread was launched with an argument typed by a trait (`Thread::run(worker, gate, job)` with
  `job : Job`), a `Shared<T>` held by the class behind the trait kept the non-atomic reference
  count as long as `T` appeared in no type crossing the launch. Both threads then updated the
  count without synchronisation, an update was lost now and then, and the object was freed while
  in use (`shared refcount: strong count underflow`, or a crash). The same held for an argument
  typed by a base class whose subclass held the handle. Such classes now keep the atomic count.
- **A local declared between two nested `try` blocks is released when an exception leaves
  the inner one.** With `try { let buf = new i32[n]; try { fails(); } finally { … } } …`,
  an exception crossing the inner `finally` left `buf` allocated on every such path, whether
  the outer `try` then caught it or it left the function. The buffer is now released once the
  inner `finally` has run.
- **Catching a subclass of what a callee declares no longer corrupts the heap.** With
  `fn fails() : void ! Fault` and `try { fails(); } catch e : Sub { … }` (`Sub` derived from
  `Fault`), an object or array the function declared before the `try` was released when the
  exception entered the handler and again at the end of the function: the program died on return
  (`STATUS_HEAP_CORRUPTION` on Windows). The handler now keeps those values, and they are
  released once, whether the exception is caught there or leaves the function.

- **`return match s { … }` releases the enum it matched.** A function that built an enum and
  returned a value from a `match` over it never released the enum: when an arm moved its
  payload out (`Slot::A(x) => x`) and another returned something else, the payload of the
  variant that did not match was leaked on every call. The enum is now released once the
  returned value is computed, unless that value still points into it.

- **A `spawn` the platform refuses no longer leaks its arguments.** When a task, a
  `Thread::run` or the `run()` of a created thread could not be started (no stack, no thread)
  and raised
  `IllegalStateException`, a `Shared<T>` passed to it kept one reference forever, a value handed
  over to it was never released, and the argument block was lost. A program that catches the
  refusal and retries now gets all of it back each time.

- **A `throw` past a `finally` releases what was declared before the `try`.** In
  `let buf = new i32[n]; try { throw E("x"); } finally { … }`, when no handler of the function
  caught the exception, `buf` was never freed. It is now released once the exception has
  crossed the `finally` and leaves the function, as it already was when the exception came from
  a call.

- **A link the linker gives up on is reported (Windows).** When the linker met an input it
  could not read at all, such as a damaged `.lib` passed with `--link-lib`, `axle build` ended
  with exit code 1 and printed nothing. It now prints the linker's own message.

- **Four help texts lost the hole in the middle of their sentence.** The hint of
  "`drop` cannot release a `T | null`" and three answers of the decision journal (`--emit=decisions`) printed a run of spaces
  where a source line had been continued.

- **An io stream kept in a field is closed when its owner dies.** `FileInputStream`,
  `FileOutputStream`, `BufferedReader`, `BufferedWriter` and `PrintWriter` now release their
  descriptor (writers flush first) when an object holding one is destroyed without `close()`,
  where the descriptor used to stay open until exit. `close()` is unchanged and still idempotent.

- **`axle build` says why it cannot replace its output.** When the executable a previous
  build produced is still running, the build used to stop with exit code 1 and no
  message, after seconds of compiling. It now refuses first, naming the file:
  `cannot write <file>: … (is the previous build still running?)`.

- **A branch that ends in `exit(...)` or `panicMsg(...)` narrows what follows it.**
  `if (x == null) { panicMsg("null"); } return x.value;` was rejected as a read
  through a possibly-null receiver, though the branch never returns; it now
  compiles, as it does with `return`. The same holds for definite assignment and the
  missing-return check. Only a call to `exit` or `panicMsg` itself counts: a function
  of yours that wraps one is an ordinary function to its callers. A null test
  repeated after such a guard is now refused exactly as after a `return` guard
  (the variable is already non-null). `exit` / `panicMsg` is also accepted as an
  arm of a value `match` and as the tail of a value `catch` handler.
- **`1 << 31` over an `i32` is the sign bit, also in a `let`.** The overflow check
  that guards `+`, `-` and `*` was applied to `<<`, which drops the bits that leave
  the width exactly as the instruction does; `let sign : i32 = 1 << 31;` was
  refused with "evaluates to 2147483648". A shift count outside the type's width is
  still refused.
- **`y /= 0` and `y %= 0` over an integer are refused (E0019),** as `y = y / 0` is;
  the compound form compiled and trapped at run time.
- **A value `catch` handler may end in any statement that exits on every path.** An
  `if` / `else` returning on both sides, `while (true)` and a `try` / `finally` that
  exits were rejected as "no value"; only a bare `return` or `throw` was accepted.

## [0.20.0] - 2026-11-09 — `drop`, `share` and `new T[n]` replace `free` and `malloc`, a richer `axle fmt` and `[profile]` in `axle.toml`

### Breaking

- **A `mut` parameter of a struct type is the caller's own value.** `fn bump(mut p :
  Point) { p.x = p.x + 1; }` wrote a private copy, so `bump(a)` left `a` unchanged
  with no diagnostic; the write now reaches the caller, `p = Point { … }` included, and
  so does a `mut` parameter handed on to another one. The argument may be a local, a
  field (`bump(h.pos)`) or an array element (`bump(xs[i])`); a temporary
  (`bump(make())`) has no place to write to and is handed a copy. A function with
  such a parameter can no longer be used as a function value (`E0792`): call it
  directly. A function launched by `spawn`, a constructor, an `async fn` and an
  `extern "C"` function still receive a copy. Migration: a program that relied on
  the callee mutating a private copy takes the parameter without `mut`, or builds a
  copy first.

- **A method declared `self` may no longer call a `mut self` method of a class or
  through a trait.** `fn twice(self) { self.inc(); }` mutated a receiver declared
  read-only and compiled; it is now `E0283`. Migration: declare the caller
  `mut self`. In the standard library `Scanner.nextLine`, `nextI32`, `nextI64`, `nextF64` and `StringBuilder.appendF64`,
  `appendBool` were declared `self` while they advance a cursor or append; they are
  `mut self` now, which changes nothing for a caller.

- **An `own self` method may not return a field of a class that declares a
  `drop()`** (`E0788`). The move withheld the object's teardown so the buffer
  was not freed twice, and the withheld teardown was the one that runs the
  user's `drop()`: a `drop()` closing a file or a socket was skipped with no
  diagnostic. Migration: return a value built for the caller, or hold the field
  as a `Shared<T>`. A class with no `drop()` is unchanged, and an `own self`
  method that moves nothing out still runs the `drop()`.

- **Releasing a value by hand is `drop p;`, no longer `free(p);`.** `drop`
  is a prefix statement like `return` and `throw`: its operand follows it
  bare, and the parenthesised call spelling is refused. It names what the
  statement does — the value's life ends — rather than a C allocator call.
  `free` is no longer a keyword. Migration: replace `free(expr);` with
  `drop expr;`; `axle fmt` writes the new form.

- **`drop` refuses what it cannot release.** An arena reference, a static
  `T[N]` array and a field read out of a `Shared<T>` / `Weak<T>` value are
  rejected at the statement (`E0001`), and a field of a borrowed parameter is
  `E0514` like the parameter itself. Each used to be accepted and corrupted
  memory or failed in codegen. Migration: let the owner release the value, or
  recover it with `unshare` first.

- **`x : own T` and `x : shared T` are not field syntax.** The qualifier parsed,
  was formatted (`shared` kept, `own` erased) and was read by nothing, so a
  `cache : shared Cache` field behaved as an owned one. A field owns what its
  type says; write `Shared<Cache>`. Migration: delete the qualifier, or use
  the wrapper type.

- **`malloc<T>(n)` is gone.** `new T[n]` is the one way to ask for a buffer, and
  it hands back zeroed slots, so reading a slot you never wrote is defined.
  `malloc` is no longer a keyword and the standard library allocates its buffers
  the same way. Migration: replace `malloc<T>(n)` with `new T[n]`; `axle fmt`
  does not rewrite it.

- **The static `Shared` / `Weak` transitions and `new shared` are removed.**
  `Shared::wrap(x)`, `Shared::try_unwrap(s)`, `Shared::downgrade(s)`,
  `Weak::upgrade(w)` and `new shared C(..)` no longer exist: write `share x`,
  `unshare s`, `downgrade s`, `upgrade w` and `share new C(..)`. `shared` is no
  longer a reserved word and may name a variable.

### Added

- **A parenthesised type groups: `(T | null)[]` is an array whose elements may be
  empty.** A lone unnamed element in parentheses is that element; a one-element tuple
  keeps its comma, `(T,)`. `axle fmt` keeps both spellings.
- **`axle check --deep`, and `deep: true` on the MCP `axle_check` tool.** After sema, the
  program is lowered to LLVM IR with no optimisation and the module is verified,
  writing and linking nothing. A program that passes sema and that code generation
  would refuse fails here, with a non-zero exit, instead of at the first build.
  The default `check` and the editor stay sema-only and fast.
- **`share`, `unshare`, `downgrade` and `upgrade` are the `Shared<T>` / `Weak<T>`
  transitions, written as words.** `share x` moves an owned value into a counted
  block, `share new C(..)` allocates that block directly (one allocation, no
  copy), `unshare s` takes sole ownership back (`T | null`, consuming `s` either
  way), `downgrade s` makes a `Weak<T>` and `upgrade w` answers a `Shared<T>` while
  the object lives. They are words only before an operand, so a function called
  `upgrade` or a local called `share` is untouched.
- **`new T[n]` allocates a buffer.** `let a = new i32[4096];` is a heap buffer of
  4096 zeroed slots (`0`, `false`, `null`); the element type is always written,
  and the count may be any integer expression. A buffer grown by the copy-and-
  replace idiom still folds into a single `realloc`, with only the new tail
  cleared.
- **`axle fmt` breaks a member chain one call per line when it overflows.**
  A chain that no longer fits the page now lays out with each call on its
  own line behind its leading `.`, instead of wrapping inside the argument
  lists. Width is the only trigger: a chain that fits stays exactly as
  written. Chains never break inside a `${…}` hole.
- **`// fmt: off` … `// fmt: on` and `// fmt-ignore` directives.** A
  declaration fenced between the markers — a SPIR-V table, a LUT, anything
  whose bytes are load-bearing — is re-emitted byte-for-byte;
  `// fmt-ignore` skips the one construct on the next line. Item
  granularity: a directive inside a function body is an ordinary comment.
- **`use` lines are sorted into layers.** By default `axle fmt` groups each
  contiguous run of `use` declarations stdlib first, then external
  packages, then the project's other crates, then this crate —
  lexicographically within a layer, one blank line between layers. A run
  carrying comments is left untouched. `[fmt] use_sort = "none"` opts out.
- **`axle fmt --diff` and `--json`.** `--diff` prints what would change as
  a coloured line diff and exits non-zero, like `--check`; `--json` prints
  a stable report (`schema_version`, one entry per file with its status)
  for editors and CI. All three reporting modes write nothing.
- **`axle_fmt` MCP tool.** The MCP server exposes the formatter:
  `check` (verdict only), `diff` (a +/- line script), or `full` (the
  formatted text), at the file's owning project's `[fmt]` config. Source
  that does not lex or parse comes back untouched with its diagnostics.
  The one config conversion lives in `axle_fmt` (`config_for_project`), so
  the CLI, the editor and the MCP cannot disagree about what "formatted"
  means.
- **`[profile]` in `axle.toml`.** `[profile.dev]` governs a plain
  `axle build`, `[profile.release]` a `--release` one (new flag on `build`
  and `run`), with `opt-level` per mode — release defaults to `3`, so a
  project that ships fast writes it once instead of remembering `-O 3`. An
  explicit `-O` wins over any profile. A profile also takes `target-cpu` and
  `target-features`, so a project opts into its CPU's instruction sets (AVX2,
  FMA) once instead of passing `--target-cpu` on every build; the flags win.
- **Pinned compiler version.** `[package] axle = "…"` states the versions
  the package builds against (`0.19`, `>=0.19`, `=0.19.0`); every driver
  that compiles — `build`, `run`, `check`, and the MCP server — stops
  before parsing anything and names both the requirement and the running
  version.
- **`new unzeroed T[n]` skips the clearing of a buffer you fill yourself.**
  `new T[n]` hands back zeroed slots; `unsafe { new unzeroed T[n] }` leaves them
  as the allocator returned them, for a buffer the program writes in full before
  it reads. It is only accepted inside an `unsafe { }` block (`E0787`
  otherwise). A buffer of owning elements (`string`, objects with a destructor,
  `Shared<T>`) is zeroed anyway, since releasing it visits every slot. The
  standard library's `ArrayList`, `HashMap` and `HashSet` allocate their
  capacity this way.

### Fixed

- **A `mut` parameter that is only handed on is no longer refused as "never mutated".**
  `fn f(mut c : Counter) { c.bump(); }` (a `mut self` call on the argument) and
  `fn twice(mut p : Point) { shift(p); }` (the argument forwarded to another `mut`
  parameter) were `E0281` though they write the caller's value.

- **A struct field default that names a type resolves it where the struct was
  declared.** A dependency's `mode : Mode = Mode::On` failed in the crate that used the
  struct, or bound to that crate's own `Mode`.
- **`share`, `unshare`, `downgrade` and `upgrade` refuse an operand in the wrong tier**
  (`E0039`): `share` of a `Shared<T>`, `unshare` or `downgrade` of an owned object,
  `upgrade` of a `Shared<T>`. The transition ran on memory that is not shaped for it.
- **A `T[] | null` local or field is released, and `x = null` releases what it held.** The
  buffer was never released at all (a field's was outliving its object), and a class with a
  destructor held in a `T | null` local never ran it. `x = null` on a nullable owner is the
  way to release on one path only; the scope exit then releases whatever is still there and
  does nothing when the variable is empty.
- **`a ?? d` over a nullable tuple, static array or function value builds.** A `T | null` whose
  payload is laid out inline has no bit pattern to spare for `null`, so it carries a present
  flag beside the payload, as a `struct` already did; the rule stopped at the scalars and the
  structs, and `check` accepted four shapes that lowering refused with an internal error. A
  nullable tuple or array that owns a resource (`(string, i32) | null`) is refused (`E0001`)
  like a `struct` that owns one.
- **A local holding a class with a destructor runs the destructor of every object it held.**
  Assigning a new object to such a local left the superseded one, and the last one, without
  their destructors, because a frame slot is torn down once. The objects live outside the
  frame, and each is released at its overwrite, the last at scope exit.
- **Indexing a possibly-null array is refused** (`E0001`), like a field access or a method
  call on the same receiver: `a[i]` on a `T[] | null` loaded through the null the type
  admits, with no check. Narrow first with `if (a != null)`, or coalesce a fallback.
- **`drop x` of a local that was read out of a slot nothing wrote no longer crashes.**
  The local is null at run time although its type says it is not, and the destructor ran
  on it. A hand `drop` of an object now runs under a null guard.
- **`drop a.bufs[i]` through a `Shared<T>` is refused like `drop a.buf`**, and a field
  released by hand and put back by a method is no longer reported as a use after the
  release (`E0506`). `drop xs[i]` of a borrowed array and `drop a` of a local holding a
  field of a borrowed object are refused (`E0514`) as the constant-index and direct forms
  already were.
- **A `new T[n]` whose `n` is changed through a pointer keeps its zero-fill.** The count
  was proved unchanged because no statement named it, and the buffer was left unwritten
  past what the loop covered.
- **`compare` and `sort` order a `u8`-backed enum by its discriminant**, not as a signed
  number: `E::High = 200` was less than `E::Low = 1`.
- **`axle check` applies `[profile.dev]`** (`target-cpu`, `target-features`, `opt-level`)
  as `axle build` does, so a loop asking for the lanes a profile makes available is not
  refused by check and accepted by the build.
- **A statement that begins with an ownership verb parses** (`unshare s;`, `downgrade s;`,
  `upgrade w;`), and a refused `foreign` construct, `do … while` or field qualifier no
  longer drops the statement or member after it.
- **The formatter keeps a `;` after a fenced `use {…}` or struct-literal constant**, keeps
  trailing spaces inside a multi-line string it is told not to touch, does not reorder
  imports inside a `// fmt: off` region, ignores a directive written after code or inside
  a body, and sorts imports that differ only in the symbol. `axle fmt --json` always prints
  its report, and `--diff` shows a line-ending change.
- **A project's `axle = "…"` requirement is read whole** (`>=0.19 || <0.21` and `0.19-beta`
  are errors) and `=0.19` can be satisfied.
- **`axle profile` on Windows leaves a call tree when `--timeout` or Ctrl-C ends the
  run.** The supervisor used to terminate the program, which skipped the dump, and the
  report then claimed it never reached an instrumented function. It now asks the program
  to write its dump through a named event and only terminates it after a grace period.
- **`axle profile` records a call made after a `catch` under the function that caught,
  not under the callee that threw.** Every later call used to hang beneath the thrower,
  with wrong paths and the handling time charged to it.
- **`axle profile --features` profiles the program those features build.** The flag was
  accepted and printed, then ignored.

- **A `HashMap` / `ArrayList` / `HashSet` of `Point | null` (a nullable struct or enum) is
  refused at check** (`E0791`). `get` could not tell a stored null from a missing key,
  and the build stopped with an LLVM verification failure.
- **A static array parameter can be returned, copied, stored into a field, passed to a
  generic function and launched with `spawn`.** `fn f(own x : i32[3]) : i32[3] { return x; }`
  and its siblings passed `axle check` and stopped the build with an LLVM
  verification failure or an internal codegen error.
- **`==` on two function values is refused at check** (`E0761`), with the other
  values that have no equality. It passed `axle check` and stopped the build with
  an internal codegen error.
- **A float as a `HashMap` / `HashSet` key is refused at check** (`E0790`). It passed
  `axle check` and stopped the build with an internal codegen error.
- **An `enum` can be an `ArrayList` element and a `HashSet` / `HashMap` key.** `indexOf`,
  `contains`, `sort`, `add` on a `HashSet<Color>` treated the value as an object
  address and stopped codegen with an internal error that `axle check` did not
  show. Enums now compare by declaration order and hash by their tag.
- **A payload enum returned through an `own` parameter and left unused no longer
  fails the optimised build.** `let b = pass_through(a);` with `b` never read made
  codegen stop with `load: Local(N) not bound` at `-O1` and above; `-O0` was fine.
- **`share` of a `struct` or an `enum` value is refused at check** (`E0789`).
  The program checked cleanly and then failed to build with an internal codegen
  error, which the language server and `axle_check` never showed. Declare the
  type as a `class` to share it; a struct allocated with `new`, and a scalar,
  `string`, class or array operand, are unchanged.
- **A string made of one interpolated value is a copy.** `consume("${i}")`
  handed the callee the stringified temporary itself, and both temporaries were
  released at the end of the statement: a corrupted string after a few turns,
  then an abort (exit 127). A concatenation now always builds a fresh string.
- **Returning a weak view no longer keeps the strong handle alive.**
  `return Shared::downgrade(s)` left `s` unreleased at the function's exit, so the
  block's strong count never reached zero: the object outlived its last owner,
  its destructor never ran, and `Weak::upgrade` kept answering a live handle. The
  weak view counts for itself, so `s` is released like any other local.
- **`"${n}"` renders every primitive `n.toString()` renders.** Interpolation and
  `+` kept their own list of types, so `u8`, `u16`, `u32`, `u64`, `f32` and
  `char` were `E0001` there while `toString()` accepted them. Both now read the
  same table, and a `u64` above `i64::MAX` is no longer at risk of a signed
  rendering.
- **A hand `drop` releases like the scope exit would.** `drop obj` runs the
  object's destructor before returning its block (its owned fields no longer
  leak), and `drop arr` on an array of owning elements releases every slot
  before the buffer. A `drop` of an object that never leaves its frame no
  longer hands `free` a stack or arena address (an abort or a crash at exit).
- **A field released by hand is a dead place.** Reading `h.buf` after
  `drop h.buf` is a compile error (`E0506`), and releasing through an alias of
  an alias of the field (`let a = h.buf; let b = a; drop b;`) clears the field,
  so the destructor no longer frees it a second time. Releasing through an
  alias of a field (`let a = h.buf; drop a;`) ends the field too, and the other
  way round.
- **A slot released by hand is empty.** `drop a[0]` followed by a read or a
  second `drop` of `a[0]` is a compile error (`E0506`); a slot written with a
  variable index is emptied at run time, so dropping it twice is harmless
  instead of a double free. The rest of the array still gets its element
  teardown, where one hand-released slot used to take the whole walk away and
  leak the siblings. A slot of a borrowed array is `E0514`.

### Changed

- **`drop` of a nullable value is refused** (`E0001`): a `T | null` is released by assigning
  `null` to it. `drop` stays for a value that is certainly there, on every path.
- **`axle fmt` fills a long run of numbers** (an array whose entries are all number
  literals) several to a line instead of one per line, whatever the author wrote.

- **`new shared C(..)` is refused where it is written.** The old allocation
  modifier read `shared` as the class name, so the error blamed the class after
  it (`expected (, found C`). The diagnostic now points at `shared` and says what
  to write: `share new C(..)`.

- **A construct from another language is refused at the word that is wrong.**
  `loop { … }`, `switch`, `foreach`, `elif`, `unless`, `function` / `def` / `fun`,
  `for x in xs`, `for (x : xs)`, `fn f() -> T`, `fn f() T`, `and` / `or` / `not`
  and `println!(…)` used to earn an error on the token *after* the word, then a
  cascade over the rest of the function (`expected `}`, found `.``). Each now earns
  one error on the offending word, with the form to write: `while (true)`, `match`,
  `for (item of items)`, `else if`, `fn name() : T`, `&&` / `||` / `!`. A stray `}`
  at file scope says it closes a block that is not open. A function called
  `switch` or a variable called `loop` keeps working.

- **A `new T[n]` the next loop overwrites is not cleared first.** For a buffer of
  plain scalars filled by `for (i of 0..n) { a[i] = … }` right after the
  allocation, the compiler drops the zeroing pass, where it used to do so only
  for a literal-sized `T[N]`; `n` may be a local or a parameter that nothing
  writes in between. Elements that own something keep their zeros, and reading a
  slot you never wrote stays defined everywhere else. Large constant-size
  buffers that must start zeroed take the pages the operating system already
  zeroed instead of writing them a second time.

- **A `struct` member with no marker is open.** An unmarked field or method of a
  `struct` or `enum` was visible in its declaring file only; it is now as visible
  as the type itself, so `Vec2 { x, y }` and `v.x` work wherever `Vec2` does. A
  `class` member stays private to its class. Nothing that compiled stops
  compiling; write `pub(file)` to keep a struct member file-local.

- **`axle fmt` measures the `fits` lookahead the way the classic algorithm
  does.** Only the group under test is probed flat; a breakable group in
  the continuation is scanned as the break it will take. Probing it flat
  made the outer decision read through a list that breaks anyway, and the
  same statement could lay out differently depending on whether that list
  had been broken by width or by the author — the output was not a fixed
  point.

## [0.19.0] - 2026-11-04 — `i64` collection sizes, strict text parsers and total byte conversions

### Added

- **`stringFromBytesRaw(buf, len)` — the total byte bridge.** Copies every byte
  of a raw buffer into an owned `string`, an interior NUL included, replacing
  invalid UTF-8 with U+FFFD. It exists so builders that derive their bytes from
  an Axle string or an ASCII alphabet do not pay a fallibility contract that can
  never fire. `bytesToStringStrict(buf, len)` is its validating twin for
  decoders that produce arbitrary bytes.
- **`ArrayList` / `HashSet` / `HashMap` expose `elementAtChecked(slot)`.** The
  checked read validates the position (the list's element count, a hash
  container's control byte) and raises `IndexOutOfBoundsException`;
  `elementAt` remains the loop protocol's unguarded read.

### Breaking

- **`jsonValidate` declares `! ParseException` and refuses a document nested
  past `MAX_JSON_NESTING_DEPTH` (32) instead of recursing until the process
  stack overflows.** The validator is the gate for untrusted input, and every
  object or array level costs at least two stack frames; a document nested far
  enough ended the process with a SIGSEGV that no `catch` could see. The bound
  is the one the frontend parser puts on untrusted source. The refusal is a
  distinct signal from a malformed document's `false`. Migration: add
  `ParseException` to the enclosing `!` set, or catch it at the call.
- **`stringFromBytes`, `hexDecode`, `base64Decode`, `base64UrlDecode` and
  `Socket.readAsync` now declare `! IllegalArgumentException`; `setEnv` and
  `unsetEnv` declare `! IllegalStateException`.** The raise was always possible
  (an interior NUL in the bytes, an invalid environment handle) but was not part
  of the declaration, so codegen emitted no poll: the armed exception surfaced at
  the next unrelated call. `readAsync` is the remote-input case: a peer's NUL
  made the chunk's validating byte bridge raise a class its `IOException`
  declaration did not name. Migration: add the clause to the enclosing `!` set,
  or catch it at the call.
- **`size()` on every collection and every position on `ArrayList` are `i64`.**
  `size()` (`ArrayList`, `HashSet`, `HashMap`), `get`,
  `getOrDefault`, `getUnchecked`, `set`, `setUnchecked`, `replace`, `removeAt`
  and `indexOf` (return) take or answer `i64`, matching `elementAt` / `nextSlot`
  and the `Collection` / `List` / `Set` / `Map` contracts. The count no longer
  truncates above `i32::MAX`, so a container past that length reports its real
  size instead of wrapping negative. Migration: add `as i32` where an `i32`
  position is required, or widen the local.
- **The text parsers accept only the literals the language spells.**
  `parseBool` takes `true` / `false` (any ASCII case) and refuses `1`, `0`,
  `yes`, `no`; `parseF64` refuses `inf`, `infinity`, `NaN` and an overflowing
  exponent (`1e400`); `parseIso8601` refuses a decimal point with no digit.
  Programs relying on the lenient forms now get `ParseException`.
- **`LocalDateTime.plusDays` and its siblings saturate at the `i64` millisecond
  bounds**, matching `std/time`'s policy instead of wrapping to a date in the
  wrong millennium.
- **A port outside `0..=65535` is refused at `connect()` / `bind()`** with
  `IOException`, instead of wrapping (`-1` reached 65535, `65536` became the
  ephemeral request).
- **`Random.nextRangeI32/I64` draws uniformly by rejection**, replacing the
  modulo bias.
- **`Process.getStdout` / `getStderr` no longer declare or raise
  `IllegalArgumentException`.** An interior NUL is substituted with U+FFFD, like
  invalid UTF-8, and the rest of the child's output stays readable.

### Fixed

- **A widget a trait method builds is released when the next one displaces it.**
  A store into an owned array slot (`self.kid[0] = maker.make()`) released the
  value it overwrote only when the value's origin was proved, and a call through
  a trait-typed receiver had no origin: the body depends on the receiver's
  run-time type. The proof now joins the verdict over every class that
  implements the trait — the call hands the caller a fresh object only when all
  of them return one — so a rebuilt child no longer leaks, and a trait with an
  implementer that returns storage it still owns keeps its store from releasing.
- **A binding filled after its declaration releases what it was given.** A
  `let mut rows : Row[];` assigned inside a `try` (or the block an array
  literal lowers to) declared no value, so the element proof had nothing to read
  and the array's objects were never freed — one leaked snapshot per refresh in
  a program that rebuilds a list. The proof now reads the store that fills the
  binding, and frees the objects on every exit.
- **Growing an owned array field releases the old buffer only.** A field store
  that replaces an owned array freed the displaced buffer *and* walked its
  slots. When the grow loop had moved every element into the new buffer
  (`bigger[i] = old[i]`), that walk released strings or objects the new buffer
  still held, and the next read crashed. The reclaim now keeps the per-slot
  walk only for a field whose slots the program never reads; otherwise it frees
  the buffer and leaves the elements to the buffer that owns them.
- **A `catch` is entered only from sites that can actually raise.** The
  ownership flow treated every call as a raising site, so a value consumed by a
  call in a `try` and read again by the `catch` was reported as a conditional
  consume even when the callee declares no `!` set and cannot throw. The
  handler's entry now reads the callee's declared effects. `own` is unchanged:
  consuming a value and then reaching a site that *can* raise is still refused.
- **A string copied into a trivially finalized local struct is freed.** Storing
  a `string` into a local `struct` value (`let row = Line { src: text }`) made
  every caller retain the text, because the string analysis refused any value
  entering an aggregate while the retention scan already knew that struct dies
  with the frame. Both now read one escape fact, and the text is freed at scope
  exit.
- **Overload selection compares nullability.** An argument of type `C | null`
  used to score as an exact match against a `C` parameter, because the class-id
  comparison peels the nullable layer; the two overloads tied and declaration
  order picked one. The nullable overload now wins the exact tier, and a value
  that may be null is never a candidate for a non-nullable parameter.
- **One uncovered exception is one diagnostic.** `throw make()` where `make`
  declares the thrown class emitted E0005 twice, at the throw and at the call.
  The call's diagnostic is kept, once.
- **`@upsert` fusion declines a container whose emitted roles throw.** The
  three synthesised calls carry an empty effect, so a `probe` / `slot_read` /
  `slot_write` declaring `! Foo` turned a program that compiled into E0005 after
  the fusion. Such a container now keeps its two probes.

- **A `match` payload binder can be handed to a new owner.** `match s {
  Slot::Full(g) => eat(g) }` where `eat` takes `g` by ownership (or `free(g)`,
  `return g`, `throw g`, `spawn`, `Shared::wrap`) is now a partial move of the
  scrutinee: the enum's union slot is cleared for that arm and the binder — not
  the scrutinee's scope-exit teardown — releases the payload, so the value is
  freed exactly once. This can reject nothing it accepted; it accepts a shape
  E0502 used to refuse. A binder whose scrutinee the body did not construct
  itself, and a root or struct-pattern binder, keep the old refusal.
- **An enum whose payload a `match` binder moved out is not readable
  afterwards (E0501).** The slot behind its tag is cleared, so a second `match`
  would bind null and a pass by value would copy it — the first shape called a
  destructor on null. The read is now refused. A `match` arm that *yields* its
  binder (`match s { Slot::Full(x) => x }`) is handled too: over a local the
  enum constructed in the body, and over a parameter, the payload goes to the
  caller, which releases the returned value exactly once.
- **A loop's condition and a `catch` handler now see the ownership state the
  code before them left.** A binding consumed or freed inside a loop body was
  read as live by the next turn's condition, and a handler that read a binding
  its `try` had already handed on or freed was accepted — both read released
  storage. A loop is now checked over its whole cycle (test, body, and the
  `for` update where the language puts it), and a handler starts from the join
  of the states at the points its `try` can raise. This can reject a program
  that compiled before.
- **A `string` holding an interior NUL prints whole through `print` /
  `println`.** The `%s` slot decoded its argument as a C string, so output
  stopped at the first NUL byte — a truncation that became reachable once
  `stringFromBytesRaw` preserved such bytes. The slot now reads the string's
  own length header. `Console::print` / `println` still hand the payload to
  libc `fputs` / `puts`, which stop at the NUL.
- **A value read while lowering a call's arguments is no longer served stale
  after the call.** `o.bump(o.counter)` followed by `o.counter` read the
  pre-call value: the load cache was flushed before the arguments were lowered,
  so the argument's load was recorded after the flush and survived the callee.
- **An element write into an inline array invalidates the cached value of what
  holds it.** `a[0] = 9; let c = a;` copied the pre-store array; the same hole
  existed for a field of a struct held inline (`obj.mem[0] = 9`).
- **An inclusive range ending at the counter type's maximum no longer emits
  `nsw`/`nuw` on its induction step.** The step that left the type's domain was
  poison, and the header comparison was then a tautology. Such a loop now
  carries no wrap flags and exits when its step wraps, so `for i of lo..=INT_MAX`
  terminates. A range over an unsigned counter no longer carries `nsw` either.
- **A vectorised reduction whose accumulator is also its loop bound is refused.**
  `for i of 0..n { n = n + a[i] }` returned a different value at `-O1`/`-O3`
  than at `-O0`: the fold wrote the accumulator before the residual re-read the
  bound. It now stays scalar at every level.
- **Consuming a `match` payload binder the compiler cannot move is refused
  (E0502).** A root or struct-pattern binder, and a binder whose scrutinee the
  body did not construct itself, is a projection of storage the scrutinee still
  releases at scope exit; handing it to an `own` parameter, `free`, `return`,
  `throw`, `Shared::wrap` or `spawn` gave one value two releasers and corrupted
  the heap. The other payload binders are moved out instead (see above).
- **A `#[axle_native]` shim that can raise must declare it.** The stdlib build
  now derives which shims reach the runtime's raise door and fails the build
  when the `.axle` declaration carries no `!` clause — the hole behind the
  stale-exception bug above. It found `setEnv`/`unsetEnv` in the same pass.
- **Array slots of a class with no destructor are released.** A `P[]` built
  with `malloc<P>` or a literal freed the buffer and leaked every `new P(…)` in
  it; the slot walk now frees a heap class whether or not it declares `drop()`.
  A displaced `Shared<U>[]` slot is decremented, a reassigned `dyn Trait` local
  releases the value it replaces, and a `match` arm that yields its binder
  after `return` hands the payload to the caller exactly once.
- **Four rewrites no longer change a program's result.** An outlined branch
  that writes an outer local it never reads stays in place; loop fission
  declines when a sibling writes the range bound or the fill value; the upsert
  fusion declines when its update value rebinds the key or the container; a
  bulk copy that starts above index 0 (`dst[2..8] = src[2..8]`) is no longer
  folded into a `realloc`, which would have kept the wrong prefix.
- **`defer` over an `async fn` no longer breaks the build.** The deferred call
  is replayed on the exception path, where it stayed a plain call to the
  coroutine's resume function and failed LLVM verification; it now creates the
  coroutine like any other call.
- **An `async` method implementing a trait method is refused (E0029).** A trait
  contract is synchronous, so a call through the trait expected a plain value
  from a body that returns a coroutine frame. Declare the method synchronous.
- **A write into an inlined child of a parent invalidates the parent's cached
  value.** `p.a = new Wrap(); let d = p;` read the pre-write parent. The same
  invalidation now runs for the in-place construction as for any field store.
- **An or-pattern tests each branch in its own block**, so a later branch's
  payload read no longer runs after an earlier branch matched.
- **A may-throw call is no longer marked `tail`.** The post-call unwind arm
  rereads the caller's frame, which a tail call promises is gone.
- **`Nullable<T> as ptr` is refused for a value-laid-out `T`** rather than
  reaching codegen as an internal type mismatch.
- **An unconsumed `printf` directive prints literally** instead of disappearing
  (`print("%d %d", 1)` → `1 %d`).
- **A Windows child killed by a fault answers `-1`**, as a unix signal death
  does, rather than a large negative platform code.
- **TLS `read` / `write` answer `-1` for a null buffer or a non-positive
  length**, not `0`, which a caller reads as end of stream / nothing written.

### Changed

- A plain x86-64 build no longer enables `+fast-shld-rotate`, so a rotation
  lowers to `rol` instead of the two-register `shld` (measured +18% on MD5).
- A pointer return states `align(n)` beside `dereferenceable(n)`, the pointee's
  ABI alignment.
- **Socket and TLS reads and writes share one 64 KiB transfer bound.** A write
  of a larger buffer (`writeBytes`, `writeString`) is split into bound-sized
  native calls instead of being refused past `i32::MAX`; a read of a wider
  window is served a transfer's worth and the caller reads on.

## [0.18.3] - 2026-10-29 — Trait impl blocks that serve any number of methods

### Added

- **A trait's impl blocks serve any number of methods, and equip `string`,
  `struct` and `enum` as well as primitives.** A type equipped by a block
  satisfies a `<T : Trait>` bound and its methods are callable through the type
  parameter, whatever the type's shape. An arm may call another arm of the same
  block, or itself. A method written with an `unsupported`
  body satisfies the bound but is not callable, and a call to it, direct or
  through the bound, is **E0015**. Eight diagnostics (**E0779**–**E0786**)
  name the mistakes a block can make: a wrong header, a generic trait, an
  unknown, missing or duplicated arm, a target equipped twice, a target that is
  not a concrete value, and two traits supplying one method.

### Breaking

- **`impl Self { Type => body }` is replaced by
  `impl Type : Trait { method => body }`.** A trait's home implementation is
  now one block per equipped type, and each arm names the contract method it
  answers. The old table named no method, so it could only serve a trait with
  exactly one method (**E0771**, retired); a trait may now declare any number
  of methods, and every arm is checked against the contract. Migration:
  `impl Self { i32 => self * 2 }` becomes
  `impl i32 : Doubler { double => self * 2, }`; an alternation
  `i8 | i16 => body` becomes one block per type; a bare-name delegation
  `i32 => someFn` becomes an ordinary call `double => someFn(self)`; `_`
  branches have no replacement form. A block names a primitive, `string`,
  `struct` or `enum` — a class keeps its own `: Trait` clause — and a generic
  trait is refused for now (**E0780**). The retired spelling is a parse error
  that names the new one.

### Changed

- **A double free reported by an `--alloc-stats` build now says which block it was.** The
  message adds the block's size, and in an `axle profile` build the `fn_id` call paths that
  allocated it, released it first and released it again, so the owner is named instead of
  an address.

### Fixed

- **A trait default method called above its implementing class is typed by the
  contract.** A function declared before the class that calls an omitted
  defaulted method read the reserved graft's placeholder, whose return type is
  `void`, because the graft body is lowered at the class. The graft row now
  carries the trait the reservation could name, and the call takes the
  contract's signature, arity and return type; a struct's graft receives the
  receiver by address. A generic trait, or a row whose trait the reservation
  could not name, keeps the function fallback.

- **Two `T[]` fields holding the same object no longer destroy it twice.**
  `self.b[0] = self.a[0]` between two fields of one class ran the element's
  `drop()` and freed it once per field (a `DOUBLE FREE` under `--alloc-stats`,
  heap corruption otherwise), with no `unsafe` in the program. A field that some
  store fills with something other than a fresh object, a `null` or a moved-in
  parameter now frees its buffer and leaves its objects to the field that owns
  them.

- **A generic list's `toArray()` no longer leaks the objects it copies, and returning
  it no longer leaks the list.** A `List<T : Copy>` fills its array through a trait call
  (`rows[i].copy()`); inside the generic body that call kept its run-time dispatch, so
  the caller could not tell the array's objects were its own and abandoned them, and
  `return found.toArray()` kept the list alive. When the type argument is a class and
  every class below it runs the same body, the call is now static, and the destructors
  of the copies run. A function that returns a call producing a fresh array of class
  objects now frees the operands it was handed, whether or not the element class has a
  destructor (`return parse(table, n)` frees `table`).

## [0.18.2] - 2026-10-25 — Release fixes for returned arrays, trait values and branch-filled locals

### Changed

- **A `dyn Trait` call and release are emitted once per trait, not once per
  site.** Each `dyn` method call used to expand into a `switch` over every
  implementer, and every `dyn` release repeated the same switch in each
  destructor: on a real GUI program whose widget trait has around a hundred
  implementers, most of the module was dispatch arms. Both now live in a shared
  function — one per `(trait, method)`, one per trait — and call sites call it.
  On that program the emitted IR drops by 61% and the build by 30%, with the
  same allocation balance. A trait **application** (`Source<i32>`) and a
  generic trait used bare keep the inline switch, since their arms are
  instantiation specific.

### Fixed

- **A buffer stored into a value-less local on a branch is released.**
  `let mut a : T[]; if (c) { a = make(); }` left the allocation to nobody: the
  declaration carried no initialiser for the provenance question, so no
  scope-exit release was registered. The declaration now starts at null and the
  store files the release — the path that never stored frees nothing, the one
  that did frees its buffer.
- **A `T[]` a call hands back releases its elements.** The caller freed the
  buffer and abandoned every object in it when the callee filled the slots: the
  per-slot proof accepted only a buffer the caller allocated itself. A callee
  whose every return is a fresh array whose live slots nobody else owns now
  hands the caller a buffer its walk may release.
- **`return f(buf, …)` no longer keeps `buf` alive.** An exit held every operand
  of a call whose result might name one, so a buffer passed to a parse function
  was never released. A result proven to be a fresh array whose slots the callee
  owns names no operand, so the exit releases them.
- **A `dyn Trait` value that owns an object is released.** A trait-typed local,
  a returned value and an `own` parameter used to drop the object on the floor:
  a `let c : Cell = m.make();` loop allocated the class and its fields with no
  free. The release now dispatches on the object's runtime `__type_id`, runs the
  concrete class's destructor, then frees it — the same tags the trait's method
  calls use. An element of a local `dyn Trait[]` proven single-owner is released
  the same way, and a `dyn Trait[]` field's elements are walked by the class's
  synthesized destructor. A trait **application** (`Source<i32>`) the callee
  returns is a single owner too, so its caller frees it instead of leaking it.
  A bare trait-typed **field** is still refused (E0709).
- **Overwriting an element of an owned-object array releases the object it
  displaces.** A local or field buffer proven single-owner now runs the
  element's destructor before the store; the old value used to leak on every
  `arr[i] = v`.
- **A copied task handle is no longer abandoned without a cancel.** `let h = g;`
  settled both names, so the task behind the copy was never cancelled; a read of
  any alias now settles the same owner.
- **A message view that outlives its `catch` block is copied.** A view bound to a
  `string | null` local or read through `e?.message` survived the handler and read
  the freed message; both are now detached where they leave it.
- **A task cancelled or finished mid-activation releases the loader's activation
  frames (Windows).** Neither path reached a `DeactivateActCtx`, so the frames and
  the blocks the loader cached on the task's stack stayed allocated; the stack
  now hands them to `RtlFreeActivationContextStack` on both paths.
- **A `class`, `struct`, `enum`, `trait` or `type` declared inside a function body
  is refused with E0705.** It used to pass `axle check` and vanish. A `let` or `use`
  in a position that takes one statement is refused the same way.
- **`for ([a, b] of range|array)` is refused with E0754, and `for … of` over a range
  held in a variable with E0517.** Both passed `axle check` and failed in the build
  with an internal error that carried no position.
- **Boxing distinct unsigned integers behind one trait no longer risks colliding
  class and shim names.**
- **A reassigned local that was also stored into a tuple, an array literal or a
  concatenation slot is no longer reclaimed under the aggregate that holds it.**
- **`/=` and `%=` on an unsigned variable divide as unsigned.** `let mut x : u32 =
  4000000000; x /= 2;` read the value as negative and produced a wrong quotient;
  the plain `x / 2` was already right. Compound division and remainder now follow
  the variable's own signedness.
- **A `dst[i] = src[i]` copy loop onto its own buffer still traps outside its
  bounds.** The early exit for a copy that resolves to one buffer ran before the
  bounds check, so an out-of-range span silently did nothing.
- **`spawn new C()` no longer leaks the object when the constructor throws.** The
  object was allocated, the constructor raised, and the task's `await` dropped a
  handle that nothing could free. The raised edge now releases the object.
- **A range pattern over an unsigned value compares it as unsigned.** `match b`
  on a `u8` holding 200 with an arm `100..=255` fell through to the wildcard,
  because the bounds were ordered as signed bytes; the same held for a `u32`
  range whose bounds straddle 2^31. Range patterns now use the scrutinee's own
  signedness.
- **A bulk array copy, fill or move widens an unsigned range bound as unsigned.**
  A `u32` or `u64` bound above 2^31 was sign-extended, so the byte offset it
  produced came out negative; each bound now widens by its own signedness.
- **A signed and an unsigned `/` `%` over the same bits no longer share one
  result.** In one basic block, `a / b` on `i32` followed by
  `(a as u32) / (b as u32)` reused the signed quotient for the unsigned one
  (`-4 / 2` answered `4294967294` instead of `2147483646`). The block's
  arithmetic reuse now covers only the wrapping `+` `-` `*`, whose result does
  not depend on signedness.
- **The generated standard-library reference describes every public method.** A
  `/** … */` comment written before `pub fn` inside a class was dropped, so the
  reference listed a method's signature with an empty description; about three
  hundred methods across the collections and text classes now carry theirs.

## [0.18.1] - 2026-10-21 — Cheaper buffer growth and frees, and leaks closed in exceptions and threads

### Changed

- **A `malloc<T>(k)` buffer that only its own function uses now lives in the
  frame instead of the heap.** When `k` is a literal, `T` is a plain scalar
  (`bool`, `char`, an integer or a float), the buffer plus its 16-byte
  `[capacity | length]` header fits in 32 KiB, and the local holding it is never
  re-assigned and only indexed (`buf[i]`) or measured (`buf.length`), the
  compiler reserves a slot in the function's frame. No `malloc` runs and
  nothing is freed. A 16-slot `i64` buffer filled and summed one million times
  went from about 25 ms to about 7 ms (process start included). The buffer is
  uninitialised, exactly as `malloc` leaves it, and a declaration inside a loop
  reuses one slot.

  What keeps the heap, as before: passing the buffer to a function, returning
  it, storing it in a field or an array, capturing it in a lambda, handing it to
  `spawn`, taking an element's address (`&buf[i]`), taking a slice (`buf[a..b]`),
  freeing it by hand with `free(buf)`, re-assigning the local, and any element
  that is not a plain scalar. `async` functions and the bodies carried inside
  generic standard-library classes are left on the heap.

  One consequence to know about: the slot is stack space, up to 32 KiB per
  buffer. A recursive function that holds such a buffer uses that much stack per
  level, where the heap block used none.

- **`ArrayList` growth is folded into its caller again.** Declaring the growth
  helper cold and out of line made a list that stays in one function live in
  memory, so every `add` reloaded the capacity and stored the length; folding it
  in lets the list live in registers and the growth is one `realloc` on the rare
  path. `arraylist_intensive` runs about 7 % faster than with the out-of-line
  helper. `HashMap` growth keeps its out-of-line helper, which measured no
  difference.

- **`StringBuilder` growth copies the live prefix with one `memcpy`.** The
  copy was an element loop that the vectoriser could only guard with a runtime
  overlap check; it is now a counted loop over a fresh buffer, which the
  compiler recognises and lowers to a single bulk copy.

- **On Linux, freeing an array no longer takes a global lock for a block that
  cannot be a huge mapping, and a huge buffer that grows moves its pages.**
  Every array release looked the pointer up in a registry of huge-page mappings
  behind one mutex; a pointer that is not 2 MiB-aligned cannot be in it, so the
  lookup now answers without locking. A buffer of 2 MiB or more that doubles
  used to be copied byte by byte into a new mapping; it is now re-homed with
  `mremap`, which moves the page tables and keeps the huge pages, and falls back
  to the copy if the kernel refuses.

### Fixed

- **A derived constructor that omits `super(...)` runs the base's zero-argument
  constructor.** The object is allocated zeroed and the base constructor sets
  the inherited fields, but a derived constructor that never wrote `super()`
  completed without running it: the defaults the base establishes (`enabled =
  true` in a widget base, say) read as `0` / `false`, with no diagnostic. The
  call is now implied when the nearest ancestor that declares constructors has a
  zero-argument one; a base with only parameterised constructors is still
  E0777. A base whose zero-argument constructor throws now needs the derived
  constructor to declare it, as a written `super()` would.

- **A trait written with its type arguments is a type, and a call through it
  types its result from them.** `fn drain(s : Source<i32>) : i32 { return
  s.pull(); }` was refused — `Source<i32>` resolved to the trait alone, so the
  contract's `T` had nothing to bind it and the return read as an unbound type
  parameter. A parameter or a return of that form now carries the arguments, so
  `pull()` is an `i32` here and a `string` for `Source<string>`, and an
  argument written `v : T` takes the bound type. Two applications of one trait
  are the same type only when they agree on their arguments: passing a
  `Source<string>` where a `Source<i32>` is expected is now an error rather
  than a silent retyping.
- **An exception that is never thrown no longer leaks its message.** The
  message slot was classified as borrowed because the constructor only forwards
  a parameter, while the copy is decided at the `new` site; the object's
  synthesised destructor released neither. It now frees the message it holds,
  the same single release the caught path already made.
- **A `Thread` entry returning a `string` no longer leaks it.** `join()` hands
  nothing back, so the worker is the last holder and releases the value — but a
  string was not recognised as one the entry hands its caller: a minted concat,
  or an `own : string` parameter handed straight back, was released by nobody,
  one buffer per joined thread.
- **A class, struct or enum can inherit a default method of a trait declared in
  a dependency crate.** The default was applied only to implementers in the
  crate that declared the trait, so a class of the dependent crate that omitted
  it had no entry in its dispatch row and a call through the trait aborted with
  "receiver __type_id matched no implementor". The default is now applied
  across the crate boundary when its body names only literals, `self`, its own
  parameters and members reached through them; any other body, and a generic
  trait, is refused with E0026 at the implementer. An implementer left with no
  body for a method is a compile error instead of a failure when the call runs.
- **A crate can name a generic instantiation its dependency already made, nested.**
  With `Model<i32>` instantiated in a library, `Shared<Model<i32>>`,
  `Model<i32>[]` and `Model<i32>?` in the crate that depends on it were refused
  with E0014 "Undefined type".
- **A `finally` runs when a `try` nested in a `catch` body rethrows past it.**
  The `finally` of a construct abandoned by that rethrow was skipped. Locals
  declared before the outermost `try` are now released after every `finally`
  when the exception leaves the function, so a `finally` can still read them.
- **A local declared before a `try` is released when the exception leaves the
  function.** When no clause of the `try` accepted the class a call raised, the
  local was released nowhere and leaked; the release now runs on the way out,
  after the `finally` bodies the exception crosses.
- **A callee that parks a fresh buffer in a field and returns it no longer hands
  its caller a second release of the same block.** A local declared from an
  allocation was taken as the caller's alone however else the body used it.
- **A string or `Shared<T>` store in the braced arm of a `match` used as a
  statement releases the value it replaces again.** The arm was walked as a
  value position, where the store stayed in the arm's tail and its superseded
  buffer leaked on every turn of a loop.
- **A generic class naming a trait on its own type parameter is held to the
  parameter the clause bound.** `class Pair<K, V> : Iterator<V>` with
  `next() : K` was accepted because both parameters sat at index `0` in two
  different scopes; it is now E0029. A clause with the wrong number of type
  arguments is reported as that alone, without a second error on the method's
  signature.
- **A class with several constructors no longer frees an argument its constructor kept.**
  Ownership of a `new Class(..)` argument was read per class, so it answered
  with whichever constructor was declared last; a site running a constructor
  that parks its buffer in a field was told the caller still owned it, and both
  sides released it. The verdict now follows the constructor the site resolved.
- **The generated standard-library reference describes every public method.** A
  `/** … */` comment written before `pub fn` inside a class was dropped, so the
  reference listed a method's signature with an empty description; about three
  hundred methods across the collections and text classes now carry theirs.
- **A `?` in a `for … of` header is now refused by name.** The operator is the
  absence family's glyph, not a failure marker, and the parser says so — but the
  header is parsed speculatively before the loop's shape is known, and a refusal
  raised there was discarded in favour of the classic-`for` branch's
  "expected `;`", which blamed a token nobody wrote. The same loss affected the
  other speculative shapes (a `(…)`-lambda, a turbofish, a generic path, an
  annotation argument).

## [0.18.0] - 2026-10-18 — `--emit=decisions`, constructor overloading, methods on `f32`, `char` and unsigned integers, and an `x86-64-v2` default

### Added

- **`axle build --emit=decisions`.** Writes the decision journal — what each
  instrumented sema pass concluded and *refused*, site by site, with the
  premise that was missing on every refusal and what would supply it. It is the
  read-only answer to "why did this optimisation not apply here" that the MCP
  tools already had but the CLI had no surface for: `--emit=hir` prints the
  stamps a pass *did* write, and a default stamp is indistinguishable from a
  pass that never looked.
- **`axle bench --target-cpu CPU`.** Builds every Axle variant for the given CPU
  (`native` for the build machine), as `axle build --target-cpu` does. C++ and
  Rust comparisons are always built for the host, so a comparison run with the
  default baseline measured the instruction set as much as the compiler.
- **Constructor overloading.** A class may declare several `constructor`s, and
  both `new C(args)` and `super(args)` select one by **arity, then by argument
  type**. An argument the compiler would widen reaches every candidate that
  accepts the wider type, so `new C(n)` with an `n : i32` against an `(i32)` and
  an `(i64)` is **E0774** — refused rather than run by declaration order, which
  would call a constructor the source never named. A class that declares no
  constructor of its own still reaches its ancestor's, and `super(…)` resolves
  against the base's own set rather than only its first. This retires the
  workaround of exposing a second construction path as a `static fn`.
- **`f32`, `char` and the unsigned integer widths have methods.** The receiver
  gate admitted `string`, `i32`, `i64`, `f64` and `bool` only, so `n.abs()`
  worked on `i32` and not on `u32`, `x.sqrt()` on `f64` and not on `f32`, and
  `c.toI32()` did not exist — `Float` and `Char` were the facades existing to
  fill exactly that hole. `f32` now carries the whole `f64` numeric surface, the
  unsigned widths `min` / `max` / `toHex` / `toBin` / `toString`, and `char` its
  conversions and classification. Deliberately absent: `abs` on an unsigned
  width and `sqrt` on a `char`, which have no meaning to give a value. `Float`
  and `Char` stay, for the producers (`Float::parse`, `Char::fromI32`) that have
  no receiver to dispatch on.

### Breaking

- **One C symbol, one binding per crate (`E0778`).** Two top-level
  `@link(symbol = "strlen")` declarations with different signatures compiled
  through sema and died in the linker, which met the second symbol under a
  suffixed name and reported a symbol rather than a line. The second binding of
  an uncatalogued symbol is now refused at its own declaration, whatever its
  signature, with the first one labelled beside it. A catalogued symbol stays
  the runtime catalogue's business (`E0764`), and the standard library keeps its
  overloads, which share one mangled stem by design.
- **The `volatile` field modifier is gone.** It was lexed and parsed and then
  dropped on the floor: sema wrote `is_volatile: false` at every construction
  site and nothing but the formatter ever read the flag, so a word promising an
  effect on memory had none. `volatile` is an ordinary identifier now, as
  `native` is since it was retired, and a source that still writes the modifier
  is a parse error rather than a silent no-op. There is no replacement: the
  atomics and `Shared<T>` are what order memory here.
- **A derived constructor that never reaches a `super(...)` is now E0777, when
  `super(…)` has no zero-argument constructor to name** — none on the nearest
  ancestor that declares constructors, which is the set it resolves against. The
  object is allocated zeroed and the inherited fields are written by the base's
  constructor, so a path that completes without running one left them at `0` /
  `null` — silently, and every later read of an inherited field read that zero.
  The rule is proved per constructor over the same forward dataflow as E0740,
  and a constructor that stores the inherited fields itself counts as reaching
  them. An ancestor with a zero-argument constructor — or with none at all —
  needs no call and is unaffected.
- **`print` / `println` of a `struct`, an `enum`, a tuple or a fixed-size
  `T[N]` is now E0775.** Those types have no rendering: the typed
  `axle_printf_*` family knows the scalar and pointer shapes, so the call
  reached codegen and stopped there with an internal error naming a `HirType`.
  Sema now refuses it, naming the argument. A class instance still prints as its
  address.
- **A struct pattern with fields against a value-type `struct` is now E0776.**
  The pattern reads each field through the scrutinee's address and a `struct`
  value has none; sema admitted it and codegen stopped with an internal error.
  A `class` / `exception` scrutinee — including one behind `T | null` — is
  unaffected, and so is an empty pattern (`Vec2 {}`), which reads nothing.
- **`println(bool)` prints `true` / `false`.** It printed `1` / `0` while
  `bool.toString()` printed the words, so the shorter spelling of one value was
  the wrong one. `print`, `println` and their `eprint` twins now render the same
  two literals.
- **A postfix `?` no longer propagates a failure.** It never did any work: the
  enclosing `!` error set is the contract, and a call whose failure that set
  lists rides the post-call unwind path whether or not the site is marked.
  A trailing `?` is now a parse error with a message that names it, rather than
  being silently accepted. Migration: delete it — `let raw = read(p)?;` becomes
  `let raw = read(p);`. The glyph belongs to the absence family alone
  (`?.` reads a member of a receiver that is present, `??` supplies a value
  where one is absent, `??=` assigns one); `? … :` stays the conditional.

### Changed

- **`fma` on a vector compiles to the fused instruction when the target has one.**
  `f32x4`, `f32x8`, `f64x2` and `f64x4` `fma` always went through a runtime-dispatched
  kernel, even for `--target-cpu native`, `x86-64-v3` or an AArch64 target that
  executes the instruction directly; each call spilled its three operands, made an
  indirect call and reloaded the answer. Those targets now emit `llvm.fma` in line:
  a loop of 200 million `f64x4.fma` runs in 148 ms with `--target-cpu x86-64-v3`
  where the dispatched kernel took 1 060 ms. The default x86-64 target is unchanged,
  and every build rounds once, as before.

- **A short counting loop is no longer vectorised at `-O3`.** A `while (i <= n)` whose
  limit the compiler proves small from its callers — a parameter every call fills with
  `x % 10`, so the loop runs at most eight times — used to be wrapped by LLVM in a
  minimum-trip-count check, a vector body, a reduction and a scalar epilogue, which
  cost more than the iterations. It now stays scalar: `euler34_digit_factorials` runs
  in 129 ms at `-O3`, where it took 262 ms and was slower than at `-O1`. Loops the
  compiler cannot bound this way, and loops you annotated with `@vectorize`, are
  unchanged.

- **A class method's bounded result now reaches its caller.** The return interval the
  compiler proves for a function was read only for a free function, so a method
  such as `RingView.wrap` — `v - (v / 17) * 17`, plus 17 when negative, always in
  `[0, 16]` — left the ring index `wrap(z) * 17 + wrap(x)` unbounded and kept its
  `axle_panic_oob` trap. The interval is now read for a method call too, and a
  function that proves its result for any argument no longer asks the caller to
  prove the argument is non-negative first.
- **`-O3` vectorises more loops.** The level re-runs LLVM's loop vectoriser after
  its pipeline, so loops whose unit stride only becomes provable late (pixel
  runs of a rectangle fill through a 64-bit index, for instance) now get a
  vector body. Costs a few percent of pipeline time; `-O1` and `-O2` are
  unchanged.

- **The default x86-64 target is now `x86-64-v2`.** A build that names no CPU
  tunes for SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT and CMPXCHG16B instead of the
  SSE2 floor: every x86-64 CPU sold since about 2009 has them, and Windows 11
  requires them. The vectoriser gets blends and packed min / max, and `popcnt`
  is one instruction. AVX2 and FMA stay opt-in (`--target-cpu x86-64-v3`), as
  does the host (`--target-cpu native`); `--target-cpu x86-64` brings back the
  old floor for a machine that predates the v2 set.

- **`-O2` and `-O3` no longer force every small function into its callers.**
  Sema marks a function of a few statements as worth folding, and codegen
  turned that into `alwaysinline` at every level. Where the optimiser's own
  inliner runs (`-O2` and up) that took the decision away from the one pass that
  knows how many callers there are and how large each has grown: nine in ten
  functions of a large program were folded unconditionally, and startup
  routines ended up as single bodies of tens of thousands of lines. The mark is
  now an `inlinehint` there. `-O0`, which still forces but with no pass to act
  on it, and `@inline(always)`, which is a demand, behave as before.

- **A default `-O1` build no longer copies every small function into every
  caller.** Sema marks a body of a few statements as worth folding, and codegen
  turned that into a forced `alwaysinline` at `-O1`; with no InstCombine or GVN
  in the `-O1` pipeline, every inlined copy's bounds guards and address
  computations stayed, so a large program's guard count grew several-fold past
  what `-O3` emits and its IR peaked in size at the *lowest* optimised level.
  `-O1` now runs LLVM's cost-model inliner beside the canonicalisation, and the
  size-derived mark is an `inlinehint` there, so folding is decided per call
  site and the code shrinks. `-O0` and an authored `@inline(always)` are
  unchanged, and `-O2` / `-O3` already worked this way.

- **A thrown exception no longer goes through the runtime to reach its
  `catch`.** A function that can raise now returns its failure to its caller
  (a tag in the return value, the exception object and its class in storage the
  caller owns), instead of parking it in a per-thread slot the caller then
  probes and empties with two runtime calls. A `try` whose clauses cover every
  class that can reach it also drops its fall-through tail and enters the last
  clause without a test. Observable behaviour is unchanged; the failure path
  loses its runtime calls, and an inlined call whose failure cannot happen
  folds to nothing.

- **A `try` no longer costs a poll at every call above it, and an FFI call
  stops faking one.** `may_throw` propagated along every call edge, so a
  function that wraps a fallible call in a `try` — the shape every helper has —
  was itself "may throw", and so was every function above it; the
  `axle_has_exception` poll after each of those calls could never be skipped.
  The analysis now propagates along the sites that let an exception **out**, so
  a `try` that catches the whole `!` set of the call it wraps leaves its
  callers clean, and a call through an `extern "C" fn` value stops tainting
  entirely (a bare code address cannot raise an Axle exception). On the
  74 000-line voxel-axle game the raw module goes from **704 polls to 113**,
  and from 272 functions carrying one to 53.

- **`axle bench` measures longer by default: `--runs` is now 30 and `--warmup`
  10** (was 10 and 3). A median and its median absolute deviation over three
  times the rounds are far harder for one interrupted run to move, and the ten
  discarded warmup rounds leave the page cache, the CPU's clock ramp and the
  allocator's warm state where they will be for the measured ones. Each variant
  costs about three times what it did, the interleaved compile rounds included.

- **A `+` chain of strings is joined in one pass, and constants are folded at
  compile time.** `a + b + c` used to allocate an intermediate string per `+`
  and recopy the growing prefix; it is now one flat concatenation, and adjacent
  constants (`"a/" + 3 + ".wav"`, string, `i32` / `i64` and `bool` literals)
  merge into a single literal, so a chain of constants costs nothing at run
  time.

- **A float division whose divisor the compiler can show is not zero loses its
  zero check.** The check blocked hoisting and vectorising the division. It now
  goes for a non-zero literal, an integer converted after a positivity test, a
  value an earlier `if (d > 0.0)` or `if (d == 0.0) { return; }` excludes zero
  from, and sums like `x * x + 1.0`. A divisor that is zero at run time still
  stops the program.

- **The random-access unroll boost no longer applies to large or call-holding
  loops.** Copying the body eight times only pays when the index-then-load chain
  is most of it; a loop with a call or a large body now keeps the default
  unrolling, which shrinks the code. An explicit `@unroll` / `@vectorize` still
  wins.

- **`-O0` builds carry no stack-slot lifetime markers.** Nothing consumes them
  at that level, so every local no longer costs a pair of dead instructions.

- **A container's masked-index bounds check is elided when its grow helper is
  called with a literal capacity.** Sema writes a method argument literal as a
  widening cast — `__regrow(64)` arrives as `64 as i64` — and the positivity
  discharge read the argument as-is, so it never proved `newCap >= 1`. The field
  lost its floor, `mask == cap - 1` bounded nothing, and every masked
  `self.buf[pos & self.mask]` in the class kept its check. The discharge now looks
  through a value-preserving widening cast, so a container that grows to a
  constant capacity proves `cap >= 1` and elides.

### Fixed

- **`fma` on a vector gives the same result on every CPU.** On a processor without
  AVX2 and FMA, `f32x4.fma`, `f32x8.fma`, `f64x2.fma` and `f64x4.fma` multiplied and
  then added, rounding twice, while the same program on a newer processor rounded
  once. They now always round once; where the hardware has no fused instruction each
  lane is slower than before.

- **Overwriting a `Shared<T>` variable no longer leaks.** `p = new shared T(..)`
  left the object `p` held alive forever, and `p = q` left the last value of `p`
  unreleased at the end of its scope; a loop that rebinds the variable kept one
  object per iteration. Both now release exactly what the variable held.

- **A function that overwrote its parameter could lose a bounds check it needed.**
  `fn f(v : i32) : i32 { v = v - 4; return v % 8; }` called with an argument the
  compiler had proven to be in `[4, 7]` was summarised as returning `[0, 7]`, the
  remainder of the *argument*, although the body returns the remainder of
  `v - 4` — negative for `v < 4`. An index fed by the call then lost its bounds
  check, and a negative result wrote out of bounds instead of trapping. A
  parameter the body assigns or takes the address of is no longer read at its
  entry interval.
- **`let mut t : i64[N] = i64[N](-5)` compiles.** A negative fill (`-5`, `-1.5`,
  `0 - 5`) was typed as an `i32` / `f64` instead of the declared element, so the
  buffer built for it no longer matched the array it initialised and the build
  stopped with an internal codegen error. The fill now takes the declared
  element type, and `i64[N](x)` over an `i32` value is refused with a type
  mismatch instead of reaching codegen.
- **A `Thread` entry's discarded result is released when it is a stdlib handle.**
  A registry-backed class (`AtomicI32`, a stream) returns an `i64` index, so the
  release the thunk runs for a `T[]` or a struct with a destructor did not cover
  it and the slot leaked. The worker now calls the class's native `__release` —
  the registry verb, not `free`. Shapes the proof does not cover (a tuple with
  owned fields, an alias return, an entry reached through a trait slot, an
  `async fn` entry) still leak, deliberately: a release on a result that may
  still be its caller's would be a double free.
- **A task nobody awaits no longer keeps its result alive.** A `Future<T>` local
  that no path out of the frame reads — an early `return`, a `throw`, a handle
  that dies with its scope — got no release at all. The frame's exit now
  cancels the handle (`axle_coro_cancel`, the verb an expired `.timeout` already
  used to abandon a task and free what it settled), so an abandoned task's result
  is destroyed exactly once. A handle **any** path reads — awaited, stored,
  returned, handed to a callee — is left to that owner: it leaks on a path that
  abandons it rather than being freed under a surviving owner.
- **A truncation that nothing proved no longer claims it cannot wrap.**
  `ArrayList.size()` emits `trunc i64 … to i32` (was `trunc nsw i64 … to i32`):
  the flag came from a stamp that read the accessor's
  *declared* return width as proof the value fits, which nothing holds for
  `ArrayList` — `len` is an `i64` and `add` grows it without a ceiling. `nsw` is
  an assertion LLVM may exploit as undefined behaviour, so a program whose list
  passed 2^31 elements could have been miscompiled; the width is no longer
  claimed. `size()` and `get` / `set` keep their `i32` surface.

- **A failed bounds check in a function that only reads is no longer dropped at
  `-O2` and `-O3`.** The optimiser treated such a function as one that always
  returns and deleted a call whose result went unused, trap included, so a
  program that should stop with an out-of-range error carried on and exited with
  an arbitrary code. Functions that write nothing no longer claim forward
  progress.
- **A `HashMap` fed a steady stream of puts and removes no longer grows without
  bound.** `remove` retires a slot as empty, not as a tombstone, when no probe
  could have run past it, and a table that is at most half full of live keys
  rehashes at its current capacity instead of doubling or quadrupling it. A
  cache that holds a constant number of keys now keeps a constant table.
- **A `HashMap<i64, i64>` releases its previous buffer at its true size after a
  rehash.** The release was sized for half the bytes the allocation took, which
  on a platform that maps large blocks directly unmapped only part of one.

- **A slot declared `T | null` now checks what flows into it.** Two faces of one
  rule were wrong. A subclass of the payload was **refused** — an `Io` into an
  `Exception | null` returned from a function, passed as an argument, or handed
  to a constructor or a setter — because the widening arm compared the source to
  the payload by equality instead of asking the class hierarchy. And *anything
  else was accepted*: the `NullableWrap` coercion rewrote the initialiser's type
  before the check ran, so `let x : Exception | null = 42;`,
  `let b : Bar | null = new Io("x");` and `let s : string | null = 42;` all
  compiled, and using one of them failed later in codegen
  (`safe_field expects a pointer receiver, got i32`) instead of at the binding.
  The payload is now checked on the value it really is, at the line that is
  wrong; a subclass flows in, an unrelated type does not.

- **`axle bench` reports the compiler's peak memory.** The per-variant
  `compile` statistics carried the elapsed time and nothing else, so a report
  never had a compile-time RSS to show and every consumer read `0 KB` for it
  (the website's Compile RAM column among them). The compile series now carries
  the same user / system CPU split and peak resident set the run series does.

- **A buffer grown by hand no longer calls `realloc` on a block that may be a
  2 MiB mapping.** The `malloc` + copy + `free` idiom is folded into one grow,
  and that grow was a bare `libc::realloc`. A `T[]` slot can hold either a libc
  buffer or one of the huge tier's `mmap`ed blocks depending on the size of the
  value last stored, and `realloc` on a mapping's base aborts
  (`realloc(): invalid pointer`) or corrupts the allocator — a SIGSEGV on Linux.
  The grow is now `__axle_runtime_buffer_realloc`, which reaches `libc::realloc`
  only when the block is libc's and otherwise allocates, copies and releases.
- **A huge-tier block is released by what it is, not by its alignment.**
  `__axle_runtime_huge_free` decided between `munmap` and `free` on the
  pointer's 2 MiB alignment, and a libc block of at least 2 MiB can land on such
  a base: `munmap` then handed the kernel a length it never mapped. The
  allocator now records every mapping it makes, and the release reads that.
- **`??=` on a nullable of a value type compiles.** `slot ??= 5` on an
  `i32 | null` stored the coalesce's non-nullable result into the tagged
  `{ i1, i32 }` slot, which codegen reported as an internal error.
- **A named refusal inside a lambda body is reported.** `?` outside a
  propagation position earns a message naming the operator, but the lambda's
  body is parsed under speculation, which discarded it: the author read
  `expected ')', found ':'` pointing at the parameter list. A signposted
  diagnostic now survives speculation.
- **A `struct` method resolves wherever its `struct` is declared.** A method
  declared below its caller was reported as an `E0006` arity error at the
  call, because the signature pre-pass ran over classes and exceptions but not
  over structs — only a class method resolved by name. Reordering the file is no
  longer needed.
- **Two boot analyses read the constructor sema resolved instead of the class's
  first.** `address_taken` and `thread_locality` re-resolved a `spawn new C(…)`
  by class name, so on a class with several constructors they described the
  first one rather than the one the site runs.
- **A `T[]` no longer reaches a `T[N]` place.** The extent rule admitted a
  dynamic value into a static slot on the ground that "either may become the
  local", which is true of a *binding* — `promote_array_size` widens a declared
  `T[N]` holding a dynamic buffer into `T[]` before the rule runs — and false of
  a **place**: a field, or a struct-literal field, keeps its inline storage and
  cannot hold a pointer. `self.m = malloc<u8>(128)` against an `m : u8[128]`
  field was an internal codegen error (or an IR-assembly invariant violation by
  the other door); it is `E0001` now, naming the slot.
- **`return` builds the extent the return type asks for.** The returned value
  was lowered against no destination at all, so `return u8[128](5)` fell back to
  the free shape of a repeat — a headerless buffer typed `HeapOwned(i32)` — and
  the late check refused it (`expected u8[128], found i32*`). It goes through
  the same door an initialiser does, against the return slot, so the count
  decides: a `T[N]` return materialises the inline `[N x T]` and a `T[]` one the
  headered buffer the caller's bounds check reads.
- **A `u32` (or any unsigned) value widens into a float at a call.** The
  widening a call argument gets was spelled out over the *signed* widths, so
  every unsigned one fell through with no conversion at all: codegen lowered the
  argument at its own type and the program stopped with an LLVM verification
  error — or, once `const_fold` had turned the argument into a literal the
  inliner grafted under the call's `f64` return type, with `Internal codegen
  error: IntLiteral with non-integer HirType: F64`. The conversion now comes
  from the classifier that already answers this for every other cast
  (`coerce::cast_classify`), which derives the direction from the two widths
  instead of listing the pairs — so `take(u)` with `u : u32` and
  `fn take(v : f64)` compiles and converts with `uitofp`: `4000000000` arrives
  as `4.0e9`, not `-294967296.0`.
- **A class named like a prelude class is your class.** The prelude is injected
  ahead of your declarations, so `class Console { … }` collided with the one the
  compiler had already built and stopped with an internal error naming
  `Console::run`. The prelude is a fallback now and no longer offers a name you
  declare, so your class is what every reference means. A name the library
  needs for its own definitions is the exception — `ProcessBuilder` names
  `Process`, so `class Process` is `E0003` — and a name an explicit `use`
  brought in still collides, as it should.
- **Declaring a class under a name the library already holds reports one
  error.** `use std::collections::HashMap;` beside a `class HashMap` earned the
  E0003 it deserved *and* an internal error per member, because the refused
  declaration still reserved its ids: the class's methods were filed under an id
  the name no longer resolved to. The refusal is now taken as a whole, and
  nothing is reserved for a declaration that cannot have its name.

## [0.17.0] - 2026-10-12 — `let` is immutable, try-with-resources and float-to-integer `as`

### Breaking

- **`let` is immutable; `let mut` is the writable spelling. `const` is no
  longer a local-binding keyword.** `let x = 0; x = 1;` compiled; it is now
  **E0004**, the same diagnostic `const` always raised. Write `let mut x = 0;`
  for a binding the body reassigns — a `let mut` is the *only* spelling that
  is writable, and the refusal covers every write that bottoms out on the
  binding (`x = v`, `x.f = v`, `x[i] = v`, `*x = v`). A destructuring binding
  takes the one marker for all its names: `let mut (a, b) = pair();`.

  Migration: a local `const x = …` becomes `let x = …` (drop the word — the
  binding was already immutable, so nothing else changes), and every `let`
  the body writes gains `mut`. Inside a function the compiler names the fix
  ("`const` is not a local-binding keyword"). The bare `x : T = v;` and
  `T x = v;` declaration spellings are gone too; a binding is a `let`.

  **Top-level `const NAME = …` and `let NAME = …` are unchanged** — both
  remain the way to declare a global constant, and neither carries runtime
  storage.

  **One semantic consequence, in `match`.** A bare name in pattern position
  compares only when it names a **file-scope constant**; every other name —
  a local, a parameter, a name that shadows one — is the arm's own binding.
  That is the direction that cannot change a program's behaviour silently:
  keying the comparison on "an immutable binding" would have turned
  `match x { n => … }` into a compare against whatever immutable `n` happened
  to be in scope above the match, with no diagnostic either way.

### Added

- **`ArrayList.pop()`** — takes the last element and shortens the list, in
  constant time and without allocating, or answers `null` when the list is
  empty. `removeAt` could not serve as a stack pop: it shifts every later
  element and builds a fresh backing buffer on every call. Use `pop()` to drain
  a list from the end; `removeAt(i)` stays the member for a position that
  matters.

- **A thin `extern "C"` function-pointer slot can be left null.** The bare
  `null` literal now takes a thin function type, so a callback field, parameter
  or local can be initialised to `null`, cleared with `null`, and tested with
  `== null` — with no `unsafe`. This is the shape a C dispatch table needs: a
  record of callbacks a loader fills in later, where an entry may stay unset.
  Before it a field of function type could only be *written*, so an optional
  entry had to keep the field a `ptr` and re-spell the signature inside `unsafe`
  at every call.
- **Try-with-resources — `try (r : T = init; …) { … }`.** Each resource is
  released with `r.close()` at every exit of the block: on the normal path and
  on an uncaught throw, in reverse declaration order, and a resource whose own
  initialiser throws still has the resources bound before it closed. The form
  desugars to `let` + `defer`, so it shares that mechanism exactly — the same
  shape you would write by hand. The old "not yet implemented" refusal
  (**E0703**) is retired. A `catch` / `finally` tail may follow the resource
  block, as on a bare `try`; the resources close **before** the `catch` runs and
  before the `finally`, which is the order Java gives the same spelling.
- **`x as iN` converts a float to an integer.** It truncates toward zero and
  **saturates** at the target's bounds instead of wrapping or trapping, and
  `NaN` maps to `0`, so the conversion is total. It used to be refused in user
  code — the rounding had to be written out as `x.truncToInt()` — which cost
  two operations and a name for what C, Java, C# and Rust all spell `as`.
  `round()`, `floorToInt()` and `ceilToInt()` remain for the three other
  roundings, and an *implicit* float→int conversion is still refused: there the
  rounding has no name at all.
- **An integer widens into a float with no cast when the widening is exact** —
  `i32 → f64` and `u32 → f64`, because an `f64` holds 53 bits of significand and
  every value of either fits. `let d : f64 = count;`, `p.x = count;` and
  `acc += count;` no longer need `as f64`, which is what most of the `as f64` in
  a numeric program was paying for. `i32 → f32` and `i64 → f64` keep their
  cast: each would drop bits.
- **`===`, the strict spelling of equality.** `a === b` compares two operands
  of the **same type** and converts nothing to bring them together: two
  integers of one width, two `bool`s, two `char`s, two `string`s (by content)
  and two objects (by address) all compare, while `i32 === i64` is **E0772**
  rather than an answer that depended on a widening the reader cannot see.
  `==` keeps its conversions. An untyped literal is written against its
  counterpart's type, so `n === 0` on an `i64` is one type.
- **A `let mut` binding is the only one a body may write**, which makes the
  editor lint that watches for it possible: `axle.unused-mut` reports a
  `let mut` sema proved is never written, with a quick fix that drops the
  marker. (It replaces `axle.prefer-const`, which had nothing left to say.)
- **Every Axle function carries an unwind table (`uwtable`), on every target.**
  A crash dump can now name the calls that led to a frame, and a C++ exception
  can unwind across an `extern "C"` boundary into Axle code — both need the
  table to walk the stack. Nothing in a normal build changes except the symbol
  metadata a debugger and the unwinder read.

### Changed

- **`-O0` now runs no optimisation pass at all.** A build at `-O0` used to ship
  the binding's alloca/store profile through a five-pass canonicalisation
  (`always-inline`, `mem2reg`, `sroa`, `early-cse`, `simplifycfg`) before
  reaching the backend; the level now hands LLVM the module exactly as the
  compiler wrote it, and the backend scheduler takes LLVM's `None` as clang's
  `-O0` does. The canonicalisation is what turns a local read into a register
  and folds a stamped `alwaysinline` thunk into its call site, so a `-O0` binary
  is larger and slower than the same source was before — the trade a true floor
  is for. Nothing else moved: `-O1` (the default) still runs the
  canonicalisation, `-O2`/`-O3` still run LLVM's `default<O…>` pipeline, and
  every level still runs the same HIR transforms. What it buys is a floor whose
  IR no pass has touched — what a debugger step-through and a `--emit llvm -O0`
  inspection can read literally.

- **A build no longer tunes for the machine that built it.** `-O2`/`-O3`
  emitted `target-cpu="znver5"` (or whatever the build host was) with its
  feature string, so a binary built on one machine could die with `SIGILL` on
  another. The default is now the target triple's **portable baseline** —
  `x86-64` (the SSE2 floor every x86-64 CPU runs) on x86-64, `generic` on AArch64 — at every `-O` level, so a
  `-O2`/`-O3` and an `-O0` build agree on the CPU. `--target-cpu native` is the
  explicit opt-in back to the host CPU, for a throwaway build you will run where
  you made it; `--target-cpu` / `--target-features` still override on the axis
  they name. The shipped `stdlib.bc` / `runtime.bc` lose the build machine's
  CPU with them, so a distribution's blobs stop being tinted by whoever built
  them.

- **`(p as i64 + k) as ptr<T>` compiles to one address computation, not an
  integer round trip.** The spelling lowered to `ptrtoint` → add → `inttoptr`,
  which erases the pointer's provenance and makes LLVM treat the result as able
  to alias anything — so the loads and stores around it could not be reordered
  or hoisted. A chain on one base is now recognised in sema and folded into a
  single in-bounds byte `getelementptr`, and the pointer's origin survives into
  the optimiser. A `Reinterpret` whose integer did not come from a pointer
  (`addr as ptr<T>`) is untouched: that one is a real address the program asked
  for.

### Fixed

- **A `Shared` built inline as a constructor argument outlived every owner.**
  `new Holder(new shared G())` handed the rvalue straight to the constructor,
  which stored it and raised its count — while the caller's own reference had no
  name to be released under. The count never came back to zero, so the object was
  never destructed: invisible, because the field's own teardown still ran and the
  leak was one count. The temporary is now named exactly as one passed to a
  function already was.

- **`ArrayList.pop()` on a list of `Shared<T>` aborted the process.** The
  element was handed back from a binding rather than from the storage slot it
  sits in, so the caller received the value without a reference to it while the
  list's own reference was still released by the list's teardown — one count
  decremented twice. The runtime's refcount guard caught it and aborted with
  `shared refcount: strong count underflow`, on a plain `pop`, before the popped
  value was ever touched. The element now leaves with a reference of its own.

- **An overwriting store spelled as a block's *value* releases the element it
  displaces.** `ArrayList.set` writes through its enclosing block's value
  expression — `{ data[i] = value }` — and not a statement, so the pass that
  inserts the release for a displaced element never reached it: one leaked
  element per call, on every element type, with nothing to observe it. The
  collection rewriters now reach a block's value position exactly as they reach
  a statement, so `set` releases what it overwrites.

- **An owned `Shared` rvalue handed straight to a collection no longer leaks.**
  `xs.add(new shared T(...))` created a count the container raised and nobody
  ever gave back: the temporary had no name, so nothing released the caller's
  reference, and the elements never dropped — invisible to any read, visible only
  as memory that is never freed. The rvalue is now bound to a temporary of the
  pass's own making, at every position a call can occupy — a statement, a `let`
  initialiser, and a block's value position, which had been missed. What is *not*
  bound is an argument that already has an owner: `f(self.f = new shared T())`
  stores its value into the field, and the field's own release is the one that
  counts.

- **A struct's field-level `!tbaa` tag names the type the layout put at each
  offset.** When `field_layout` packs a type's fields by descending alignment,
  the emitted body reorders them, but the metadata node still paired each
  physical offset with the field *declaration order* placed there. A tag could
  then assert one type at an offset a different field occupied, LLVM proved a
  read disjoint from the write it aliases, and a field read answered with
  another object's bytes — a miscompile `module.verify()` cannot see. The node
  is now built by placement, through the same logical→physical translation the
  field GEPs use, so every descriptor names the field the emitted body put at
  its offset.

- **An unsigned integer widened into a float reads as unsigned.** The implicit
  conversion picked its instruction with no source type to consult, so a `u32`
  arriving at an `f64` slot or parameter took the signed reading —
  `4000000000` became `-294967296.0`, in silence and in the wrong direction.
  `as` was already correct; the implicit path now reads the source type too.

- **A class or struct field declared with a fixed array type compiles at every
  size.** `pub mem : u8[4096] = u8[4096](0);` was an internal codegen error
  ("store of a buffer pointer into an inline array slot") — a compiler crash
  with no file, no line and no way forward, which is why such a field had to be
  declared `u8[]` and filled through `malloc<u8>(4096)`. The field's `T[N]`
  declaration is its layout: the N elements live in the object, so the
  initialiser must build those elements rather than allocate a buffer and hand
  the field a pointer to it. It now does, at any N — the sizes that used to work
  by accident (up to 64 elements) and every size above them alike. The same holds
  for a struct field's default, for a constructor that writes the field, and for
  a field assigned in a method.

  One case is refused rather than fixed, with a new **E0773**: a fill that is not
  a constant, as in `self.mem = u8[128](v)` for a `v` the compiler would have to
  evaluate 128 times where the source evaluates it once. The diagnostic names the
  index loop that says what was meant. A local binding is unaffected by all of
  this — `let a : u8[128] = u8[128](0)` is still free to become a heap buffer.

- **`ArrayList<Shared<U>>.get` aborted the process; with `string` elements the
  same shape corrupted the heap in silence.** The reader handed its element back
  with no increment while its caller — whose initialiser is a call, and so a
  sole owner — released it. The list still held the slot, so the count went
  below zero and the runtime aborted with `strong count underflow`, before the
  value was ever touched. The rule was already right for user code; it was not
  re-taken for a *carried* stdlib body, whose element is still a type parameter
  when the stdlib build concludes it. Guard:
  `tests/samples/compile_pass/memory/arraylist_shared_get_borrows_the_slot.axle`.

- **A trailing comma closes a tuple or an argument list.** `(a, b,)`, `f(x, y,)`
  and a `match` arm list ending in a comma were refused at the closing token,
  the comma being read as expecting another element — the shape a list takes the
  moment it is wrapped, and one a `match` yielding a 5-tuple reaches on every
  element and every arm. Guard:
  `tests/samples/compile_pass/match_expr/creeper_shape_destructure_from_match.axle`,
  plus a parser test per site, each seen red without the fix.

- **`pub use` hands on every kind of item, not only functions and types.** A
  façade crate that re-exported a top-level constant, or a class whose `pub
  static` fields a dependent reads, published nothing for it: `use
  facade::SCALE` answered "no such item in the dependency" for a name the
  façade does publish, and `Flags::RESIZABLE` through a re-exported class was
  unresolved. A re-export now fills the same export entry a declaration does.

## [0.16.0] - 2026-10-09 — One `Future<T>` handle with `await`, real platform `Thread`s and stricter task-safety checks

### Breaking

- **One concurrency handle named `Future<T>`, consumed by one verb, `await`.**
  A call to an `async fn` and a `spawn` used to mint two distinct handle types —
  a `Future<T>` for the first and a `Task<T>` for the second — each with its
  own verb and its own rules. Both now mint the *same* handle, and both are
  consumed by the *same* verb, `await t`, which drives whichever execution
  backing the handle holds: the stackful task `spawn` mints, or the coroutine
  state machine an `async fn` call mints.

  **`Future<T>` is the surviving name**, and `Task<T>` is gone. `await t`
  hands back a `T`, so what the handle stands for is a claim on a value, not
  the unit of work that produces it. And the runtime's table behind one handle
  holds timers, sockets, offloaded work, coroutines and stackful tasks alike:
  `Task` named the last of those alone, as if it were the whole. Migration: a
  declaration, a parameter or a field that said `Task<T>` says `Future<T>`.

  **`.join()` is no longer a task verb.** `.join()` was the spelling for the old
  task handle; it now belongs to `Thread` alone, which owns a platform thread.
  `await t` replaces every `t.join()` on a
  `Future<T>`, and the transformation is mechanical — `await` binds tighter than `*` and
  `+`, so `ok + await t` and `await t * k` are the old expressions unchanged
  (only a method call on the awaited *result* needs parentheses). Using the
  wrong verb is **E0719** in both directions — `.join()` on a `Future<T>`,
  `await` on a `Thread` — with `IllegalStateException` raised at runtime behind
  it.

  `t.timeout(ms)` now works on every `Future<T>`, the one `spawn` returns
  included: it waits up to `ms` milliseconds and raises `TimeoutException` on
  expiry. On a coroutine the expiry cancels it, as before; a spawned task is
  never cancelled — the caller stops waiting, the task runs on to its end, and
  its value is dropped. This is also the verb `HttpClient::getAsync` /
  `postAsync` answer to again, now that they return a `Future<string>`: a
  deadline on the wait no longer has to move into the request's options,
  although the request deadline is still the one that ends the exchange.

  `t.isAlive()` comes with the same merge: it used to be defined only for the
  handle `spawn` returns, and now answers `true` until a handle settles and
  `false` once it has, whichever backing it holds.

  A task that awaits its own handle raises `IllegalStateException` ("a task
  cannot wait for its own handle") rather than waiting for itself forever.

- **`Thread` is a real platform thread, and its old surface is gone.** The
  `std::concurrent::Thread` class of earlier releases was metadata only:
  `new Thread("name")` built an object whose `start()` threw
  `UnsupportedOperationException` and whose `join()` returned at once. That
  class — its constructor, `start`, `joinWithTimeout`, `getName`, `getId`,
  `isDaemon`, `setDaemon` — is removed, and `new Thread(…)` no longer
  compiles. `Thread::run(f, args…)` creates and starts a platform thread
  running the named function `f`, `t.join()` waits for it and re-raises what
  its body threw, and `t.isAlive()` is a non-blocking liveness peek.
  `t.join()` declares `! IllegalStateException` — its refusal of a second join
  or of a join before `run()` — so a function that joins catches it or lists it
  in its own `!` set (**E0005** otherwise).
  Migration: `Thread::run(f, args…)` where the old code built a `Thread` and
  called `start()`; a value the body computes comes back through a channel or
  a `Shared<T>`, since `join()` returns nothing. What `f` itself returns is
  released on the thread when `f` hands over a value it made (a `new` object,
  a built `string`, a `Shared<T>` reference); a `string` `f` was handed and
  returns — `return s;` — stays with the caller that passed it. An
  `async fn` entry's result still crosses the coroutine's own handle on the
  thread, so its type must be portable, as for `spawn` (**E0729**).

- **`synchronized` requires its lock expression.** `synchronized { … }` used to
  be accepted and lowered to a null lock key; the runtime registry keys its
  mutexes by the lock's address, so every key-less block in a program shared one
  implicit mutex. The lock is now part of the statement's shape and a missing
  `(` is a parse error. Write `synchronized (lock) { … }` — a block that wants a
  mutex of its own passes its own object.

- **`ThreadPoolExecutor`, `Runnable` and `Executor` are gone.** None of them
  could run: a pool needed a `Runnable` callback ABI that was never wired, so
  `ThreadPoolExecutor.execute()` threw `UnsupportedOperationException` by
  design. Naming one is now an error at the `use` line rather than a class that
  compiles and refuses at run time. The two ways to run work concurrently are
  `spawn f(x)`, which mints a task, and `Thread::run(f, args…)`, which starts a
  platform thread.

- **`spawn` mints its task on a stack the runtime owns, not on a kernel
  thread.** `spawn f(x)` used to call `pthread_create`: a task cost a kernel
  thread and a multi-megabyte committed stack, with no way to ask for less. It
  now mints a task on a stack the runtime owns, commits it lazily and grows it
  as the task descends, and a pool of carrier threads runs it: the thread count
  follows the machine — one fewer than the CPUs the process may run on, never
  fewer than two and never more than sixty-four; `AXLE_CARRIERS` overrides it,
  up to the same cap — and not the number of `spawn` sites, and the tasks one
  carrier holds take their turn with each other. `spawn` still returns a
  `Future<T>`, consumed with `await t`. A kernel thread of its own is now
  `Thread::run(f, args…)`.

  **A wait parks the task, not the thread.** An `await`, a channel `send` /
  `receive`, `synchronized`, `ReentrantLock.lock`, `ReadWriteLock`,
  `Semaphore.acquire`, `CountDownLatch.waitFor`, `Thread.join`, the prelude
  `sleep(ms)`, `Process.waitFor`, a blocking socket call (`accept`, `connect`,
  a socket read or write) and a blocking name lookup (`dnsResolve`,
  `InetAddress.getByName`, `isReachable`) suspend the calling task and hand its
  carrier to the others. `sleep` parks the task on a timer; a socket call, a
  name lookup and `Process.waitFor` run their syscall on the runtime's worker
  pool meanwhile. That pool keeps four workers and grows by one whenever a call
  arrives with every worker busy, up to 256; past that ceiling a call queues
  until a worker frees, and a worker the pool grew retires once it stays idle.
  `synchronized` and `ReentrantLock` are owned by the **task** that entered
  them, so two tasks on one carrier exclude each other.

  **What still holds the carrier** is a call the runtime does not route: a
  blocking file read or write, or a blocking call into C of your own, stops
  every task on that carrier until it returns. A program where one task makes
  such a call while another task on the same carrier is the one whose progress
  would end it does not run slowly, it stops. A file has no parking form yet.

- **An `async fn` can no longer reach a function whose frame parks.** An
  `async fn` body is a state machine running on the stack of whoever resumes
  it, so a *direct* call to a function that parks — at an `await` of its own,
  or in any wait listed in the entry above — would park that stack with the
  machine's frame on it and no suspension point between them. The direct call
  is now **E0767**, and it is refused at any distance: through any number of
  plain calls in between, through a constructor (`new T(args)` runs `T`'s
  constructor on the `async` body's frame), and through a stdlib function that
  reaches such a wait, such as `HttpRequest.get`. Entering `synchronized` in
  an `async fn` is refused the same way, since entering it waits for the
  monitor. A call whose target the compiler cannot name — through a function
  value, or into a body in another compilation unit — is refused too: nothing
  establishes that it does not park. An unbounded channel's `send` never waits
  and stays allowed. Migration: reach the call or the construction through
  `spawn`, which gives the callee a task of its own; use the `…Async` form
  where there is one and `await` it; or declare the callee `async fn` and
  `await` it. Calling any of these from a plain frame — `main`, or another
  plain function — is unchanged.

  The prelude `sleep(ms)` and `Process.waitFor` are among these waits, so an
  `async fn` that calls either — directly or through a helper — is now
  **E0767**. Migration: `await Async::sleep(ms)` in place of `sleep(ms)`, and
  `spawn` the function that reaps a child.

- **`ReentrantLock.unlock`, `ReadWriteLock.readUnlock` and `writeUnlock`
  declare `! IllegalStateException`.** A release by a caller that holds no
  acquisition used to be refused silently (`unlock`) or to leave an exception
  armed that the surface never declared (`readUnlock`, `writeUnlock`), so it
  surfaced at some unrelated later call. All three now throw
  `IllegalStateException` at the release, and the lock stays with whoever
  holds it. Every throwable is checked, so a function that calls one of them
  without catching it is **E0005** until it declares the class. Migration: add
  `! IllegalStateException` to the caller's signature (a `defer
  lock.unlock()` included), or wrap the release in `try … catch e :
  IllegalStateException`.

- **A closed channel raises `InterruptedException`, the class `send` and
  `receive` declare.** A `send` or `receive` on a channel closed while — or
  before — it waited raised `IOException`, which neither method declares, so a
  `catch e : InterruptedException` never saw it. Migration: a handler written
  for `IOException` around a channel call catches `InterruptedException`.

- **A handle consumed twice through `.timeout(ms)` is refused (E0510).**
  `.timeout(ms)` drains a `Future<T>` exactly as `await` does — both drive the
  one runtime door that settles the handle and hands back its value — but the
  check that refuses a second consumption recognized `await` alone. So
  `f.timeout(a)` followed by `f.timeout(b)` or by `await f`, and `await f`
  followed by `f.timeout(ms)`, compiled clean and read an entry the runtime had
  already released. Both consuming forms record the binding now, and the second
  one is E0510 wherever it is written. Migration: consume each handle once —
  bind the value the first time (`let v = f.timeout(ms);`) and reuse `v`; a
  wait that should outlast a first deadline is one `.timeout(ms)` with the
  longer deadline, or a plain `await f`.

- **A task's exceptions are checked where its handle is awaited.** A spawned
  function or an `async fn` raises at the `await`, `.timeout(ms)` or
  `await all` that consumes its handle, but its `!` set was checked at the
  `spawn` or the call. A `try` around the `await` alone was refused (E0005
  pointing at the `spawn`), while a handle launched inside a `try` and then
  returned, or passed to another function, let the exception escape unchecked.
  The set is now charged at the consuming verb, under the `catch` there; a
  handle leaving its function — returned, passed to a call, stored in a field —
  is charged against that function's own `!` set. Migration: declare `! X` on
  a function that hands out a handle whose task may raise `X` (the stdlib's
  `…Async` functions already do), or await the handle where it was launched,
  inside the `try`.
- **A `Future<T>` handed to `spawn` or `Thread::run` is E0729.** As an
  argument, or inside an object passed to it (a field of a `Shared<T>`), the
  handle used to compile and fail at run time on more than one carrier
  ("unknown or already-awaited handle"). Migration: await it in the task that
  launched it and pass the value.
- **A capturing closure in a field crosses `spawn` no more.** An object or
  struct with a function-typed field handed to `spawn` is E0734, as the
  closure itself is. Migration: pass the captured values as arguments.
- **More second consumptions are E0510.** A handle awaited through a copy
  (`let g = f; await f; await g;`), the same constant element awaited twice
  (`await fs[0]` twice), a second `await all fs` or an element awaited after
  it, and a handle awaited after being passed to a function that awaits its
  parameter on every return now fail to compile instead of raising
  `IllegalStateException` at run time. Migration: consume each handle once.
- **A task's handle may not outlive a value the task borrows: E0769.** When a
  launch cannot hand an argument over — the launching function still uses it,
  or the target may return part of it (`fn child(h : Holder) : Node { return
  h.n; }`) — the function keeps and owns that value. Returning the handle,
  storing it outside the function, or passing it to a function that keeps it
  used to compile, and the task read the value after its owner was gone.
  Migration: declare the target's parameter `own`, or `await` the handle before
  returning.

- **A `synchronized` operand must be a reference to an object: E0770.** The
  monitor is keyed on the **address** the operand evaluates to, so an operand
  that is not a reference names no address to key one on. That used to compile
  silently: codegen spilled the value into a slot of its own and took the block
  on that temporary, so `synchronized (someInt)` — and, more easily,
  `synchronized (myReentrantLock)` — excluded **nothing** while reading as
  though it did. Two such blocks in two functions were two different monitors,
  and neither was the lock a stdlib lock object's own `lock()` takes.
  Migration: pass the object the section guards. A `ReentrantLock`, a
  `ReadWriteLock` and a `Semaphore` are taken through their own `lock()`.

### Added

- **E0771: a trait `impl Self` table needs a trait with exactly one method.** The
  table's branches name a type and a body but no method, so on a trait declaring
  two or more methods (or none) the table used to be dropped without a word and
  the later errors pointed at the call. The declaration is now refused, naming
  the trait and its method count.

- **`Thread::create(f, args…)` and `t.run()`.** `Thread::run(f, args…)`
  creates a platform thread and starts it in one call. `Thread::create`
  prepares the same thread and leaves it unstarted, and the handle's `run()`
  starts it, so a program can hold the handle — store it, hand it on —
  before the body is running. A `join()` before `run()`, or a second `run()`,
  raises `IllegalStateException`.

### Changed

- **E0767 also refuses a destructor that parks.** An `async fn` whose scope exit
  runs a `drop()` that waits — directly, through a `Shared<T>` release, or through
  a plain function holding that value — parked the machine's stack. It is refused
  at the scope exit, like a direct call to a parking function.

- **E0769 also refuses a task handle that is never read on some path out of the
  function, and a `Future` returned by a direct `async fn` call whose coroutine
  borrows a local the function frees.** Migration: `await` the handle on every
  path, or declare the callee's parameter `own`.

- **Shared reference counts cost one compare on the common path**, and a fresh
  `Shared<T>` block's header is written with plain stores.
- **`ArrayList.sort()` allocates no scratch buffer when every key is equal.**
- **String hashing reads a short key's tail without a loop.**

- **`AtomicI32`, `AtomicI64` and `AtomicBoolean` operations are single
  instructions.** `get`, `set`, `incrementAndGet`, `decrementAndGet`,
  `addAndGet`, `compareAndSet` and `swap` used to be a call into the runtime
  around one hardware atomic; the compiler now emits that atomic at the call
  site, so a counter in a hot loop no longer pays a function call per step. The
  behaviour is unchanged: every access is sequentially consistent, counters
  wrap, and a default-constructed object answers `0` / `false`.

- **A concurrency refusal names the construct you wrote.** The
  `IllegalStateException` the runtime raises from `await`, `await all`,
  `.timeout()`, `.join()`, `spawn`, `Thread::run`, `.run()` or `synchronized`
  reads `<construct>: <reason>` — `await: unknown or already-consumed handle`,
  ``.join(): the handle is a future — `await` it``. Some of these messages named
  an internal runtime function instead (`axle_coro_await: …`,
  `axle_thread_await: …`, `axle_task_spawn: …`, `axle_mutex_unlock: …`), and
  one reason was worded differently under each construct; each reason now has
  one wording. A program that matches on a message's text needs the new one.

- **A wait in `main` is woken by the release, not found by a later look.**
  `main` waiting on a `Semaphore`, a lock, a `CountDownLatch` (timed or not),
  a `ReadWriteLock` or a channel used to look again only after a sleep — on
  Windows a whole timer period, about 15.6 ms per wait in a process that had
  not raised its timer resolution. The waiter now registers on the primitive,
  and the release wakes it, including on a thread that has a socket armed.
  The idle loop's short sleep is also served at the timer's full resolution on
  Windows rather than rounded up to a millisecond tick.

- **A `ServerSocket` queues as many pending connections as the system allows.**
  The listen backlog was fixed at 128, so a burst of clients arriving while
  the server was between two `accept()` calls could be refused or delayed
  past that count. `bind()` now asks for the platform's maximum — what the
  machine is configured to absorb (`net.core.somaxconn` on Linux,
  `kern.ipc.somaxconn` on macOS and the BSDs, Winsock's own on Windows).

- **Error messages on a closed socket say so.** `acceptAsync()` and `accept()`
  on a `ServerSocket` the program closed report that it is closed, not that
  `bind()` was never called; a write on a socket already closed reports "the
  socket is closed" rather than a close that interrupted a wait.

- **Socket refusals share one wording.** `readAsync()` and `writeAsync()` on a
  socket with no connection, and a `SocketInputStream` / `SocketOutputStream`
  whose socket is gone, now all report "the socket is closed or not connected"
  (was "socket is not connected" and "stream closed or not connected");
  `writeAsync()` on a peer that went away reports "the peer closed the
  connection", as the stream write already did. `dnsResolve()` and
  `dnsResolveAsync()` failures read "dnsResolve: resolve <host>: <cause>", a
  failed `ServerSocket.bind()` reads "bind: port <n>: <cause>", and a failed
  blocking `accept()` reads "accept: <cause>"; a hostname `connectAsync()`
  names itself the same way ("connectAsync: resolve <host>: …", "connectAsync:
  connect <host>: …"), and so does the blocking `connect()` ("connect: resolve
  <host>:<port>: …", "connect: connect <host>:<port>: …"). `getInputStream()`,
  `getOutputStream()` and `setTimeoutMillis()` on a socket with no connection,
  and a failed `flush()`, follow the same shape.

- **Contended locks no longer slow down as carriers are added.** A
  `ReadWriteLock` release wakes only who can proceed — the next writer in line,
  or every waiting reader once no writer is — instead of every waiter, most of
  which went straight back to waiting. A `ReentrantLock`, a `ReadWriteLock` and
  `synchronized` held on another carrier are looked at a few more times before
  the waiter parks, so a short critical section rarely costs a park and a
  cross-thread wake. An uncontended `lock()`, `synchronized`, `waitFor()` on an
  open latch, `acquire()` with a permit left, or `receive()` with a value queued
  answers without the bookkeeping a wait needs, and an uncontended
  `synchronized` no longer allocates on entry.
- **A `ReadWriteLock` reader may take a second read lock while a writer
  waits.** It used to queue behind the writer, which was waiting on that
  reader's first hold, and both waited forever.

- **Runtime messages share their prefixes.** An async IO operation that
  panicked while completing raises `IllegalStateException` with "async IO: an
  operation panicked while completing" (was "async IO completion panicked"),
  the wording of the other async IO refusals. A double free caught by an
  `--alloc-stats` build aborts with a line starting `axle:` like every other
  runtime abort (was `axle-alloc-stats:`); the report lines a harness parses
  keep their `axle-alloc-stats:` prefix. An exception that escapes `main` is
  reported as `axle: unhandled exception <Class>: <message>` (was
  `Axle runtime: unhandled exception …`), and so are the out-of-memory and
  offload-pool aborts that read `Axle runtime:`; a profiling build that cannot
  start its dump writer says `axle: the platform refused the profile
  dump-writer thread` (was `axle-profile: …`). A null `axle_panic_msg` message
  prints `axle: panic` rather than `axle: axle: panic`. A script matching the
  old prefix needs the new one.

- **A `synchronized` block whose monitor nothing can contend for takes no
  lock.** When the guarded object cannot leave the frame that allocated it —
  a plain local, never re-pointed, whose address never escapes — no thread,
  task or coroutine can name it, so the compiler now proves the exclusion
  vacuous and emits no lock at all. The block previously paid two FFI calls, a
  sharded-registry mutex, a hash lookup and an `Arc` recycle. Measured at `-O3`
  on a loop of two million guarded increments: **186 ms before, 2 ms after**,
  which is the same loop with the `synchronized` statement removed — the
  monitor was around 90 ns per entry against roughly a nanosecond of guarded
  work.
  Nothing changes for a monitor on anything shared: a `Shared<T>`, a field, a
  receiver or a parameter keeps the real lock, and the verdict is per block, so
  a program that spawns threads still elides its frame-local monitors.

### Fixed

- **`axle build --alloc-stats` counts the block a `realloc` hands back as a
  release.** A growth was recorded as an allocation only, so a program whose
  buffers only ever grow — anything that appends to an `ArrayList` — reported
  more allocations than releases: a shortfall that was not a leak, and one that
  made `allocs == frees` unusable as the leak reading it exists to be.

- **Returning a field read through a second name of a `Shared<T>` no longer reads
  freed memory:** the value is computed before the source is released.

- **A task launched on a function parameter no longer outlives the object it
  reads.** The caller keeps it while the task runs, and a `synchronized` block on
  it keeps its lock. The caller of such a function now leaks the object instead of
  releasing it under the task.

- **A local declared by one allocation and overwritten from a loop by others now
  runs every value's destructor** (the declaration's value was skipped).

- **`await all` over struct or array elements in a function that allocates in the
  arena no longer produces an invalid module.**

- **The `T[]` and struct results of a `Thread::run` / `Thread::create` entry are
  released by the worker** instead of leaking at every launch.

- **A `std::concurrent` primitive (`CountDownLatch`, `Semaphore`, `ReentrantLock`,
  `ReadWriteLock`) released by its owner while a task waits on it no longer leaves
  that task parked forever:** `waitFor`, `waitForWithTimeout` and `acquire` raise
  `InterruptedException`.

- **`Process.destroy()` kills a child a `waitFor()` is waiting on**, and a second
  concurrent `waitFor()` waits for the first and returns the same status instead
  of `-1`.

- **Sockets:** closing a `SocketInputStream` ends a parked read as end of stream,
  closing a `SocketOutputStream` ends a parked write with an error, and a large
  write to a peer that never reads no longer sleeps in the kernel after `close()`
  on Windows; a socket whose task is torn down during a blocking read or write is
  no longer closed under the worker, so the descriptor cannot be reused beneath it.

- **`branch_outline` no longer splits a region that throws or a generic template
  body** when loop-invariant code motion is switched off.

- **A task a thread outside the pool took back is woken by a release from
  another carrier.** `let t = spawn f(); t.await` in a `Thread::run` body ran the
  task on that thread, and when it parked on a channel, lock, semaphore or latch
  that a carrier's task released, the wake had no route to the thread and the
  task never resumed. A waiter now names the thread that parked it, and the
  release posts the wake there.

- **A `.timeout(ms)` that expires cancels a coroutine running in the same
  scheduling round.** The cancel found its target out with the round and did
  nothing: the coroutine kept running past the timeout, and its result was never
  released. The request is now honoured as the round settles it, or before it
  would have resumed the coroutine.

- **A busy thread no longer starves its sockets.** A thread whose coroutines
  resolve eagerly made progress every step and only looked at the event queue
  when idle, so a socket armed beside them was never told it was ready. The loop
  now looks at the queue every few steps while a socket is armed.

- **`args()` on Linux keeps empty arguments.** `prog "" x` and `--name ""` lost
  their empty argument and shifted the indices after it; Windows already kept
  them.

- **`std::sys::env` lookups read long values.** A directory variable longer than
  32 KiB read as unset; it now goes through `getEnv`, which grows its buffer.

- **The vector dispatch no longer picks AVX or AVX-512 on a machine whose OS has
  that state off.** The probe read only the CPU's feature bits, so a hypervisor
  or a Windows `xsavedisable` host faulted with an illegal instruction; it now
  also asks the OS which register state it saves.

- **A class value passed to an `async fn` is now released.** The caller
  surrendered the argument to the coroutine frame but the frame's teardown
  descriptor never named it, so neither the caller nor the frame ever released
  the object — one leak per call, for an `async fn` that ran to completion, was
  cancelled, or was never awaited. The frame now takes an owned-object argument
  over only when its result cannot name it (`async fn f(h : Holder) : i32 {
  return h.n.v; }`); an argument its result may alias (`return h.n;`) stays with
  the caller, which releases it, exactly as a sync callee's argument does. The
  caller's withhold and the frame's descriptor are read off the same predicate,
  so an argument is released once whichever way the call resolves.

- **A heap `string` local handed to a `throw` inside an `async fn` is now
  released on every path.** One path handed the buffer to the exception, the
  other returned normally; the coroutine frame's teardown descriptor named
  neither, so the buffer leaked on every call. The FFI-string analysis now keeps
  the local owned for such a body (the frame, not a function-exit sweep, is its
  releaser), and the throw clears the frame slot as the exception takes the
  buffer — so the returning path and a cancellation release it exactly once, and
  the throwing path leaves it whole for the `catch`.

- **A `string` field filled from an `own` constructor parameter now releases its
  buffer.** The field classifier read a store of any parameter as a borrow, so a
  class whose constructor did `self.s = s` under `own s : string` never freed
  what the caller had explicitly given up — one leaked buffer per object. A store
  of a sole-use `own` parameter now counts as an owned producer; every other
  borrowed shape keeps its refusal, so a plain parameter still leaves the field
  borrowed.

- **A `catch` that leaves through anything but its fall-through no longer leaks
  the caught exception object.** The handler released its object only on the
  normal-completion edge, so an abrupt exit — a `return`, a `break` /
  `continue`, or a `throw` / raising call that leaves the handler body —
  abandoned the `libc` allocation with no owner. Each of those exits now
  releases it exactly where the handler abandons it, and a rethrow (`throw e`)
  still hands the object on rather than freeing it.

- **A cancelled `async fn` result that is part of another object is no longer
  freed.** An `async fn` returning a field of its argument (`return h.n;`)
  resolves to an object its argument still owns. When a `.timeout` cancelled
  the coroutine after it had resolved — a join's sibling, for instance — the
  runtime freed that object, and its owner freed it again. The cancel now
  releases only a result the function is proven to have made for its caller.
- **E0734 no longer refuses a function value with no environment in an
  `async fn`.** A named function or a lambda capturing nothing, held in a
  local, was reported as "a capturing closure cannot cross a `spawn` or
  `await`". (A call through any function value in an `async fn` body is still
  E0767: the value names no body the compiler can check.)
- **A loop that awaits a handle and then `break`s compiles.** E0510 read the
  `await` as repeated on a second iteration the `break` never lets happen.
  The check now follows `return`, `throw`, `break` and `continue`, and a
  consumption after a branch that left (`if c { return; } else { await f; }
  await f;`) is reported.
- **A task keeps its arguments alive for its whole run.** A function that
  launched a task (`spawn`, `Thread::run`, `Thread::create`) and returned
  before the task finished could release an argument under it: a `Shared<T>`
  lost its last reference, an array the function had filled was freed, and a
  latch, atomic or lock passed to the task was closed — the task then read
  freed memory or a dead handle. A task now holds its own reference to every
  `Shared<T>` argument; takes over an object, array or struct the function
  made and does not use after the launch, freeing it when its call returns
  (such an object passed to a borrowing parameter was previously never
  destroyed at all); and leaves a stdlib handle open. An object or array the
  function keeps using after the launch is still released at the end of the
  function, so `await` the task before then. A `string` the function builds
  and does not use after the launch is handed over the same way, where it was
  previously freed at the end of the function while the task could still read
  it. A task whose function may return part of an argument
  (`fn child(h : Holder) : Node { return h.n; }`) is handed none of them.
- **A value received from `await` is destroyed.** An object bound from
  `await`, `.timeout(ms)` or a launched `async fn` was never destroyed, so its
  `drop()` never ran and its memory leaked on every call; the array
  `await all` produces now also destroys the objects — and the strings — it
  holds. This holds when the launch is visible in the awaiting function (a
  `spawn`, an `async fn` call, or a local only ever set from one) and its
  function returns a value it made, as for a direct call: a task returning a
  field of its argument hands back an object its holder still owns, which is
  not destroyed by the awaiter, and a handle received as a parameter or read
  from a field keeps the previous behaviour.
- **A task abandoned by `.timeout(ms)` releases its late result.** The value a
  task returns after its `.timeout` expired was leaked; the runtime now
  releases it when the task finishes, if its function returns a value it made.
- **A struct returned with a `string` field built in the callee is released
  by the caller.** `return Rec { id: i, name: makeName(i) }` left the caller
  holding a value nothing freed, one `name` per call.

- **A struct literal holding a `Shared<T>` counts its reference.**
  `let h = Holder { s: sc };` released `sc`'s object twice — once with `h`,
  once with `sc` — and the second release aborted the program on a strong-count
  underflow.

- **Returning a `Shared<T>` parameter hands the caller its own reference.**
  `fn keep(own s : Shared<Node>) : Shared<Node> { return s; }` followed by
  `let s2 = keep(s);` released one reference twice and aborted on a
  strong-count underflow, called directly or through `spawn`. The same holds
  for a returned `Shared<T>` field or array element.

- **A borrowed `Shared<T>` parameter may be returned.** It was refused with
  E0513, whose help told the author to use the `Shared<T>` it already was,
  while storing the same parameter into a field was accepted. Both now take a
  counted reference of their own.

- **`isAlive()` sees a task that ran on another carrier finish.** A loop that
  only asked `f.isAlive()` never let its thread file the result a peer carrier
  had posted back, so the task read as alive forever. The peek now reads a
  posted result as finished.

- **`sleep` in `main` runs the tasks `main` is waiting on.** On a single
  carrier (`AXLE_CARRIERS=1`), a `main` that polled a flag set by its tasks
  between `sleep` calls held those tasks for the whole sleep, and looped
  forever. A plain frame whose thread carries tasks now runs them through the
  pause; a program with no tasks still sleeps the thread.

- **A `spawn` from a `Thread::run` body runs without being awaited.** Once the
  carrier pool was up, a task spawned from a thread outside it was kept on that
  thread and ran only if the body later waited on something — never, if the
  body returned first. It now goes to the pool like any other `spawn`, and its
  result comes back to the thread that spawned it.

- **`await Async::sleep(0)` in a loop no longer grows memory.** Every timer
  consumed without the loop going idle stayed in an index for the life of the
  thread.

- **A task's `sleep` lasts what it asks on Windows.** A timer a task waited on
  ended on the scheduler's tick, about 15.6 ms, however short it was; a
  deadline within one tick is now slept at the clock's resolution.

- **`spawn` followed at once by `await` no longer waits for another carrier.**
  The awaiting carrier now takes back a task no other carrier has started and
  runs it itself, instead of idling until a peer or a 2 ms grace came round.
  Spawning many tasks also reuses their stacks across carriers rather than
  mapping a fresh stack for each task past the eighth.

- **`while (f.isAlive()) { … }` sees the task finish at `-O2`.** The optimiser
  treated the liveness check as a value nothing in the loop could change, asked
  it once before the loop, and the loop spun forever on that first answer. The
  check is now asked on every turn, at every optimisation level.

- **`ServerSocket.close()` ends every blocking `accept()` and releases the
  port.** With two or more tasks in `accept()` on one listener, a connection
  woke all of them and only one took it; the others went to sleep inside the
  system's own accept, where the close never reached them. Those tasks never
  returned, the closed listener kept its port, and it went on accepting the
  next client to dial it. Every waiting `accept()` now ends with an
  `IOException` within a few tens of milliseconds of the close, and the port is
  free once they have.

- **A `close()` racing an `acceptAsync()` or `readAsync()` no longer hangs
  it.** A sibling task closing the socket while the other was just starting
  its wait — on a carrier that had never waited on a socket before — could be
  missed, and the `await` then waited for good on a socket that would never
  report anything again. The close now always reaches it, and the `await`
  raises `IOException`.

- **`let f : Future<Socket> = srv.acceptAsync();` compiles.** The future
  `acceptAsync()` returns was refused under its own declared type, with an
  error naming `Future<Socket*>` — an internal spelling no program writes.

- **`Socket.getInetAddress()` answers the peer's address.** A socket
  connected to `"localhost"` answered `"localhost"`; it now answers the
  address the connection reached, such as `"127.0.0.1"`, as documented. An
  unconnected socket still answers the host it was given.

- **`ReadWriteLock.readUnlock()` from a task holding no read lock throws.** It
  used to release another task's read hold silently, after which a writer could
  take the lock while that task was still reading. It now throws the declared
  `IllegalStateException` and leaves every hold in place.
- **A null concurrency handle raises only the class the method declares.**
  `ReentrantLock.lock()`, `ReadWriteLock.readLock()` / `writeLock()` and
  `CountDownLatch.countDown()` raised an undeclared `IOException` on a null
  handle, which surfaced later at an unrelated call; they now raise nothing and
  the paired `unlock()` / `readUnlock()` / `writeUnlock()` throws
  `IllegalStateException`. `CountDownLatch.waitFor()` /
  `waitForWithTimeout()`, `Semaphore.acquire()` and the channels' `send()` /
  `receive()` raise their declared `InterruptedException` instead of
  `IOException`.

- **A block ending in a `void` call no longer frees what the call reads.** The
  call ran after the block's scope-exit releases, so an argument holding a raw
  address into a buffer the block owned — `addrAsPtr(bufferAddr(buf))` — pointed
  at freed memory. Every plain-TCP write of an HTTP request or response went
  through such a block and could send garbage or crash. The call now runs
  before the releases.

- **`Async::all` releases the values it discards.** When one child of a join
  threw, the values the other children had produced were leaked — the awaiter
  receives the exception, and nothing else held them. The same values leaked
  when a `.timeout(ms)` cancelled the join while it waited, and the children it
  had not collected yet were left running with nobody to consume them. A
  discarded value is now destructed exactly once, and a cancelled join cancels
  the children it had not reached.

- **A join cancelled by `.timeout(ms)` frees the state it owns.**
  `Async::all(…)` returns a real `Future<T[]>`, and a deadline that expires is
  the one path that cancels it before it finishes: the cancel walks the frame's
  teardown descriptor, and the join frame was built with none — so the
  collector box, the results it had gathered, a stashed exception from a
  failed child and the buffer holding the children were all left allocated,
  once per timed-out join. The join frame now names its collector as the slot
  it owns, and the teardown drops the collector with the children, values and
  exception it holds. A join that completes normally reclaims the collector
  itself and frees nothing twice.

- **A coroutine awaiting a handle that no longer exists raises instead of
  spinning.** A handle already consumed, or one from another thread's table,
  read as "not ready" forever, so the machine that awaited it re-polled every
  round and never reached the `IllegalStateException` its consume raises.

- **An async socket operation the event queue refuses no longer strands the
  others on the same socket.** When a second operation joined a socket the
  queue had silently dropped, the operation already waiting there was left
  pending with no event able to wake it; it is now settled with an
  `IllegalStateException`, as a refused re-arm already did.

- **An `async fn` that awaits another handle resumes instead of hanging.**
  The re-entry guard an `async fn` plants before each `await` asked the
  *liveness* question — "is this handle still owed a result?" — where it needed
  the *readiness* one, "would consuming it block?". The two are the same
  answer everywhere except on a handle the thread's table no longer holds, and
  the guard's answer there is what keeps a pending dependency pending. Asked
  the wrong way the guard inverted: a dependency that had already settled read
  as not-ready and the machine yielded, so the state machine never advanced
  again and the program hung with the work already done. An `async fn`
  awaiting a `Future<T>`, an `Async::sleep`, or a `spawn`ed task through a
  suspension was affected; `t.isAlive()` is unchanged and still answers the
  liveness question, which is why the two are now separate operations rather
  than one.

- **Two waits on one handle no longer lose each other.** When a second
  `acceptAsync` / `readAsync` — or an accept racing a connect — started on a
  socket that already carried one, the registration named only one of the two:
  the earlier wait stayed armed but unnamed, and a wait that settled tore the
  registration down under its neighbour. Either way the survivor was never
  woken again, and the program hung on a handle that was plainly ready.
  Whatever is ready now wakes **every** wait parked on the handle, and a wait
  that settles takes only its own key with it.

- **Closing a socket releases the readiness registration it carried.** A socket
  that had an `acceptAsync`, `connectAsync`, `readAsync` or `writeAsync` parked
  on it kept that registration in the event queue past `close()`. The queue
  went on holding a descriptor that no longer existed, so the loop stopped
  sleeping on its timers and waited out its full park every round instead — a
  spin rather than a hang, because a park is bounded. On a platform that
  recycles handles, the stale registration could also fire for a *different*
  socket that landed on the same handle number. The socket now drops its
  registration in the same step that releases the descriptor, whichever
  thread closes it. An `acceptAsync` or `readAsync` still parked on it when
  that happens ends with an `IOException` at its `await` rather than waiting
  for a wake-up that can no longer come.

- **`Process.isAlive()` answers while another thread waits in `waitFor()`.**
  `waitFor()` held the process's lock for as long as the child ran, so an
  `isAlive()` or a `pid` read from a second thread waited for the child to
  exit and then answered `false`. The wait now runs without the lock, and the
  process reads as alive until it has been reaped.

- **`Socket.close()` ends a read or a write another task is blocked in.** A
  `SocketInputStream.readInto` — and every read built on it — or a
  `SocketOutputStream.writeFrom` held the socket's lock for as long as it waited
  in the kernel, so a `close()` from another task or thread waited for it:
  until bytes arrived, the peer closed, or the `setTimeoutMillis` deadline
  fired, and for ever on a silent peer with no deadline. The close now returns at once. A
  blocked read ends as end of stream (`0`) on every platform, and a blocked
  write ends with an `IOException` — except on Windows when the write is
  already inside the kernel with more bytes than the peer's buffer can take,
  where it still waits for the peer to drain or for the deadline.

## [0.15.0] - 2026-10-07 — `@inline` replaces `inline`, `@target` on C blocks and non-raising `ArrayList` accessors

### Breaking

- **The `inline` keyword is gone.** `inline fn f()` no longer parses: the
  compiler already folds small bodies on its own and keeps a `@heat(cold)`
  function out of line, and the manual force was the one request it could not
  weigh. Migration: drop the keyword, or write `@inline(always)` above the
  function to keep the force; `@inline(never)` keeps one out of line. The
  `E0001` now refuses `@inline(always)` beside `@heat(cold)`.

- **`ArrayList.set` no longer raises and no longer hands back the displaced
  value.** `set(i, v)` answered with the element it replaced, and raised
  `IndexOutOfBoundsException` when `i` was outside `[0, size)`. It returns
  `bool` — `false`, and nothing written, for an out-of-range index — which is
  the shape a caller that only wants to know whether the write landed can use
  without a `try`. Migration: a caller that wants the displaced value, or the
  attestation a throw carries, writes `replace(i, v)`, whose contract is the
  old one unchanged.

### Added

- **`@inline(always | never)` decides a function's inlining.** `always` folds the
  body into every caller whatever its size; `never` keeps it a call. A function
  on a call cycle or using the arena keeps an inlining hint instead of the
  fold, and `@inline(always)` beside `@heat(cold)` is refused (`E0001`).

- **`@target` on an `extern "C" from "…"` block.** `@target` written before the
  block selects the whole block — its functions and its library. It is the only
  annotation a block admits: any other one there, `@link(symbol = …)`
  included, is **E0012**, and goes on the member it describes. A library that
  exists on one platform only is imported once, under the target that has it,
  and the other targets' link lines never name it:

  ```axle
  @target(os = windows)
  extern "C" from "winmm" { fn timeBeginPeriod(ms : i32) : i32; }
  ```

  It used to be a parse error (`expected 'fn', found 'from'`). A member's own
  `@target` narrows the block's: it is selected where both hold. `axle fmt`
  keeps the annotation on the block, and a library imported under two targets
  stays two blocks. A block whose every declaration another target drops — an
  empty block included — no longer puts its library on the link line.

- **`ArrayList`'s accessors answer an out-of-range index with a value.**
  `getOrDefault(i, default)` returns the default rather than raising,
  `getUnchecked(i)` and `setUnchecked(i, v)` are the named proven path whose
  caller answers for `0 <= i < size`, and `replace(i, v)` returns the element it
  displaced while keeping the throw. `get(i)` stays `T | null`.

### Changed

- **No exception poll after a call that can no longer raise.** A function that
  declares `! E` but whose faulting calls were proven in bounds is no longer
  polled by its callers after every call.

- **Fresh buffers filled by a counted `while` skip the zeroing.** `let a = T[N];
  let i = 0; while (i < N) { a[i] = …; i = i + 1 }` allocates without a
  `calloc`, as the `for … of` form already did.

- **Hover and signature help spell a stdlib method with its class.** A hover on
  `pb.start(…)` reads `fn ProcessBuilder.start(…)` rather than `fn start(…)`,
  the form a method you declare yourself already shows. The stub behind it is
  the compiler's, and it now carries the qualified key the tooling resolves;
  the member it is compared by is available as `HirFunction::member_name`.

- **A `Shared<T>` alias that only names the value costs nothing.** A binding that
  aliases a `Shared<T>` declared **earlier**, is never re-pointed, and is read
  exactly once through a field — the shape of a throwaway name, `let alias =
  cur; … alias.value` — takes no reference count of its own: the source keeps
  the object alive for as long as the alias can reach it, so the retain and the
  release cancel and both are dropped. The benchmark that exercises it
  (`shared_rc_micro`) emits three reference-count operations per turn where it
  emitted five, and one release site for the object where it emitted two. Any
  use that hands the share on — a second read, an argument, a `return`, a
  `Shared::try_unwrap` or `downgrade`, re-pointing either name — keeps the full
  pair. No wall-clock comparison is quoted: the two halves of that benchmark are
  separately priced, and the copy-elimination this reports is not the same
  quantity as the allocation it sits on.

- **A capacity that arrives as a constructor argument folds when every
  construction site agrees.** `field_len` derives a field's element count from
  the writes to it, and a write inside the constructor that sized its buffer
  from one of the constructor's own parameters was refused outright: the value
  is not in the body but at the construction sites. It now folds when **every**
  `new C(…)` in the program passes the same compile-time constant — the count
  is then a property of the class however it was spelled — so the accesses stop
  loading the buffer header and one constant-length guard covers a row of
  same-length buffers. A single site passing a runtime value, or two sites that
  disagree, keeps the field as it was.

### Fixed

- **An array whose element is a composite is aligned to that element's ABI
  alignment.** The alignment was derived from the element's byte count: right
  for every primitive, whose alignment equals its size, and wrong for a
  composite — three `i32` fields are twelve bytes and four-aligned, and the
  buffer claimed `align 1`. That cost the allocation, every `memset` and
  `memcpy` through it and every load or store LLVM could otherwise widen, and
  it handed LLVM a non-power-of-two operand its intrinsics reject.

- **`--alloc-stats` always prints its tally.** A program whose allocations all
  happen inside the runtime — `Shared<T>` objects — printed
  nothing, which read as a flag that did nothing. It now prints its
  `axle-alloc-stats:` lines with `allocs=0`. What the runtime allocates
  internally is still not counted; the
  [Memory placement](docs/public/optimisations/memory-placement.md#counting-what-actually-ran)
  page lists what is.

- **An arena past 65 535 chunks or big allocations stops with an out-of-memory
  error.** The mark that a rewind returns to names each count in 16 bits, so a
  larger table made the rewind free storage that predated the mark.

- **`fn main(args : string[])` says what is wrong with it.** It was reported as
  "no `main` function defined"; the diagnostic now names the signature and
  points at `process::argc()` / `process::argAt(i)` for the command line.

- **One diagnostic for one unknown name.** A call to a function that does not
  resolve (a stdlib function used without its `use`) no longer adds "Type
  mismatch: declared …, initializer is void" beside the real error.

- **A `string` rebuilt in a loop no longer leaks every intermediate.**
  `s = s + x` allocated a new buffer at each step and never released the one it
  replaced, so a loop growing a string kept every version of it alive — a
  program building a few-kilobyte string a few thousand times ran out of
  memory. Each step now releases the value it replaces, and the last one is
  released at the end of its scope; returned, it is released by the caller.
  This covers a local that is only ever given a literal, a concatenation or a
  call returning a new string, and whose value is only read to be copied,
  compared or passed to a built-in, or returned; any other use keeps the
  previous behaviour.

- **The Windows release compiles its standard library for Windows.** The
  shipped Windows compiler is built on a Linux machine, and its embedded
  standard library and runtime were compiled for that machine: every build
  printed `Linking two modules of different target triples` warnings, and
  every `@target(os = …)` declaration in the standard library took its Linux
  arm — `std::sys::process::pid()` failed to link with
  `undefined symbol: getpid`. Both are now compiled for the platform the
  compiler itself is built for.

## [0.14.1] - 2026-09-29 — Field handoff refused, atomic `compareAndSet` and `swap`, and link-line fixes

### Breaking

- **Handing a field's value to someone else is refused.** `new Wrapper(h.buf)`
  and `w2.w = h.buf` give `h.buf`'s buffer to a new owner, whose teardown frees
  it — but `h` still releases its own field, so the block is freed twice. The
  ownership walk charged the whole binding `h` and reported only a later *read*
  of `h`, so a program that never reads `h` again compiled and freed twice at
  exit. The transfer is now charged to the **field** the value came from, and a
  field whose value left and was never put back is refused with **E0502**, at
  the span of the transfer. Refill the field (`h.buf = malloc<i8>(n)`), or read
  the buffer back through the object (`w.w[0]`). Reading a field after a
  transfer remains **E0501**.

  The refusal applies wherever the object is torn down, not only at the end of
  the function: at the end of the block that declared it (`if`, `try`,
  `synchronized`, a `match` arm), at the end of each loop turn, and at a
  `return` — including a `return` inside a branch that never rejoins the code
  after it. A field is identified by its whole path: `p.l.buf` and `p.r.buf`
  are two places, so handing both on and refilling both compiles, while
  refilling one does not answer for the other. A field reached through an array
  element (`arr[i].buf`) or more than four fields deep is not tracked.

- **`BufferedReader.readLine` and `hasMoreLines` take `mut self`.** The reader
  now advances a cursor over its own block, so both calls write to it. A method
  that reads lines through a reader it holds as a field must declare its
  receiver `mut self`; through a read-only `self` the call is refused with
  **E0283**. A local reader is unaffected.

### Added

- **`compareAndSet` and `swap` on `AtomicI32` and `AtomicI64`.** Only
  `AtomicBoolean` had a compare-and-swap, so a counter could be incremented
  atomically but not advanced conditionally — a lock-free publish, a
  once-only initialisation or a drain-and-replace had no primitives. Both
  widths now carry the pair, matching the boolean's signature:
  `compareAndSet(expected, update) : bool` stores `update` only when the
  witnessed value equals `expected`, and `swap(newValue) : T` stores and
  returns what it replaced.

### Changed

- **`BufferedReader.readLine` reads a block at a time, not a byte at a time.**
  The reader scanned its input with one `fgetc` per byte, and `fgetc` blocks in
  the kernel on a pipe or a terminal — so a line cost one crossing per byte it
  held, and a line read from a pipe was the slowest thing in a program that
  otherwise did no I/O. The reader now owns a 4 KiB block, refills it with
  `fread` and scans it in memory: one call per block, and a block serves every
  line that fits in it. `hasMoreLines` checks its pending buffer in memory, so
  the `ungetc` pushback it needed is gone; a lone `\r` not followed by `\n` is
  still line content, as before. `Stream.toString` no longer builds an
  intermediate array — the backing store goes to the seam, which copies — and
  the two in-memory input streams measure their `(offset, len)` window with the
  same bounds check the file streams use, so a window that runs past the buffer
  raises instead of silently reading past it.

### Fixed

- **A trait call in a function nothing calls no longer stops the back end.**
  The box that carries a value type into a trait-typed slot was synthesised only
  where a coercion asked for one, so a program that declares the pair
  (`struct Rect : Area`) but never converts a `Rect` into an `Area` had no
  dispatch row for it — while the back end still lowered every body calling
  `a.area()`, `fn total(a : Area)` included, and gave up with
  `HirCallTarget::TraitMethod reached codegen with an empty dispatch table`. The
  box is now minted for every declared `(trait, value)` pair, so the row is a
  fact about the program's types rather than about which conversions happen to
  be reachable. A declaration box holds no object until a coercion site
  allocates one, so a program with no such site runs exactly as before.

- **The integer atomics wrap at their bounds, like the rest of Axle's integer
  arithmetic.** `incrementAndGet`, `decrementAndGet` and `addAndGet` on
  `AtomicI32` / `AtomicI64` computed the value they return with a checked add,
  so a counter at `MAX` aborted the program in a toolchain built from source in
  debug; they now return the wrapped value the atomic already holds.

- **A library named twice is linked once.** A library listed under `[link]` in
  `axle.toml` and also named by an `extern "C" from "…"` block reached the link
  line — and the DLL copy beside the binary — twice. Each name now appears once,
  at its first position.

- **A crate's own `extern "C" from "…"` block now reaches the link line.**
  The block names the library its symbols come from so that a file of Win32
  bindings stops leaving the name to `axle.toml`. A project with **no
  dependency** lost that answer: the driver took its own branch there, and
  that branch never handed the parsed libraries to the linker, so
  `extern "C" from "winmm" { … }` in the program's own source failed with
  `undefined symbol` until the manifest repeated the name under `[link]`.
  The same block in a dependency — and the same file in a multi-crate
  workspace — was unaffected, which is why the workaround went into
  `axle.toml` instead of into a report.

- **`axle fmt` keeps a member's doc block above the member.** A class field may
  end on a comma, and the walk that finds the next member's declaration keyword
  only knew a `;`, a `{` and a `}` as terminators — so it started at the field
  above and swept the doc block written between them into the method's own
  sequence, which re-emitted it *inside* the body it documents. Running
  `axle fmt` on a class whose field is followed by a documented method moved
  the comment; it no longer does.

- **`E0292` names the machine running the compiler, not the target.** The error
  for a `@vectorize(width: N)` wider than the CPU can execute described the
  ceiling as the *target's* maximum lane count and told the reader to pass a
  `--target` whose feature set covered the width. The cap is read from the
  machine compiling the program — `--target` names the output and does not move
  it — so the hint pointed at a flag that could not help. The message and the
  hint now say which machine the ceiling comes from.

- **A trait-typed parameter no longer escapes the pointer count that grants
  `noalias`.** The structural attribute was granted on a count that named every
  pointer parameter *except* one of trait type, so a function taking one pointer
  and one trait reference read as if a single pointer reached it. LLVM was then
  free to assume the two could not overlap, and a call passing the same object
  for both could be miscompiled. The count now names every parameter whose ABI
  carries a pointer.

- **An index window wider than `u64::MAX` no longer reads as in-bounds.** The
  check was computed in the width of the bound, so a bound above the maximum
  truncated and the collection's own length appeared to cover it — the bounds
  check was dropped on a program that could index past the end. That index is
  now refused with **E0293** instead of compiled.

- **Three refused programs now say what is wrong, where.** Each of these was
  caught by the back end rather than the type checker, so the report carried no
  source location — and one leaked an internal `TypeId` into the message:

  - `super(...)` in a class that declares no base, and `super(...)` where no
    class up the base chain declares a constructor (only a constructor
    *written* on a class is reachable; the compiler synthesises none). Now
    **E0040** and **E0041**, at the `super(...)` span.
  - `Shared::wrap(x)` / `Shared::try_unwrap(s)` on a payload that is not a class
    — the transition copies an object's fields behind a refcount header, and a
    primitive has none. Now **E0039**, at the call span.

## [0.14.0] - 2026-09-28 — Strict annotations (`@float`, `@link`, `@layout`), shareable arrays, integer SIMD kernels and `axle bench` across compilers

### Breaking

- **The floating-point mode is written `@float(fast)` / `@float(strict)`.**
  `@fast` and `@strict` were two annotations answering one question, so nothing
  in their form kept a function from carrying both. They are now the values of
  one annotation, `@float(…)`, beside `@float(contract)` for the default mode;
  two different values on one function are refused (`E0001`), and a word
  `@float` does not have is refused with the closest one suggested (`E0011`).
  Migration: `@fast` → `@float(fast)`, `@strict` → `@float(strict)` — the
  compiler names the replacement on each old spelling.

- **A native symbol is named with `@link(symbol = "…")`.** `@link` gathers what
  binds a declaration to the world outside the program as named, optional
  fields; `symbol` is the first. A field it does not have is refused with the
  closest one suggested (`E0011`); a `@link` that names nothing, a positional
  value or a field written twice is `E0001`. Migration: `@link_name("write")` →
  `@link(symbol = "write")` — the compiler points `@link_name` at `@link`.

- **Record padding is refused with `@layout(packed)`.** `packed` is a value of
  the record's layout, not an annotation of its own. Migration: `@packed` →
  `@layout(packed)` — the compiler names the replacement.

- **An annotation where it does not apply is an error (`E0012`).** Each
  annotation concerns some sites only — `@layout` a class or a struct, `@link`
  a function, `@float` / `@heat` a function or a method, `@upsert` a method,
  `@derive` a class, `@target` any declaration or method — and elsewhere
  nothing read it: `@derive` on a struct, `@layout(packed)` on a function or
  `@link` on a method compiled as if absent. It is now refused, naming where
  the annotation applies. `@target` on a field moves from `E0757` to `E0012`.
  Migration: move the annotation onto the declaration it names, or remove it.

- **A second `@target` or `@upsert` on one declaration is an error
  (`E0001`).** Only the first `@target` was read, so
  `@target(os = linux) @target(arch = x86_64)` compiled on Linux for every
  architecture — and
  of two `@upsert`, only the last. Migration: merge them into one
  (`@target(os = linux, arch = x86_64)`). `@derive` may still be written
  several times.

- **An unknown declaration annotation is an error (`E0011`).** `@fastmath` on a
  function compiled and did nothing, reading exactly like an honoured mode.
  A name outside `@target`, `@link`, `@float`, `@heat`, `@layout`, `@upsert`
  and `@derive` is now refused, with the closest known name
  suggested when one is a plausible typo away. Migration: correct or remove the
  annotation.

- **An annotation with nothing to attach to is a parse error.** An `@name`
  written before a `constructor`, a `drop`, a `when` block or a trait member
  was parsed and thrown away. It is now refused where it is written. Migration:
  delete it, or move it onto the method or field it was meant for.

- **A lambda that repeats a parameter name is an error (`E0003`).**
  `(x : i32, x : i32) => x` let the second `x` shadow the first; it now reports
  the same error a function signature does. Migration: rename one of the two.

- **An unknown key inside a known `axle.toml` table is an error.** A typo such
  as `whe` for `when` in a `[port.*]` table, or `max_line_with` in `[fmt]`, was
  ignored — a port then applied on every target, a formatting rule never fired.
  `[package]`, `[workspace]`, `[link]`, `[fmt]`, `[port.*]` and `when` now refuse
  a key they do not know, naming it and its line. A whole table the compiler
  does not know is still accepted. Migration: correct or remove the named key.

- **A dependency is seen through its `src/lib.axle`.** A project with both a
  `src/main.axle` and a `src/lib.axle` still builds its program, but a project
  that depends on it now sees its library — what `lib.axle` declares and
  re-exports — instead of only what the program's `main` happens to reach. An
  item the program stopped calling no longer vanishes from its dependents with
  an `E0036`, and one package can hold a program and the library its tests
  import. Every crate but the one being built is read this way — a workspace
  member included — whatever order `[members]` lists them in — unless its
  manifest names its `entry` or `kind`, which stays the root it is seen through.
  Migration: an item a dependent uses and only `main.axle` reached is declared
  in, or re-exported from, `lib.axle`; a dependent naming it otherwise gets
  `E0036`.

- **Two ways to give an object a second owner are refused.** Both compiled, and
  freed the same object twice at teardown (`STATUS_HEAP_CORRUPTION` on Windows):
  - a field of a class or array type read out of a borrowed parameter and
    stored into a field — `self.store = m.store` — is `E0513`, like storing
    `m` itself. Returning it (a getter) stays legal;
  - a field of `self` handed to a new owner — `new Holder(self.store)` into an
    `own` parameter, `other.f = self.store`, directly or through a local bound
    to the field — is `E0765`: `self` still releases it at its own teardown.
  Migration: create the value where it is to live, give each owner its own, or
  share it as a `Shared<T>`.

### Added

- **Arrays can be shared.** `Shared::wrap(malloc<i32>(n))` allocates the array
  in the shared tier; `s[i]`, `s[i] = v` and `s.length` work through the
  handle, which is passed and stored like any `Shared<T>`, and the last owner
  frees the buffer. The elements must own nothing nor hold a SIMD vector wider
  than 16 bytes, and the allocation is written inside the call (`E0766`).

- **A `Shared<T>` handle calls its object's methods.** `s.getVox(i)` and
  `s.setVox(i, v)` on a `Shared<VoxStore>` call `VoxStore`'s own `self` /
  `mut self` methods, as field access already did. An `own self` method stays
  out of reach (`E0504`): a handle lends its object, it cannot give it away.

- **`@heat(cold)` declares a function rarely run.** It is never inlined,
  whatever its size, and reaches LLVM marked `cold`, so the branch that calls it
  is laid out as the unlikely one and stays off the hot loop's code. A function
  whose every path throws was already treated this way; `@heat(cold)` says it
  for one that returns — an error report, a slow fallback, a rare resize. On an
  `inline fn` it contradicts the keyword and is refused (`E0001`).

- **Word access into a byte buffer.** `getU16LE` / `getU16BE` / `getU32LE` /
  `getU32BE` / `getU64LE` / `getU64BE` read an unsigned word at a byte index of
  a `u8[]` or `i8[]`, in the byte order named; `setU16LE` … `setU64BE` write one.
  Each checks that the whole word lies in the buffer, and compiles to one load or
  store plus a byte swap when the order is not the machine's. The `…Unchecked`
  forms skip the check inside `unsafe { }`. The buffer must be a variable or a
  field (`E0763`).

- **`_` may name more than one parameter.** `fn f(_ : i32, _ : i32)` was a
  duplicate-name error. `_` marks a parameter the body does not read: it keeps
  its slot, binds no name, and may repeat — in functions, methods and lambdas.
  An exported function's C header leaves such a parameter unnamed.

- **Integer SIMD kernels.** Vectors gain the operations an integer image or
  codec kernel is written in:
  - lane conversions — `T.convert(v)` (widen by the source's signedness, or
    keep the low bits), `T.saturate(v)` (narrow with clamping: the pack back to
    8 or 16 bits) and `T.reinterpret(v)` (the same bits as another shape);
  - `a.shuffle(b, indices)` over two vectors, and a `shuffle` whose index count
    sets the result width — split, join and interleave vectors;
  - `laneMin`, `laneMax`, `abs`, `addSaturating`, `subSaturating`, `mulHigh`
    (the high half of each product), `dotPairs` (adjacent products summed at
    twice the width), `leadingZeros` and `popcount`, lane by lane;
  - `v.storeCompressed(buf, i, mask)`, which writes only the selected lanes,
    packed;
  - `movemask` on a 64-lane vector, answering an `i64`.

  On x86 each maps to one instruction where one exists — `dotPairs` on `i16`
  lanes is `pmaddwd`, `mulHigh` is `pmulhw` / `pmulhuw`, `saturate` a
  saturating pack — and every target computes the same values.

- **`axle bench` compares compilers and takes its sources from anywhere.**
  `--baseline <axle>` also builds the input with another `axle` binary and
  reports, per `-O` level, the speed ratio with its 95 % interval — or "not
  significant" when the two cannot be told apart. `--cpp-source` /
  `--rust-source` name the comparison sources wherever they are, instead of
  requiring `<stem>.cpp` / `<stem>.rs` beside the input. `--build-once` builds
  each variant once; `--no-compile-timing` also leaves compile times out.
  `--pin` runs the measured programs on one core at raised priority.

### Changed

- **`axle bench` interleaves its measurements.** Every variant is built first,
  then all of them run in rounds — one run of each per round, the starting
  variant rotating — so a drift of the machine is spread over every variant
  instead of reading as a difference between two of them. Times are shown as
  median ± median absolute deviation, which one interrupted run cannot move;
  the table layout is unchanged. The JSON report is `schema_version` 2: each
  `Stats` gains `mad_ms` and `median_ci95_ms`, `compile` is absent under
  `--no-compile-timing`, and a `comparisons` array carries the `--baseline`
  verdicts.

- **`axle build` is faster, and uses less memory, on every program.** The
  stdlib is folded into a program by need: only the stdlib bodies the program
  reaches are read, where the whole stdlib was parsed and then discarded on
  every build. The relational bounds analysis runs its solver without
  recomputing nodes whose inputs did not change and over a cheaper
  representation of its constraint store. Measured with `-O3 -v` on the 45
  programs of `tests/bench` (Windows, x86-64): total compile time 4.6 s → 2.7 s;
  the fixed IR-preparation cost ~37 ms → ~4 ms per build (and its memory growth
  ~18 MB → ~4 MB); the relational analysis on collection-heavy programs
  25–60 ms → 7–16 ms. The produced executables hold the same code and data; only
  the numeric suffixes of private names can differ — in `--emit=llvm` text, and
  in the local symbols of an unstripped binary.

- **Reading a top-level numeric `const` is no longer a memory access.** A
  helper built over named constants — a colour transform, a forward DCT — now
  carries the sharpest memory attribute the optimiser can use, which lets it
  hoist, fold and reorder across the call.

- **A counted loop keeps its hoisted bounds check when it calls a function that
  only reads.** Hoisting replaces the per-iteration bounds check with one check
  before the loop, and needs to know nothing in the body can move or free the
  array. A call no longer disqualifies the loop when the callee provably writes
  no memory and frees nothing — including a callee that reads its arguments'
  fields, and one whose body chooses a value with a conditional expression
  (`x < 0 ? -x : x`), which is now recognised as pure.

- **Bounds-check hoisting reaches an array through a chain of fields**
  (`rows.luma.samples[i]`). A shared object anywhere in the chain, or a body
  that rebinds any link of it, keeps the per-iteration guard.

- **Bounds-check hoisting reads the indices real loops write.** A counted loop
  now checks each group of accesses to an array once, before the loop, when the
  index is any sum of the loop counters times literals plus values the loop does
  not change: `arr[base + k * i]`, `arr[n - 1 - i]`, `samples[(y * 8 + x) * 16 +
  lane]` across a nest of loops (checked once for the whole nest), a cursor
  stepped once per iteration (`px[source]`, `px[source + 1]`, `px[source + 2]`
  with `source += 3` — one check for the three), `out[pos++] = v`, a local
  computed afresh each iteration (`let at = first + lane * 64`), and
  `getU32LE(buf, i * 4)`. `while` and C-style `for` loops qualify, including
  ones stepping by more than one. An access under a condition is covered only
  when it stays within the range the unconditional ones reach.

- **Every function is `nounwind`.** A function that may throw lost the
  attribute, although an Axle throw returns rather than unwinding; the optimiser
  now treats every call as unable to unwind.

- **Purity composes across calls.** A function whose only calls are to
  functions that write no memory is itself recognised as not writing memory, so
  a chain of small pure helpers keeps the strongest attribute at every level.

- **Small functions called from many places are no longer always inlined.** A
  body of nine to sixteen statements that folding into every caller would grow
  the program by more than a fixed budget is now suggested for inlining rather
  than forced, so a helper used from dozens of sites does not multiply a
  program's size. Bodies of eight statements or fewer, and every `inline fn`,
  are still always inlined.

- **A small function's heavy branch is kept out of line.** A method such as a
  buffer's `reserve` — a capacity test, then an allocation and a copy loop when
  it fails — is split: the test is inlined into every caller, the growth path
  becomes one shared function the optimiser does not fold back. A function that
  calls such a method in many places no longer carries a copy of the growth path
  at each one.

- **A copy loop into a freshly allocated array is one block copy** even when
  the two lengths are only known at run time (`grown[i] = self.bytes[i]`). The
  range is checked once, before copying, and a copy that would have gone out of
  bounds stops the program exactly as the loop did.

- **An index addition covered by a hoisted bounds check is marked as not
  overflowing** when the signs of its operands prove it, which lets the
  optimiser see `px[source]`, `px[source + 1]`, `px[source + 2]` as consecutive
  and load them together. The hoisted check itself is computed in 64-bit
  arithmetic whenever the values it combines fit.

- **An accessor method returning a plain struct of reads is opened at its call
  site** (`table.at(p)` returning three fields' elements), so the loop around
  the call sees the reads as its own and checks their bounds once.

- **A word store into a byte buffer no longer forces the fields around it to be
  reloaded.** The access now tells the optimiser it touches only the buffer's
  bytes, so a writer's cursor and accumulator stay in registers across it.

- **A `Shared<T>` parameter that every caller passes a fresh or proven value
  drops its null test** on each reference-count operation.

- **`std::core::bits::byteSwap32` is one instruction.**

- **A loop bounded by a `const` vectorises like one bounded by a literal.**
  `for (i of 0..N)` with `const N : i32 = 64;` stayed scalar where
  `for (i of 0..64)` became vector code.

- **Importing `libc_malloc` no longer weakens every allocation.** The binding
  and the compiler's own allocations share one declaration of `malloc`, and it
  now always carries the allocator attributes (`noalias`, `allocsize`, the
  allocation family) that let the optimiser reason about fresh memory — the
  import had stripped them from every allocation in the program.

- **`inline fn` now forces inlining.** The keyword emitted `inlinehint`, which
  the optimiser's cost model may decline; it now emits `alwaysinline`. A
  function on a call cycle and a body that uses the arena keep `inlinehint`,
  the strongest claim either can take. On an image-compression benchmark at
  `-O3`, with byte-identical output, this cut the run time by 8.6 %.

### Fixed

- **A grow whose copy runs past the old buffer still aborts.** A hand-written
  grow (`let old = self.data; self.data = malloc<T>(n); while (i < len) …`)
  is folded into one `realloc`; when the copy's accesses were bounds-checked,
  the fold dropped the check and read past the old block. The check is now
  kept, in front of the `realloc`.

- **`own` on a `Shared<T>` parameter co-owns instead of moving.** Handing the
  same `Shared` local to two `own` parameters was refused as a use after move
  (`E0501`), and a `Shared` field of `self` handed on as a move out of `self`
  (`E0765`), though each owner raises the count and the handle stays live —
  the pattern the `Shared<T>` guide itself shows. Both compile now.

- **A binding that contradicts a runtime symbol points at itself (`E0764`).**
  `@link(symbol = "malloc") extern "C" fn m(n : i32) : ptr;` passed sema and
  failed in codegen with an internal error and no position, reading like a
  compiler bug. The symbols the runtime declares (`malloc`, `free`, `memcpy`,
  …) are now checked at the declaration — a binding's or an export's — naming
  the parameter or return that
  differs.

- **A `u32` range past `i32::MAX` runs.** `for (i of 0 as u32..n)` compared its
  header signed, so an `n` above `2147483647` read negative and the loop ran
  no iteration, silently. A range whose bounds are of an unsigned type now
  compares unsigned.

- **`--emit asm` and `--emit object` honour `--target-cpu`.** At `-O2` and
  above they wrote the artefact through a machine rebuilt for the host, whose
  features every function borrowed when only a CPU was named — so
  `--target-cpu x86-64-v3` on an AVX-512 machine produced AVX-512 code that
  faults on an AVX2 CPU. They now write through the machine the optimiser ran
  on, as a linked build always did.

- **A `Shared<T>` local bound from an unwritten array slot no longer crashes
  when it is released.** `let x = cells[i]` over `malloc<Shared<Cell>>(n)`
  binds `x` to a null the slot was zeroed to. Taking the reference skipped the
  null, releasing it did not, and the program wrote below address zero at the
  end of `x`'s scope. Both now skip it — for a local bound from a slot, a call
  result, a parameter or a conditional expression, and for one captured by a
  closure.

- **A `Shared<T>` passed from or returned out of an unwritten slot no longer
  crashes at `-O2`.** `keep(cells[1])`, or `return cells[i]` from a helper,
  over `malloc<Shared<Cell>>(n)` hands a null across the call. The function
  was declared as never receiving or returning one, so the optimiser removed
  the null test its reference counting kept, and the release wrote below
  address zero. A `Shared<T>` parameter or result is now declared non-null
  only when every caller, or every returned value, is proven to hold an object.

- **An out-of-range index inside a small function reports it again at `-O2`.**
  `fn readAt(a : i32[], i : i64) : i32 { return a[i]; }` called with an index
  past the array read memory it does not own instead of stopping with
  `index out of bounds`: the function was declared as always returning, and a
  bounds check that ends the program contradicts that, so the optimiser deleted
  the check. The claim is no longer made; the optimiser infers it where no check
  can stop the program.

- **A loop that runs no iteration no longer aborts on an index it never forms.**
  `for (i of 2..n) { a[i] }` with `n == 2` on a one-element array reported
  `index 2 out of bounds for length 1`, although the loop reads nothing. The
  hoisted check now runs only when the range reaches a value, the same test the
  loop header makes.

- **A `while` loop stepping by more than one no longer aborts early.**
  `while (i < n) { a[i]; i = i + 3; }` visits only every third index, but the
  hoisted check asserted `n <= a.length` as if it visited all of them. The check
  now counts the iterations the step takes, and a loop whose step could carry
  its counter past the type's maximum keeps its per-iteration checks.

- **A `while` loop whose counter is narrower than its bound keeps its checks.**
  `let i : i8 = 0; while (i < n) { a[i]; i = i + 1; }` with `n` an `i32` of 200
  wraps `i` to `-128`; the hoisted check had let the negative index through
  unchecked. Such a loop now keeps every check, and reports the negative index.

- **An unsigned array index above the signed half of its width no longer
  traps.** `a[off]` with `off : u8 = 250` read the index as `-6` and reported it
  out of bounds; an index of an unsigned type is now widened as the unsigned
  value it is.

- **A loop containing a `synchronized` block keeps its bounds checks.** Another
  thread holding the monitor may resize a shared array between iterations.

- **`axle run file.axle` runs the program.** A single file went through
  LLVM's JIT, which cannot reach the runtime libraries every program calls
  into, and failed on its first `axle_*` symbol. It now builds a native binary
  in a temporary directory, as `axle run` already did for a project, runs it
  and exits with its code.

- **A loop no longer reads past an array that another reference shrank.**
  `for (i of 0..n) { t = t + a.samples[i]; b.samples = short; }` with `a` and
  `b` the same object checked `n` against the original length once, before
  the loop, and then read the shorter array without a check. A store to a
  field through any reference now keeps the per-iteration check on every
  array read through that field.

- **Two stdlib bindings of `strlen` in one program link.** `std::ffi::libc`
  binds `strlen` twice (over a `string` and over a `ptr`); importing both gave
  the second a renamed symbol the linker could not resolve.

## [0.13.3] - 2026-09-22 — Bitwise SIMD operators, vectorised element-wise stores and a long round of fixes

### Added

- **Bitwise and shift operators on integer SIMD vectors.** `&`, `|`, `^`, `~`,
  `<<`, `>>` and `>>>` — and `&=`, `|=`, `^=`, `<<=`, `>>=`, `>>>=` — work lane
  by lane on `i8x16`, `u32x8`, `i32x16` and every other integer-lane shape.
  - Both operands have the same shape, as for `+`; a shift count may also be a
    single scalar of the lane type, applied to every lane (`v >> 3`).
  - `>>` keeps the sign on signed lanes and shifts in zeros on unsigned ones;
    `>>>` always shifts in zeros.
  - A literal shift count outside `0..width` is a compile error.

- **Lane-wise ordered comparisons on SIMD vectors: `a.lt(b)` and `a.gt(b)`.**
  They return the same `-1` / `0` mask as `a.eq(b)`, ready for `select` and
  `movemask` — `i32x8.select(a.lt(b), a, b)` is a branch-free lane-wise minimum.
  Unsigned lanes compare unsigned, and a NaN lane compares false.

### Breaking

- **An array value no longer initialises a slot of a different static length.**
  `let a : i32[8] = i32[4](42);` was accepted, and failed afterwards in the
  backend with an internal codegen error — the slot is sized by its annotation
  while the value keeps its own length, and no store reconciles the two. It is
  now refused where the author wrote it, with **E0001**, naming the declared
  length and the initialiser's. The rule compares the *static* length only: a
  `T[N]` value still initialises a `T[]` slot and the reverse, the dynamic slot
  recording its length in the header its bounds check reads, and the element
  still takes the declared width, so `let a : i8[4] = i32[4](1)` is unchanged.
  A reassignment is answered by the same rule. Write the count the slot
  declares (`i32[8](42)`), or declare the slot as `i32[]`.

- **`@derive` on an `exception` is refused.** It synthesises the methods of a
  trait, and an exception may implement none, so the annotation was doing
  nothing an exception could use. Rejected at parse time, like any other
  malformed `@derive`. Drop it; if the behaviour is wanted, put the trait
  methods on a plain class and keep the exception as the thrown type.

- **`new LocalDateTime(millis)` takes the instant.** `LocalDateTime` is an
  ordinary class holding its epoch milliseconds, and its constructor takes
  them. A bare `new LocalDateTime()` no longer compiles: write
  `new LocalDateTime(0)`, or use `LocalDateTime::fromMillis(ms)`, which is
  unchanged along with every other method.

- **Storing an owned buffer into an object gives it away.** `h.w = mine` and
  `new Holder(mine)` hand `mine`'s buffer to the object, whose teardown frees
  it, so reading `mine` afterwards read memory the object would free. Such a
  read is now refused with **E0501**, whether the transfer is a field store, a
  constructor argument, or a value read out of another object's field. Read
  the buffer back through the object (`h.w[0]`), or store a copy. A
  `Shared<T>` or a `string` stored the same way is co-owned, not given away,
  and is unaffected.

### Changed

- **An element-wise loop that stores into a `T[]` is vectorised.**
  `for (i of 0..n) { dst[i] = src[i] + k; }` over dynamic arrays was left
  scalar by the compiler's own vectoriser, which accepted only pointer-typed
  destinations; it now runs in SIMD lanes with a scalar tail, like the
  summing loops already did.

### Fixed

- **A directory is no longer opened as if it were a file.** On Unix the open
  itself succeeded — `fopen(path, "rb")` opens a directory and leaves the
  `EISDIR` for the first `read` — so the "path is a directory" diagnostic the
  stream classes document never fired there. A directory is now refused at the
  open, for the read mode; the write modes were already refused. What a caller
  sees change:
  - `new FileInputStream(dir)` raises `FileNotFoundException` naming the
    directory.
  - `Path::readText()` on a directory raises, instead of reading from a stream
    that was never a file.
  - `Path::size()` on a directory raises `IOException` instead of answering
    `0`.
  - `File::exists()` and `File::length()` are unchanged: both ask the path
    rather than opening a stream, so a directory still answers `true` and `0`.
    `Path::exists()` and `Path::isDirectory()` are unchanged too.

- **A vectorised loop no longer reads or writes past an array whose length it
  does not know.** A loop the compiler turns into SIMD lanes — a sum such as
  `total = total + a[i]` over a parameter `a : i32[]`, with a bound `n` from
  elsewhere — dropped the bounds check on its lanes: `sum(a, 100)` over a
  four-element `a` read ninety-six elements past it, then reported an index
  out of bounds from the leftover iterations, or crashed first depending on
  what the allocator had placed after `a`. The lanes now run behind one check
  of the whole span against the array's length, which aborts with the usual
  out-of-bounds error before any lane touches memory.

- **A re-assigned buffer no longer keeps the length of the one it replaced.**
  `let a : i32[] = malloc<i32>(64); a = malloc<i32>(4);` left the compiler
  believing `a` still held sixty-four elements, because the length a buffer
  declaration records was never revised when the name was re-bound. A loop
  over `a` the compiler collapses into one `memset` / `memcpy` — or turns
  into SIMD lanes — read that stale length as its proof of safety and could
  write past the four elements the buffer now holds, where the element-wise
  loop would have trapped. The length is now read from the bindings the body
  never re-binds, so a re-assigned buffer counts as unknown and keeps its
  per-iteration bounds check.

- **An exception raised inside an `async fn` keeps the class it was raised as.**
  A throw from the runtime parks its message in one per-thread cell and the
  class name it is reported under in another, and only the message was carried
  across an `await`. The name was therefore read back from a cell the next
  native throw on that thread had already overwritten, so a program whose
  coroutines threw one after another reported the first one's class against the
  second one's text.

- **A `pub static` on an `exception` is visible outside the crate that declares
  it.** A class's published constants are handed to each dependent crate by
  name; an `exception`'s were not, so `ConfigError::CODE` resolved inside its
  own crate and nowhere else.

- **`axle fmt` keeps an exception's base when a trait follows it.**
  `exception Boom : Exception, Loggable {}` was printed back as
  `exception Boom : Loggable {}`. The entry after `:` *is* the base and every
  later one is a trait, so the reformatted file declared a different hierarchy
  — and one that stayed stable under a second format, so nothing reported it.

- **`axle new` writes a `[fmt]` block that says what `axle fmt` does.** The
  commented defaults restated the formatter's values by hand and had already
  drifted: `single_line_if_max_width` was missing, so uncommenting the block
  silently kept a value the file never named.

- **A `T[]` literal whose member raises no longer leaks its buffer.** A literal
  bound to a `T[]` slot allocates its buffer before it evaluates its members,
  and the local that owned it was written last — so a member that threw left an
  allocation nothing in the frame named, once per literal reached. In a loop
  that runs once per input, that is the heap. The buffer is now bound before
  the members are evaluated, which is what lets the unwinding path release it;
  a literal no member can abandon compiles exactly as it did before, down to
  the single block copy an all-constant one folds to.

- **An allocation count that describes no buffer is now a source error, not an
  internal one.** `malloc<i32>(-1)` and `malloc<i32>(SIDE * SIDE)` — with `SIDE`
  an `i16` constant whose product wraps to `-5888` — reached codegen and came
  back as `error[CODEGEN]: Internal codegen error: malloc_array: constant header
  + count * sizeof(elem) byte size overflows u64`, with no span pointing at the
  count. A count known while compiling is now folded and checked before codegen
  runs: a negative count and a `header + count * sizeof(elem)` total leaving
  `u64` are refused as **E0762**, at the count's own span, naming the element
  and its byte size. A count that is only a value at run time is unchanged —
  the `count >= 0` guard already aborts at the call site.

- **An array literal written at a call site is built against the parameter.**
  `f([0, 7, 64])` where `f` takes an `i64[]` was refused — "expected i64[],
  found i32[3]" — and the only way through was a local bound one line above.
  A parameter is a declared slot like any other: the members take its element
  width and the array takes its shape. `T[N](v)` in the same position answers
  the same way.

- **`T[N](v)` in a declared `T[]` slot is a `T[]`.** `let w : u64[] =
  u64[4](7);` gave `w` a bare owning pointer: `w.length` was "field not found",
  and passing `w` to a `u64[]` parameter was refused. The buffer already
  carried the `[capacity|length]` header — only its type denied it, which also
  put its free sixteen bytes past its start.

- **An array literal's members take the declared element type.**
  `let a : i64[] = [0, 1, 2];` failed the build with an internal codegen error:
  the array was typed from its first member, so the members stayed `i32` while
  their slots held `i64` and the store wrote four bytes into eight. Only
  `[0 as i64, 1 as i64, 2 as i64]` — a cast on *every* member — compiled. Each
  member is now lowered into the declared element type, at every width signed
  and unsigned, in a `let`, a `return`, a field store and a struct literal
  alike. A member outside that width (`[1, 256]` in a `u8[]`) is now refused
  at the member, with its own span.

- **A function returning a field of what it was passed no longer hands back
  freed memory.** `fn fieldOf(h : Holder) : i8[] { return h.buf; }` called as
  `return fieldOf(h)` released `h` — and the buffer it had just returned — at
  the caller's exit, so the next allocation handed the same block out again and
  two live values aliased. Nothing was `unsafe` and nothing was reported; the
  program simply answered wrongly. The exit now asks the callee what its result
  is made of instead of guessing from the argument's convention.
  Two more shapes of the same fault are closed: a result that is an element
  its argument still holds (`return l.get(0) ?? "";` over an `ArrayList`), and
  a freshly built object that holds a buffer of its argument
  (`outer(inner(h))`, where `inner` returns `new Wrapper(h.buf)`).

- **A binding consumed in both arms of an `if` that each return is no longer
  reported as possibly consumed after it.** An arm that ends on `return` or
  `throw` does not reach the statement after the `if`, but its consumption was
  still merged into what that statement saw, so a later read was refused with
  E0505 on a path no execution takes.

- **An exception no `catch` accepts releases what the frame owned below the
  `try`.** Values declared before a `try` were kept for its `catch` even when
  no clause accepted the class raised, so the exception left the function and
  nothing released them.

- **A `catch` on a stdlib exception now catches its subclasses.** A method
  declaring `! IOException` can raise a `FileNotFoundException`, and
  `catch e : IOException` around it did not fire: the subclass had no class id
  in the program unless a source line named it, so the raise matched no clause
  and the program aborted instead of running the handler. Naming an exception
  now brings in every standard-library exception below it, which is what the
  `catch` already promised.

- **An uncaught exception says which one it was.** The final line named the
  class only when the program happened to hold its id, and never carried the
  `message`; a stdlib raise in a program with no handler of its own printed a
  sentinel id and a line addressed to the compiler's authors. It now reads
  `Axle runtime: unhandled exception FileNotFoundException: <message>`.

- **An `async fn` returning a class compiles.** `async fn make() : Payload`
  failed the build with `Attribute 'noalias' applied to incompatible type` —
  the coroutine machine returns a resume code, and a claim about the object it
  eventually hands back was stamped on that integer.

- **A getter's result held in a local and returned no longer points at freed
  memory.** `let d = h.field(); return d;` freed `h` — and the buffer its field
  held — before returning, so the caller read and wrote a block the allocator
  had already handed to the next allocation: wrong values, a corrupted heap, no
  `unsafe` anywhere and nothing reported. Written `return h.field();` the same
  program was safe, and the two spellings now agree. The owner is kept alive
  instead, which leaks it until the callee's return is proven to be a fresh
  allocation — a leak where there was a use-after-free.

- **On Windows, a file whose name is not ASCII opens.** `File`, `FileInputStream`,
  `FileOutputStream`, `Path::readText` and `Path::copy` all went through libc's
  narrow `fopen`, which renders its argument through the process ANSI code page:
  a name carrying an accent or any non-ASCII character could not be opened at
  all, while `Path::exists` on the very same string answered `true` — it already
  went through a runtime seam that widens the name. Every open in `std/io` and
  `std/io/path` now goes through that seam, so the two agree, and a path longer
  than `MAX_PATH` opens as well. A **directory** handed to `FileInputStream` now
  says so instead of reporting "file not found" about a path that is there.

- **A whole expression between literals now takes the declared type of the slot
  it is written into.** `let a : i8 = 1 + 1;`, `let b : u8 = 200 + 50;`,
  `let c : u32 = ~0;` and `let d : i64 = 2147483647 + 1;` were all rejected —
  each operand took its own default type, the operation joined them to `i32`,
  and the assignment was refused for a type mismatch about a value that fits
  (or, for the last one, for overflowing an `i32` the program never asked for).
  The rule a single literal has always followed now reaches every literal under
  an arithmetic or bitwise operator. An expression with a *typed value* in it is
  unchanged: `g + 100` on an `i8` still promotes and still yields 200.
- **A constant expression that overflows its slot is named as one.**
  `let x : i8 = 100 + 100;` reported "integer literal `200`", a literal the
  source does not write; it now reads "Constant expression evaluates to 200
  which overflows type i8", is checked against the declared type rather than
  against `i32`, and is reported once at the innermost overflow instead of
  twice.

- **A value written through a `ptr<T>` and read back under another type is no
  longer dropped by the optimiser.** Writing a `u32` or a `u64` through a raw
  pointer into an `i8[]` and reading the bytes back gave `0` at `-O2` and
  `-O3` while `-O0` was right: the write and the read were tagged with
  different types the compiler had declared disjoint, so the read was answered
  from before the write. Reinterpreting memory through a raw pointer — building
  a binary header in place, writing a digest word by word, punning a `f64` to
  its bits — now means what it says at every optimisation level. This holds for
  every spelling of the access: `*p`, `*p += v`, `(*p)++`, `p[i] = v`, and
  `(*p).f = v`, which is the shape the FFI surface is written in — an
  `extern "C" fn f(v : ptr<Vec3>)` reaches its argument as `(*v).x`.

- **A shift count past the width of what it shifts now wraps into it instead of
  reading an undefined value.** `v >>> n` with `n` at or past the type's width —
  a count arriving through a parameter or computed at run time, with no `unsafe`
  anywhere — produced a value the optimiser was entitled to treat as
  unreachable: the program printed a wrong number at every level, and at `-O3`
  could drop the code after it. The count is now taken modulo the width
  (`n & 31` on a 32-bit value, `n & 63` on a 64-bit one), the rule Java, C# and
  JavaScript state, on scalars and on SIMD lanes, and for `x <<= n` as for
  `x << n`. A *literal* count out of range is still refused at compile time.
  This makes the rotation idiom `(v << s) | (v >>> (w - s))` correct at
  `s == 0`, which it was not.

- **`continue`, `break` and `catch` no longer lose a variable's value in an
  optimised build.** The compiler could decide what a variable holds at a call from
  the paths that fall through to it, missing the value a `continue` carries
  back to the top of the loop, a `break` carries out of it, or a `throw`
  carries into its `catch` (or a jump through a `finally`). The optimiser then
  folded the callee against that wrong value: a counter incremented before a
  `continue` read as zero in the callee, and a program could print a wrong
  result, throw an exception its `catch` did not see, or crash. `-O0` was not
  affected.

- **`Thread.start()` and `ThreadPoolExecutor.execute()` throw a catchable
  `UnsupportedOperationException`, and the rest of both classes answers.**
  - The refusal of `start()` and `execute()` was not caught by a
    `catch e : UnsupportedOperationException`.
  - `join`, `joinWithTimeout`, `isDaemon`, `setDaemon`, `waitForTermination`
    and `waitForTerminationWithTimeout` raised as well.
  - Now a thread that never started joins at once and keeps the daemon flag
    it is given, and a pool that never accepted a task reports itself drained.

- **`parseIso8601` refuses what is not a timestamp.** A field with a sign
  (`"+024-01-01T00:00:00"`) and text after the trailing `Z`
  (`"2024-01-01T00:00:00Zjunk"`) were both accepted. Both now throw
  `ParseException`.

- **`AXLE_STDLIB` / `AXLE_RUNTIME` / `AXLE_TLS` / `AXLE_REACTOR` are honoured
  when archives also sit beside `axle`.** The per-archive path overrides were
  consulted only after the directories around the executable, so in a tree that
  had archives there — any source build — they were silently ignored and the
  program linked the neighbouring archives instead.

- **A timeout is caught by `catch e : Exception`.** `f.timeout(ms)` raises a
  `TimeoutException`, but unless the source happened to name that class
  somewhere, the program aborted as "unhandled" instead of entering a `catch`
  that plainly accepts it. Naming the class in any catch clause was what made
  it work; it now works either way.

- **A cancelled `async fn` releases what its frame still holds.** A coroutine
  torn down mid-suspend — a `.timeout(ms)` deadline expiring, say — never
  reaches the releases in its own body, so an owned object, a `Shared<T>` or an
  owned `string` still live at that moment was abandoned. It is now released on
  every teardown path, so a program that cancels futures in a loop no longer
  grows without bound. `T[]` fields are the remaining exception and still leak
  on cancel. Completion and exception paths are unchanged: each release nulls
  the slot it released, so nothing is freed twice.

- **A stdlib handle — a `Socket`, a `ServerSocket`, a socket stream — is
  released once it goes out of scope.** Two shapes left one behind for the life
  of the process: a handle obtained from a call rather than from `new`
  (`srv.accept()`, `socket.getInputStream()`), and a handle passed to an
  `async fn`, which the caller stopped accounting for and the coroutine never
  took over. A server leaked one registration per connection — around 144 bytes
  each, so a run serving 100 000 connections held roughly 15 MB it could not
  reuse, and a long-lived one grew without bound. `close()` is unchanged and
  still may be called twice; what was missing is the release the compiler
  emits, which now lands in the scope that owns the handle.
  One shape keeps its handle open deliberately: a stream whose index the
  program reads out as a number (`inp.rawHandle()`) has a holder the compiler
  cannot name — a `Wire` built from it outlives the binding — so the slot is
  left alone rather than handed back under a live reader.

- **A 256- or 512-bit SIMD value stored in an object, an array or an `async`
  function no longer crashes at `-O2`.** Reading or writing an `f64x4` field, a
  `f64x4[]` element or an `f64x4` local kept across an `await` claimed the
  lane's own 32-byte alignment, but every allocator hands back 16-byte-aligned
  storage, so from `-O2` the aligned move faulted — an access violation on
  Windows, a segfault elsewhere. No access claims more than the storage has.

- **`axle profile` on Windows reports a call tree from an ordinary shell.** The
  instrumented profile is the default, and it needs no privilege — but on
  Windows the command ignored that and opened an ETW kernel session, which only
  an elevated process may do, so it printed timings and no tree. It now builds
  with the profiling hooks and reads the tree they write, as on Linux; ETW is
  used only for `--sample`.

- **`axle-lsp` warns when its standard library is out of date.** A server built
  before the stdlib sources changed kept answering hover, completion and
  diagnostics from the old signatures and `throws` lists without a word. It now
  tells the editor once at startup, as `axle` and `axle-mcp` already did.

- **`obj?.field` on a field declared `T | null` no longer takes the wrong
  branch at `-O2` and above.** The load inside the `?.` was marked as never
  producing null whenever the field held an object, including a field whose
  own declaration allows null — so `if (h?.leaf == null)` was folded to
  `false` and the program ran the other branch. The marking now reads the
  field's declaration.

- **A `T[]` local declared without a value and assigned one later is freed.**
  `let a : i64[];` followed by `a = malloc<i64>(4);` leaked the buffer: the
  compiler decided ownership from the declaration, which had nothing to decide
  from. Such a declaration now owns the value of the first statement that
  stores into it.

- **An exception caught in the same function no longer frees the variables
  declared before the `try`.** A `throw` released every owned value of the
  function before jumping to the `catch`, so a buffer declared above the `try`
  and used in the `catch` or after it was read after being freed, then freed a
  second time when it went out of scope. Only what the `try` block itself
  declared is released now.

- **A call that throws into a `try` of the same function releases what the
  `try` block declared.** An owned value declared inside the `try` and still
  held when a call inside it threw was never released.

- **An object returned by a standard-library factory is released.** The value
  `Json::parse` and similar stdlib functions return was never freed by the
  caller: the compiler proved the stdlib body returns a fresh object, then
  forgot the proof when the program called it. The binding that holds the result
  now releases it at the end of its scope.

- **A program that grows a buffer no longer reads a stale length.** The
  compiler told LLVM a dynamic array's length header is written once and never
  changes, so a bounds check could reuse a length loaded before the array grew.
  The claim is now made only where nothing can rewrite that header.

- **A thrown exception object is no longer leaked once per `throw`.**
  `throw RuntimeException("...")` — and every other standard-library exception
  — allocated the exception and abandoned it: the throw carried only its
  message out of the function, so nothing ever freed it. A throw now releases
  the object when the throwing function owned it, whether it built it at the
  `throw`, got it from a call, or held it in a variable. An exception the
  caller still owns is left alone.

- **An `own` parameter the function reassigns releases every value it held.**
  `fn f(own xs : i64[]) { xs = malloc<i64>(4); … }` freed only the buffer the
  caller passed in; each buffer a later assignment replaced, and the one the
  parameter held at the return, leaked. All of them are now released.

## [0.13.2] - 2026-09-13 — Minor fixes

### Changed

- **Building the compiler on Windows needs no libxml2.** The LLVM Windows
  release names a libxml2 it does not ship, which made a source build require
  a `vcpkg` install and a hand-made `libxml2s.lib` stub. The build now supplies
  both halves itself: LLD is linked with LLVM's own no-libxml2 manifest merger
  (the compiler never merges manifests), and the stub is written by the build.
  The `AXLE_LIBXML2_LIB_DIR` variable is gone.

### Fixed

- **A `match` used as a statement no longer takes the type of one arm.** A
  block's value is its trailing expression, so an arm written
  `Quit => { running = false; }` has the type of the assignment it ends on
  while the `_ => {}` beside it has none. The match took the first arm's type
  and the empty arm then reached the same slot with a value of another width —
  refused outright when the target was a `bool`, which stopped such a program
  compiling at all, and stored silently when it was an `i32`. A match with an
  arm that yields nothing now yields nothing itself, and the value an arm
  computes on its way out is discarded. A program that *uses* the value of
  such a match — `let x = match k { 1 => 42, _ => {} }` — is now refused at
  the use instead of reading back whatever the slot held.

- **`axle fmt` no longer deletes what it does not print back.** The formatter
  rewrites the file in place, and six constructs did not survive a pass:
  `static` on a class field, `dyn` on a type, a call's explicit type
  arguments, an enum's methods, a class's `when T : Bound { … }` group, and
  `extern "C"` on a class. The output still parsed, so nothing warned — a
  class constant silently became a per-instance field and a trait-object
  parameter a class of that name. A line break could also land inside a
  `${…}` hole, editing the string literal, and a trailing comment's alignment
  moved on every run, so `axle fmt --check` never settled.

- **`axle fmt` keeps the shorthand you wrote.** `Vec3 { x, y }` was expanded
  to `Vec3 { x: x, y: y }`, and every `fn f()` was given an explicit
  `: void`. Both are now printed as written, and the long forms stay long.

- **A diagnostic inside a `${…}` hole points at the hole.** An interpolated
  expression was parsed in coordinates counted from the start of the hole, so
  `Undefined variable: nope` in `print("hello ${nope}")` underlined whatever
  sat at that offset near the top of the file. The same wrong offsets made
  `axle fmt` panic on a file whose first lines held a non-ASCII character.
  After an escape earlier in the literal the diagnostic underlines the whole
  literal rather than a guessed position.

- **An enum payload is widened to its field's width.** An `i32` argument
  passed to an `i64` payload field kept its own width, so four bytes were
  written into an eight-byte slot; the value read back correctly only because
  the payload is zeroed first on a little-endian machine. The argument is now
  converted exactly as it is for a function parameter.

- **A guard chain narrows the index the chain itself guards.** Two facts the
  bounds analysis could not use. A comparison over a *parameter* recorded
  nothing, so `while (n > 0)` proved nothing about `n % 10`; and a narrowing
  did not cross a short circuit, so the third operand of
  `d == 0 || d > 7 || seen[d] == 1` checked `seen[d]` against `d`'s declared
  type rather than against what the two guards to its left had already
  excluded. Both are now recorded, so an index a program has visibly bounded
  compiles — and its runtime guard is elided rather than emitted.

## [0.13.1] - 2026-09-07 — `narrowChecked`, narrowing casts proven wrong refused, and double-free fixes

### Added

- **`narrowChecked<T>(x)` — the narrowing that asserts.** `x as T` names a
  width and takes whatever arrives, which is right for a mask and wrong for
  lowering a type because a value is believed bounded: the belief is stated
  and nothing checks it. `narrowChecked<i8>(n)` compares against `i8`'s own
  range and aborts naming the value and the window when it misses, so a
  negative reaching a `u8` is a trap and not a silent 255. It costs nothing
  where the compiler already knows: an operand proven in range emits no
  check, one proven out of range is a compile error, and a target that holds
  every value of the source is refused — a check that cannot fire is not
  one. `narrowChecked` is a reserved name (E0003).

### Breaking

- **A narrowing `as` the compiler can prove wrong is an error.** `let y : i8
  = 300 as i8;` compiled and stored 44; writing `as` no longer silences a
  loss sema can already prove, and `let y : i8 = 300` was rejected one line
  higher. The rule is the target's *width*, read signed or unsigned, so a
  byte pattern (`0xFF as i8`) is unaffected, and so is any operand whose
  range the compiler cannot bound — `as` truncates there, which is what it
  is for. Mask the operand (`(x & 0xff) as i8`) when a truncation is what
  you mean.
- **A `let` the body never writes carries its initialiser's value, and the
  compiler holds it to it.** The rules that read a binding's proven range
  refused what they could see through a `const` — `const x : i32 = 300; x as
  i8`, `const i : i32 = -1; arr[i]` — and let the same code through one
  keyword away. A `let` that no assignment, compound, `++` or `&x` in the body
  can reach holds its initialiser's value at every read, so it now carries the
  same range: a narrowing `as` no value of the target's width can represent is
  an error, and so is a provably negative index. A binding any write can reach
  carries no range and behaves exactly as before. Mask the operand (`(x &
  0xff) as i8`) when a truncation is what you mean, or use
  `narrowChecked<i8>(x)` to trap.

- **`getUnchecked` / `setUnchecked` and the SIMD constructors are reserved
  names.** A `fn` declared under either intrinsic's name, or under a vector
  constructor's (`f32x8`, …), top-level or nested, is now rejected with
  E0003. It was accepted and silently unreachable: a call to it resolved to
  the intrinsic. Rename the function.
- **`getUnchecked` / `setUnchecked` keep the compile-time bounds proof
  (E0293 / E0294).** `unsafe { getUnchecked(a, 100000) }` on an `i32[3]`
  compiled and read past the buffer. `unsafe` waives the *runtime* guard
  only: a literal index the compiler can prove past a fixed-size array's
  end, or negative, is rejected exactly as `a[100000]` is. Fix the index.
- **A `super(...)` into a throwing base constructor must be attested
  (E0005).** A derived constructor relaying to a base `constructor(...) ! E`
  neither declared the exception nor counted as throwing, so the base
  constructor's exception crossed `new Derived()` unseen and the program took
  the non-throw branch. The derived constructor now catches or declares it,
  like any call into a throwing function.
- **A `match type` whose first arm is `unsupported` no longer hides a type
  mismatch.** In a generic body, `let s : string = match type T { f64 =>
  unsupported "…", i32 => 1, _ => 0 };` compiled, because the switch took its
  type from the `unsupported` placeholder. It takes the type of the first
  real arm, so the `string` / `i32` mismatch is reported like it is when the
  arms are reordered.

### Fixed

- **Two arrays sharing an owned object no longer free it twice.** `dst[0] =
  src[0]` on two `T[]` of a class with a `drop()` copied the pointer with no
  transfer and no counter, and both arrays destroyed and freed the object at
  scope exit — a double free in a program with no `unsafe` in it. A per-slot
  release is now emitted only for a buffer nothing outside the binding can
  reach the objects of. Where that cannot be proven, the buffer is freed and
  its objects are left alone: the program leaks instead of crashing, and the
  cases that were already correct (an array this scope allocated and filled
  with `new`, with a call that hands back a fresh object, or through a local
  holding one) keep freeing their elements exactly once. `Shared<T>[]`,
  `Weak<T>[]` and `string[]` are unchanged.

- **A raw-pointer index no longer promises a bound nothing establishes.** A
  `ptr<T>` addressed as a buffer has no length anywhere in the program, so no
  bounds guard is emitted for it — and the generated code claimed
  `getelementptr inbounds` anyway. `inbounds` is a promise: on an index that can
  leave the allocation the optimiser may fold against it, including deleting a
  bounds check a few instructions later, turning a clean trap into a wrong read.
  The address is still formed; only the promise is withheld.

- **A type declared further down the file is the type it declared.** Two rules
  read a type's *kind* while lowering a body above it, and got the wrong answer
  because a not-yet-lowered declaration reported itself as a struct whatever it
  was. `b as i32` on an `enum` declared below was refused outright — *invalid
  cast: cannot cast Btn to i32* — and compiled once the enum was moved up. Worse,
  `Box { x: 7 }` on a **class** declared below was *accepted*: brace-init cannot
  fill in a class's runtime type tag, which is why it is refused when the class
  is declared above, so the object came out untagged and `c is Box` answered
  false. Both now behave the same wherever the declaration sits.

- **An `enum` with an unsigned backing type widens to its own value.**
  `enum E : u8 { B = 200 }` gave `E::B as i32 == -56`: the tag was read as
  signed whatever the declaration said, so every `u8` / `u16` / `u32` repr
  came back negative past its signed half. The declaration is checked
  against `0..=255` at the variant and is now what the widening reads.
  Signed reprs are unchanged.
- **A module-level `const bool` proves a `match` exhaustive.** `const YES :
  bool = true; const NO : bool = false;` at the top of a file, then `match b {
  YES => …, NO => … }`, was rejected as non-exhaustive while the same two
  consts declared inside the function were accepted. Both forms now prove the
  coverage.
- **A struct pattern that only binds is irrefutable.** `match p { Point { x:
  a, y: b } => … }` matches every `Point`, yet it was refused as
  non-exhaustive until a redundant `_` arm was added. The arm now counts as
  total on a non-nullable scrutinee; on `Point | null` the match still needs
  a `null` arm. A `_` written after such an arm is still accepted — it was
  the arm the language required — so no existing program changes.
- **A generic free `fn` called from a generic class with the class's own
  type parameter compiles.** `describe(self.value)` inside `class Wrap<U>`
  specialised `describe` at `T = U`, still abstract: a `match type T` in it
  with no `_` arm was reported non-exhaustive (E0001) on a legitimate
  program, and with a `_` arm the abstract copy reached the backend and
  failed LLVM verification. The specialisation is now cut again when
  `Wrap<i32>` is instantiated, and a `match type` whose scrutinee is still
  abstract is deferred to that instantiation.
- **A standard library whose metadata does not match the compiler is
  reported, not obeyed.** A mismatch between the shipped `stdlib_meta.bin`
  and the compiler reading it could crash the build or, worse, compile: a
  class hierarchy cycling through `extends` recursed without bound, a type
  the name tables did not cover kept an id belonging to another class, and
  a method the metadata carried no body for shifted every later overload of
  its name onto the wrong slot. Each is now an internal error naming what
  drifted, and the class it belongs to dispatches nothing rather than
  dispatching wrongly. A class whose field is typed as itself — a list node
  — is not a cycle and synthesises as declared.
- **A child reassigned out of its container and returned no longer points
  into a dead frame.** `q = c.child; return q;` left `c` eligible for stack
  promotion — the `let q = c.child` form already kept it on the heap — so the
  caller read the child through a popped frame. The reassignment now escapes
  the container like the declaration does.
- **A plain `a[i]` after an `unsafe { getUnchecked(a, i) }` keeps its bounds
  trap.** The unchecked access counted as an earlier guard on the same
  index, so the checked read below it lost its trap — the out-of-bounds
  hazard `unsafe` confines to its own site reached a safe access.
- **Comparing two values that have no equality is a diagnostic, not a compiler
  crash (E0761).** `a == b` on two `struct`s — or on two tuples, two fixed-size
  arrays, two SIMD vectors — was accepted and then failed inside the code
  generator with `Internal codegen error: IR-assembly invariant violated`. It
  is now refused at the comparison, naming the type and what to do instead:
  compare the parts that make up the identity, or declare the type a `class`
  and `@derive(Eq)` for an `equals` method. `x == null` on a `T | null` over
  such a value is unaffected — it is a present-flag test.

## [0.13.0] - 2026-09-06 — `axle profile`, an HTTPS client written in Axle, binaries ten times smaller and a reworked `std::net`

### Added

- **`axle profile` reports where the time *and* the memory went, by call
  path.** The build carries two compiler-emitted hooks, so every frame is
  named — including the ones the optimiser inlined, because the names are
  taken before it runs — and nothing is asked of the kernel: no
  `perf_event_paranoid`, no elevated ETW session, no symbol table, no DWARF.
  It writes two flamegraphs, `<name>.cpu.svg` and `<name>.ram.svg`, from the
  same tree, and prints the heaviest functions of each with their file and
  line. Memory is reported as the high-water mark per site beside what is
  still held at exit: a site that allocates and frees in a loop is what sets
  the footprint, and a site whose peak *is* what it still holds is a leak.

  A profiling build is slower than the program it measures — two clock reads
  and a lock per call — and the *shape* it reports is the real one. `--sample`
  asks the OS instead, for an unperturbed profile of whatever frames still
  have a symbol.

- **A stdlib `pub const` can be imported.** `use std::ffi::runtime::PATH_TOO_LONG;`
  resolved to nothing: a module-level constant was readable only inside the
  module that declared it, so anyone else needing the value copied the literal
  — the drift a constant exists to prevent. It is now the fourth thing a `use`
  leaf can name, beside a function, a class and a type.

- **`Template<Arg>::method(…)` — a static on a generic class.** Only an
  instantiation carries bodies, so `Box::kindName()` names a symbol nothing
  defines and is refused (E0759). The form that writes gives the type
  arguments to the namespace, which is the name being given:

  ```axle
  let name : string = Box<i32>::kindName();
  ```

  Previously neither form existed — the argument-less one was refused and the
  argument-carrying one did not parse — so a static that did not depend on the
  type parameters had to be a free function. The `<` is speculated and the
  `::` settles it, so an ordinary comparison still reads as one.

- **`S { }` — the struct literal that names nothing.** A struct all of whose
  fields carry a default now has a value that needs no words, which is what an
  option record is for: the caller who wants nothing changed had to name a
  field anyway, and naming one was the price of omitting the rest.

  ```axle
  let res : HttpResponse = client.get(url, RequestOptions { });
  ```

  What decides that those braces are a literal and not a block is where they
  are: a `{` opens a body only at the head of a construct that has one — `if`,
  `while`, `match`, `for … of` — so `if flag { }` still reads a condition and
  a body. A bracket at a head brings the literal reading back, so
  `if (P { a: 1 }.ok) { … }` and `if check(P { a: 1 }) { … }` are both
  readable. In exchange, an identifier followed by braces is now a literal
  everywhere else, including where a previous release read it as an
  identifier and a block — a shape no construct accepts, so nothing that
  compiled changes meaning.

- **A stdlib `struct` can be named and written from user code.** A `struct`
  declared in the standard library now crosses into a user program the way a
  stdlib `enum` and class already did: it can be named in a signature,
  imported with `use`, and written as a literal — including its field
  defaults, so a literal names only the fields it means to set and the rest
  take the values the declaration gives them.

- **HTTP is written in Axle, and `https://` works.** `std::net`'s client no
  longer wraps a Rust HTTP library: `HttpClient` and `HttpResponse` are Axle
  source over the byte stream `Socket` exposes, and
  what goes on the wire is what the client wrote. It reads a response framed
  by `Content-Length`, by `Transfer-Encoding: chunked`, or to EOF, and
  follows redirects — a 301/302 dropping the body and becoming a `GET`, and
  a redirect that changes origin dropping `Authorization` / `Cookie` with
  it. Every input a server controls is bounded by a named constant: the
  status line's length, the header block's size and count, the body's size,
  and a chunk length refused unless it is hexadecimal. A message that
  declares its length twice — `Transfer-Encoding` beside `Content-Length`,
  or two `Content-Length` values that disagree — is refused rather than
  arbitrated, since that is the shape of response smuggling.

  TLS speaks 1.2 and 1.3 and verifies the server against a compiled-in
  trust store — the same roots on every platform, so a program that
  connects on one host connects on all of them. A redirect may cross
  schemes in either direction, which is what `http://example.com` does on
  its way to `https://`.

  It costs nothing to a program that does not use it: the TLS stack is a
  staticlib of its own, and the linker includes objects, not archives. A
  `hello, world` is the same size with it on the link line as without.

  An interim `1xx` response is discarded and the next one read, which is
  what RFC 9110 asks and what a CDN sending `103 Early Hints` requires — a
  client that took the first status line as the answer would report `103`
  and hand back the real response as its body.

- **`HttpClient.header` refuses a header that would split the request.**
  A carriage return or newline in a name or value is now an
  `IllegalArgumentException` rather than a field block the caller did not
  write: those bytes are line breaks in a block that is lines, so whatever
  follows them is read by the server as further fields, or as a whole second
  request. A URL whose path or query carries the same bytes is refused too,
  before a connection is opened. Header values built from untrusted input — a
  token, a filename, a user agent read from a config — were a
  request-splitting hole until now. A space or a tab in the URL's path,
  query or authority is refused for the same reason: they delimit the
  request line, so one inside a target moves what follows it into another
  part of the line.

- **A request is named, configured, and closed by its verb.**
  `HttpClient::request(url)` answers a request; every setter answers it back,
  and the verb sends it:

  ```axle
  HttpClient::request(url)
      .header("Accept", "application/json")
      .query("page", "2")
      .timeoutMillis(5000)
      .postJson(body)
  ```

  What is set there belongs to *that* request: a header does not outlive the
  call, and a deadline is not the client's. `query` percent-encodes, so a
  value carrying a space or an `&` names one parameter and not three;
  `postJson` / `putJson` / `patchJson` declare `Content-Type:
  application/json`, which is what a body without one is answered `415` for.
  A deadline covers resolving the name as well as the connect and the
  exchange, so a request bounded at 300 ms cannot spend the default network
  deadline looking a host up.

  `HttpClient::get(url)` and its six siblings stay as the short form for a
  request that configures nothing, and a client is what several requests
  share.

- **A verb takes an option record, for a call that stays one expression.**
  Every verb has an overload whose last argument is a `RequestOptions`:

  ```axle
  let res : HttpResponse = client.get(url, RequestOptions { timeoutMillis: 3000 });
  ```

  Two fields — `timeoutMillis` and `contentType` — and a field the literal
  omits takes its default, so a caller names only what they mean. Both
  defaults say *change nothing*, and what the record sets belongs to that one
  call. Headers stay on the chain: they are repeated pairs, and the record is
  for the scalars. A `contentType` carrying CR, LF or NUL is refused as the
  `IOException` the verb already declares, so the one-call form needs the one
  `catch`. The record reaches every send path: `getAsync(url, opts)` and
  `postAsync(url, body, opts)` take it too, and `applying(opts)` is a chain
  step, so a record and a setter compose in either order and the later word
  wins between them.

- **A header set twice is set once.** `header(name, value)` replaces a field
  of that name rather than appending a second line, on the client and on the
  request alike — two `Accept` calls used to send two `Accept` lines, and a
  server reading the first saw a value the caller thought they had
  overwritten. A request's header replaces the client's of the same name for
  that request only.

- **`Socket.setTimeoutMillis(ms)` bounds a blocking read or write**, in
  both directions, and `HttpClient.timeoutMillis` now reaches it. A
  server that accepts the connection and then says nothing used to hang
  the caller for as long as it cared to hold the socket open.

### Changed

- **A compiled program is roughly ten times smaller.** A `fn main() : i32 {
  return 0; }` links to **10 240 bytes** on Windows x86-64, down from 110 080 —
  within reach of the 9 216 an equivalent C program costs with the same linker
  flags. The weight was never Axle's: it was Rust's panic reporter, which a
  single `Vec` growth anywhere in the runtime pulled into every binary along
  with the backtrace reader and the symbol demangler. The shipped archives now
  compile `std` without that reporter, so a panic inside the runtime aborts
  without formatting a message — a report no Axle program
  could act on anyway, since the language's own traps (index out of bounds,
  division by zero, an unhandled exception) never went through it and are
  unchanged, message for message.

  The saving is a constant ~94 KB rather than a percentage, so it is dramatic
  for small programs and modest for large ones: a windowing example drops 63%,
  a full game 15%.

- **Most of `std/sys`, `std/env`, `std/cli` and `std/sysinfo` are now written
  in Axle.** What used to be an `extern "C"` declaration into a Rust shim is a
  body you can read in `.axle` — argv parsing, the standard directory
  lookups, the platform constants, the IP-literal classifier. Behaviour is the
  same except where this entry says otherwise; what changes is that the answers
  are now checkable in the language, and that four Rust files stopped existing.

  Two consequences a user can see. `osVersion()` falls back to `osName()` when
  the platform declines to answer, so it always returns something printable
  instead of an empty string. And `pageSize()` is the conventional 4 KiB as a
  constant rather than a query — right on every target this compiler emits for,
  and wrong on a kernel configured for large pages, where a program that needs
  the real figure must ask the platform itself.

- **`cpuCount()` never answers `0`.** It reported `0` when the host would not
  say, and callers divided by it. The floor is `1`.

- **Three system queries answer differently, and more truthfully.**
  `tempDir()` no longer ends in a separator on Windows. `hostname()` asks the
  operating system instead of reading `$HOSTNAME`, which most shells do not
  export — so where it used to return an empty string on unix it now returns
  the host's name. And `cpuCount()` reports the machine's processors rather
  than the ones this process is allowed to use, so inside a container with a
  CPU quota it over-reports; that costs scheduling, never correctness.

- **Windows no longer needs `lld-link.exe` on your `PATH`.** The linker is
  now part of the compiler rather than a program it looks for and runs: LLD is
  a library as well as an executable, and the command line the compiler was
  already building is handed to it directly. A machine with the Visual C++
  build tools installed can now compile without installing LLVM separately, and
  the linker can no longer be a different version from the one the compiler
  expects.

  Unix is unchanged and deliberately so: there the compiler drives `cc`, which
  is not the linker but what supplies the C startup files, the dynamic loader
  and the system search paths. `lld` stays underneath it, and on Linux it is a
  package the distribution already owns.

- **`ReentrantLock.isLocked()` reports the real state, and `unlock()` from a
  non-owner is refused.** `isLocked()` always answered `false`, because the
  lock released its guard at the end of each FFI call and there was nothing
  left to query — it now reads the live state. And an `unlock()` from a thread
  that holds nothing is refused rather than obeyed: obeying released a lock
  that thread never took and handed a contender a hold the real owner still
  believed it had.

- **A waiting writer now stops the next reader on a `ReadWriteLock`.** A reader
  arriving while a writer is queued waits behind it instead of joining the
  readers already inside. Under a steady stream of readers the writer used to
  wait indefinitely, and the failure was invisible: nothing errored, one thread
  simply stopped making progress.

- **A thread the OS refuses is now a catchable exception.** `axle_thread_spawn`
  aborted the process with a diagnostic; it raises `IllegalStateException` at the
  spawn instead, so a program that hits a thread limit can back off and retry
  rather than die. No handle is filed for a body that will never run — the
  previous shape would have left `join()` waiting on it forever — and a
  program that was single-threaded before the refusal is still treated as
  single-threaded after it, so the lock-free paths it was on stay in force.

- **`nanoTime()` is anchored where the platform anchors it.** It used to measure
  from the first call in a process — which meant the first call returned roughly
  zero, since it was the call that set the origin. It now reads the OS monotonic
  clock directly, so the origin is the machine's, not your program's.

  Nothing that used it correctly changes: its contract has always been that the
  absolute value is opaque and only differences mean anything. If you were
  reading a single `nanoTime()` as "time since start", it was already telling you
  the cost of that one call.

- **Builds use every core you have.** Code generation ran on one thread over one
  module; it now splits the program across codegen units built and optimised
  concurrently. On a mid-sized project the codegen phase is **2.1× faster** at
  the default optimisation level and **3.8× at `-O2`**, where more of the work is
  parallelised.

  `--codegen-units=N` sets the count by hand; the default is derived from the
  program's size and your core count. `--codegen-units=1` is the previous
  behaviour exactly, and is what to reach for if you ever need to compare. A
  larger `N` is a ceiling rather than a command: it is lowered to the
  compiler's maximum of 8 and to the number of functions there are to split,
  since every unit runs its own LLVM context on its own thread.

  Two things worth knowing: the speed-up floors out at the largest single
  function, since no split divides one function; and above `-O1` splitting costs
  a little cross-unit inlining, which is the usual trade. Functions the compiler
  always inlines are replicated into each unit rather than called across one, so
  that half is unaffected.

- **Every compiled binary is ~10 % smaller.** The allocation-statistics
  reporter was linked into every program and decided at *runtime* whether
  to print — which kept its `eprintln!` formatting, and through it Rust's
  panic-with-backtrace machinery, in the binary whether or not you asked
  to measure anything. The decision moved to compile time, where
  `--alloc-stats` already lives. A program also leaves through `libc`'s
  `exit`, and takes its threads, its text output and its heap from libc
  rather than from Rust's standard library, which trims the same kind of
  cost.

  | | before | after |
  |---|---:|---:|
  | empty `main` | 120 832 | **109 056** |
  | `println("hi")` | 130 048 | **118 784** |

  `--alloc-stats` is unchanged and still reports the same tally.

### Fixed

- **A `string` field a program keeps rewriting no longer leaks every value
  but the last.** A field is a place that outlives each allocation it holds,
  so `self.name = "value-" + n.toString()` in a loop displaces one buffer per
  iteration — and the destructor releases the field's *final* value, which is
  exactly the one that was not displaced. The rebind now releases what it
  supersedes, on the same terms the release already had: only for a field
  every store in the program fills with a fresh producer. A field one literal
  ever reaches still releases nothing, because that storage is static and
  freeing it is a fault rather than a leak avoided.

- **An HTTP response body larger than one read no longer leaks the buffer it
  outgrew.** `HttpBytes` copies into a larger buffer as the body arrives, and
  the previous one was left to a rebind that could not release it — the copy
  is still reading it when the release would run. The grow now takes the old
  buffer and frees it after the copy, so a large download costs one buffer
  rather than one per doubling.

- **A bounds check is no longer dropped on a class a C function can reach.**
  The compiler folds a field's element count into the accesses that read it
  when every allocation in the program gives that field the same count — and
  it was not counting an `extern "C" fn reset(r : Rows)`, whose body is not in
  the program and is free to replace the field with a shorter buffer. The
  access then addressed through a pointer the optimiser was entitled to treat
  as in-bounds. Such a class now keeps reading each buffer's own length.

- **A `Condvar.waitFor(…)` on a unix without `futex` waits the time it was
  given.** The fallback path napped a fixed interval once and returned, so a
  bounded wait came back in microseconds whatever it was asked for and every
  caller reading that as "the deadline elapsed" was wrong about a wait that
  never happened. Linux was never affected.

- **A network program on Windows no longer depends on something else
  starting Winsock.** Nothing in the compiler's own libraries ever called
  `WSAStartup` — the sockets worked because Rust's standard library happened
  to do it first. `std::net` is no longer on that path, so the network layer
  now primes Winsock itself, once.

- **`axle fmt` no longer deletes a method's annotations, or a loop's**
  **`@vectorize` / `@unroll`.** Both are directives the compiler acts on, and
  both were dropped silently: the formatted source still compiled, and no
  longer said what it meant. A `@vectorize(disable)` on a loop the author had
  measured came back vectorised.

- **`axle fmt` no longer deletes `pub` from a method.** Formatting a class
  or struct silently dropped the visibility marker from every method it
  contained, so a formatted library came back with its public surface made
  private — and the tool reported success. Only methods were affected: a
  top-level `pub fn` and a `pub` field were always printed correctly, which is
  what let it go unnoticed.

- **`axle fmt` no longer writes a `;` that the compiler then rejects.** A
  `match type T { … }` used as a statement gained a trailing semicolon, and
  the result did not parse — so formatting a file could leave it uncompilable.
  The value `match` was already handled; the type form is a separate
  construct and was not.

- **A compiled program links and runs again on Windows.** Every `axle build`
  on an MSVC target failed at the link with a page of undefined CRT symbols
  (`__vcrt_initialize`, `__acrt_initialize`, …): the static archives the
  compiler links are built against the static C runtime, while the link line
  asked for the dynamic one, and an image cannot have both. The link line now
  refuses the static CRT by name, so the two can no longer disagree quietly.

  The entry point moved with it. A program was entered at its own `main`,
  which skipped the C runtime's startup **and its teardown** — so an `atexit`
  hook never ran and buffered output was never flushed, which is what
  `axle profile` writes its dump from. Programs now start through the
  runtime's normal entry, which costs the C startup in every binary and is
  what makes the exit path work at all.

- **A destructor is no longer skipped when a thread that used an arena ends.**
  Thread teardown dropped the arena's bookkeeping instead of settling it, and
  dropping it runs only what has drop glue: the chunks came back, while the
  over-chunk allocations were never freed and the registered destructors were
  never run. So an arena object still live at the end of a spawned thread had
  its teardown silently skipped — whatever it held (a file handle, a socket, a
  refcounted block) was never released — and a long-running program spawning
  such threads grew without bound. Teardown now settles the same way the
  exception path already did. The guard is
  `test_teardown_runs_the_finalizers_the_thread_still_holds`, which fails on
  the previous shape.

- **`axle profile` returns, takes a project, and names what it measured.** It
  waited on the profiled program to exit, so a program with a main loop hung
  it — one line printed, nothing recorded, Ctrl-C the only way out, and the
  `--timeout` it accepted was never read. It now ends the run on that deadline
  or on Ctrl-C and reports what was measured either way, which is how a game
  is profiled. It takes a project directory or none at all, like `build` and
  `run`, and forwards `-- args` to the program. It builds with symbols kept,
  so samples resolve to function names instead of addresses. And a machine
  whose kernel refuses unprivileged sampling gets one line naming the setting
  and the command that changes it, instead of `perf`'s own advice dumped to
  the terminal — with the run's wall clock, user/system CPU split and peak
  resident set reported regardless, since those need no sampler.

- **A path query that fails says which failure it was.** `Path::cwd()` and
  `Path::exe()` answered `""` for four different conditions and the runtime
  returned `-1` for all of them: the platform declining, a name that is not
  representable as UTF-8 (Windows — NTFS permits an unpaired surrogate), a
  path past the runtime's bound, and a buffer the *caller* made too small.
  They are four codes now, named in `std::ffi::runtime`, and two of the four
  are things a caller can act on.

- **A re-assigned array or owned object releases the value it displaced.**
  `let q = [12, 13]; q = p;` allocated two buffers and freed one: the buffer
  `q` held until the store lost its last name there, and nothing owed it a
  release. The per-store reclaim that already covered a struct local now
  covers every shape it applies to.

- **A class's `string` field is released.** A field holding a string the
  object allocated — `self.name = "user-" + id.toString()` — was never freed:
  every other owning field shape is settled by its type, and a `string` is
  not. The same type holds a literal, which is static storage a release would
  crash on. The answer now comes from what the program stores: a field every
  store writes a produced string into is owned and released with the object; a
  field written from a literal, from a parameter, or from anything unproven is
  left alone. Two million objects holding one concatenated string held 67 MiB;
  they hold 3.6 MiB, which is what the same string in a local costs.

  A struct's `string` field is covered too. It needed one thing more: lowering
  parks a produced string in a temp before a literal takes it over, so the
  field reads a local and the expression alone no longer says the buffer was
  fresh. A temp the body reads exactly once is followed to what it holds.

- **A struct field may hold a buffer, and the buffer is released.** A `T[]`,
  an owned object or a `Shared<T>` on a **struct** field was allocated at
  every construction and freed at none: end-of-scope cleanup released local
  bindings and class fields, and a struct had no teardown at all. A loop
  building two million values of a struct with one `i32[]` field held 99 MiB;
  it holds 3.6 MiB now, which is what the same loop over a class costs.

  A struct with owning fields gets a destructor like a class with owning
  fields, run over the value's address when its local goes out of scope. Which
  binding owes it is decided by where the value was built, so a copy, a field
  read and a literal handed a buffer from elsewhere all keep their hands off
  it — one release per buffer, never two. A field holding a struct that owns
  something is released too, at any depth.

  A re-assignment releases what it displaces, too — `s = S { … }` frees the
  value it overwrote at the store and the final one at scope exit — and so
  does one that re-binds from another value, which used to decline the whole
  binding and leak its first buffer.

- **A struct field default may be an array again.** `a : i32[] = [1, 2, 3]`
  and `a : i32[] = i32[4](7)` were E0760 because nothing freed what each
  construction allocated. Something does, so they compile — each value gets
  its own buffer, released with it.

- **A struct field's declared type reaches its default, not only its written
  value.** A field left to its default was lowered without the slot it was
  going into, so two shapes that have no type of their own arrived wrong. A
  `T | null` field defaulted to a value is the tagged pair its slot holds
  rather than a bare value landing on the present flag, and a literal wider
  than `i32` keeps the width its field declares. Both were an internal
  compiler error rather than a diagnostic.

- **`T[N](v)` in a struct literal's field no longer fails to compile.** A
  written `S { buf: i32[4](7) }` reported an internal compiler error: the
  typed array constructor stayed the headerless inline form where the field's
  slot holds a pointer to a buffer with a `[capacity|length]` header. The
  bracketed literal `[1, 2, 3]` was already handled; both shapes now answer
  the same, in an assignment and in a struct literal alike.

- **A path past 260 characters is reachable on Windows.** `Path`'s queries and
  `std::fs`'s create and remove verbs handed the path straight to the Win32
  entry points, which cap it at `MAX_PATH` unless it is written in the
  verbatim `\\?\` form. Past that a path did not report as *too long* — it
  reported as **not there**, so a directory a program had just created read
  back as missing, and a recursive remove stopped partway through a tree it
  claimed to have removed. A long path is now resolved and handed over
  verbatim, which is what lifts the cap; the 4096-byte bound the runtime
  documents is the only one left, and it still refuses rather than truncates.

- **Re-binding an owned slot from a call releases what it superseded.** The
  reclaim required the allocation to happen at the store, so
  `buf = malloc<i8>(n)` in a loop was balanced while `buf = copyOf(src, n)`
  leaked every iteration — the same slot and the same ownership, told apart by
  whether the allocation happened here or one frame down. A call whose callee
  hands its result over is now a unique owner, for a local and for a field
  alike. A loop that refills a buffer through a helper — the shape a
  byte-stream reader takes — holds one buffer instead of one per iteration.

- **`close()` on a channel ends a pending `receive()`, as the contract said.**
  `Closeable` promises that closing a channel makes later sends fail and
  pending receives drain; a consumer parked in `receive()` on another thread
  stayed parked for the life of the process, because the close released no
  sender. It drops the channel's sending half now, so a parked receive comes
  back with the closed error and a later `send` / `trySend` is refused.

- **A static called on a generic class with no type arguments is refused.**
  `Box::kindName()` where `Box` declares `<T>` reached the linker as a call to
  a symbol nothing defines — only an instantiation carries bodies — and the
  build died in LLVM's verifier with no line to point at. Sema says so at the
  call now. Reach it through an instance of an instantiation, or make it a
  free function when it does not depend on the type parameter.

- **A `static fn` no instance method leaves reachable is refused.** A class
  could declare a `static fn m(a)` beside an instance `m(self, a)`; both call
  forms reach the instance one — `C::m(x)` builds a receiver and calls it,
  `c.m(x)` names it outright — so the static body was code no call could name,
  and a reader got the other method's answer. It is now an error where it is
  written. Two overloads of *different* arity are unaffected: that is how a
  class offers a static verb beside an instance one, and it keeps working.

- **A method resolves wherever its class is declared.** A call to a class
  declared further down the file was refused with "method not found on type
  `C`" — naming the type it had just resolved and denying the method beside
  it. It struck any use above any declaration: a static, an instance method,
  a free function, and either kind of callee. Ordering a file so every class
  sits below what it calls is no longer part of writing one.

- **`close()` on a socket, a process, a compiled pattern or a channel is
  idempotent, as the contract always said.** `Closeable` promises a program
  may call `close()` twice; a second call corrupted the heap. A standard-
  library handle *is* the address of the object behind it, and `close()` was
  handing that address back — so the safe call was the one that freed it
  twice. `close()` now releases only the resource (the socket shutdown, the
  child kill, the file descriptor) and says so as often as it is asked; the
  address is given back once, by the compiler, at the end of the scope that
  owns it. A `close()` reached on only one branch no longer leaks on the
  other, and one on a path that throws no longer leaks at all.

- **`readBytes` / `writeBytes` refuse a window outside the buffer.** The
  `(offset, len)` pair a caller passes to a file or socket stream is now
  measured against the array it addresses, and an `IOException` is raised
  when it does not fit. It was passed straight to `fread` / `fwrite` as a
  bare pointer and a count, so `readBytes(buf, 0, 1000000)` on a 16-byte
  buffer read and wrote a megabyte past its end — from Axle source carrying
  no `unsafe` of its own. A refusal rather than a clamp: a short read is a
  legitimate answer from a stream, while a window past the end is a caller
  that has miscounted, and serving a prefix hides the miscount.

- **A header you added ended in a bare LF, and only on a non-Windows build.**
  `HttpClient.header(name, value)` spelled HTTP's line terminator as a real
  line break inside a string literal rather than as `"\r\n"`. Git stores
  that break as LF and expands it to CRLF only where the checkout does, so
  the same source produced a different request on Linux and on Windows: every
  header a caller added was terminated by a bare LF inside a request whose
  other lines ended in CRLF. RFC 9112 requires CRLF; most servers tolerate
  LF, which is why nothing failed loudly. A server that does not — or a
  proxy in front of one — would have rejected or mis-framed the request.

- **A chunked response's trailer no longer stays on the connection.** A body
  framed by `Transfer-Encoding: chunked` may end with a trailer section, and
  the reader stopped at the terminating chunk without consuming it. Nothing
  saw it — the client closes after every exchange — but anything that
  continued would have begun the next message in the middle of a trailer
  field. It is now read to its end, bounded like a header block.

  A server that writes the terminating chunk and hangs up, with no blank line
  after it, has delivered a complete body — and real servers do exactly that.
  That is accepted; a close *inside* a message is still an error, and now says
  which part of the message it interrupted rather than giving one message for
  three different truncations.

- **A socket no longer destroys the bytes it reads.** `std::net`'s input
  stream returned a `string` built with a lossy UTF-8 decode, so every
  byte ≥ 0x80 arrived as U+FFFD — any binary payload was corrupted before
  the caller saw it, silently. The boundary now reads into a caller-owned
  buffer and reports a count.

- **A response header after a non-ASCII one is read correctly.** Header
  lookup located a field by scanning bytes and then sliced the result by
  *character* index. A field value carrying a byte above 0x7F — which the
  HTTP specification permits, and which real servers send — shifted every
  field after it, so a `Content-Length` could come back wrong or raise out
  of a call that never declared it.

- **`--incremental` now works on a workspace.** The flag was read only on the
  single-file path, so a project with a path dependency — which is most of
  them — rebuilt from scratch every time even when nothing had changed. The
  cache key now folds every crate in the build: its source, its name and kind,
  its dependency edges, and its own `[link]` libraries and search paths.

  It stays conservative in the one direction that matters: it may cost you a
  rebuild you did not need, and it will not hand you a stale binary. Editing a
  dependency's source, editing the root, changing the optimisation level or the
  output path, or moving a library from one manifest to another all miss the
  cache — and so does a rebuilt stdlib, runtime or TLS archive, which the key
  identifies by the file the link would take, its size and its modification
  time. `axle run` still always builds fresh.

### Breaking

- **`setEnv` / `unsetEnv` are refused once your program has created a
  thread**, and the refusal raises `IllegalStateException` rather than
  passing silently. `getenv` hands back a pointer *into* the environment
  table and a write frees the string it replaces, with no lock either side
  could join — so a read racing a write is a use-after-free, and a silent
  one, because the bytes are usually still there. Refusing the write closes
  that window by construction instead of guarding it. Set what a program
  needs before it spawns; a value decided later belongs in the program's own
  state, not in the environment.

- **`std/log` stamps milliseconds since the epoch, not an ISO-8601 time.**
  A line now reads `[1757030400123] [INFO] message`. The raw figure still
  sorts lexicographically, which is what a log reader wants of it, and this
  logger does not carry a civil-time conversion. A tool that parsed the old
  stamp needs updating. The whole line, terminator included, still reaches
  stderr in one write, so two threads logging at the same moment cannot
  interleave inside a line.

- **`parentPid()` answers `0` on Windows.** The id of the creating process
  lives in a structure only the snapshot API walks, and that walk names a
  *reused* id as readily as a live one — a parent that has exited leaves its
  number to somebody else. `0` is the honest answer rather than a number that
  may belong to an unrelated process. Unix is unchanged.

- **An environment value longer than 32 KiB reads as unset, and a
  command-line argument longer than 4 KiB reads as `""`.** Both are refused
  rather than cut: a truncated path names a different directory and a
  truncated argument is a different argument, and either would be acted on.
  `hasEnv` still reports such a variable as present, which is what tells this
  case from a genuinely absent one.

- **`std::net`'s HTTP surface is the client, and the verb is the method.**
  `HttpRequest` and `client.send(request)` are gone. The verb is no longer a
  string validated at run time against a closed set of seven — it is the method
  you call, so an unknown verb is not writable and `IllegalArgumentException`
  leaves those signatures:

  ```axle
  let body : string = HttpClient::get(url).body();

  let bounded : string = HttpClient::request(url)
      .timeoutMillis(3000)
      .get()
      .body();

  // An instance is for a configuration several requests share:
  let client : HttpClient = new HttpClient();
  client.timeoutMillis(5000);
  client.header("Accept", "application/json");

  let res : HttpResponse = client.get(url);
  if (res.status == 200) { print(res.body()); }
  ```

  `get` / `post` / `put` / `delete` answer an `HttpResponse` rather than the
  body as text — `res.body()` is the one-call migration — and `head`, `patch`
  and `options` join them. `HttpResponse.status` and `.length` are read as
  fields; `statusCode()`, `bodyLength()` and `isSuccess()` are gone, the last
  because `res.status == 200` says which code it accepts where a predicate hid
  the range. Timeout and default headers are set once on the client and
  inherited by every request it makes.

- **`std::net`'s stream classes are renamed and speak bytes.**
  `InputStream` / `OutputStream` become `SocketInputStream` /
  `SocketOutputStream`, which also ends a name collision: `std::io`
  already declared *traits* of those names with a different contract, and
  importing both into one file picked whichever module came first.

  The byte methods are the contract, and they are `std::io`'s shapes:
  `read() : i32`, `readBytes(buf, offset, len) : i64`, `skip`,
  `available`, `write(b)`, `writeBytes(buf, offset, len)`. The old text
  calls are still there under new names — `readString(max) : string` and
  `writeString(data)` — and are now the only place bytes are read as
  text. Migration is mechanical:

  ```axle
  let inp : SocketInputStream = peer.getInputStream();   // was InputStream
  let s : string = inp.readString(64);                   // was inp.read(64)
  out.writeString("hello");                              // was out.write("hello")
  ```

- **`HttpClient::getAsync` / `postAsync` answer a `Task<string>`, not a
  `Future<string>`.** Migration is one verb: `await HttpClient::getAsync(u)`
  becomes `HttpClient::getAsync(u).join()`, and inside an `async fn`
  `join()` suspends exactly as the `await` did. `.timeout(ms)` was a
  `Future<T>` method and has no `Task<T>` twin — put the deadline in the
  option record the call takes,
  `HttpClient::getAsync(url, RequestOptions { timeoutMillis: ms })`, which
  bounds the socket rather than the wait and so also covers a peer that
  answers slowly rather than not at all. These two are statics and take no
  receiver, so what an instance is configured with never reaches them.

  A `Future<T>` is what calling an `async fn` mints. These two are
  ordinary static functions handing work to a thread, and the stdlib
  metadata carries no coroutine frame across the library boundary — so
  the joinable form is the one that exists.

- **A struct field default must be a constant (E0760).** A default is
  evaluated at every literal that omits the field, in that literal's scope —
  it stands in for what you would otherwise have written there. So a default
  that read a name read whatever that name meant at the *site*: a module
  binding in one function and a local of the same name in another, with the
  declaration saying neither and nothing reported. Those declarations no
  longer compile.

  Accepted: literals, operators over them, a `::` path such as `Mode::On`,
  and a literal of another struct built from those. A default that reads a
  binding, calls, allocates, or is an array literal is E0760 at the
  declaration. Migration is to write the value at the literal instead — the
  site is where it was being evaluated all along — or to hoist it to a `::`
  path, which no local can shadow:

  ```axle
  struct S { a : i32 = g; }          // E0760
  struct S { a : i32 = Cfg::A; }     // a namespace, so one meaning everywhere
  ```

  A **class** field keeps the freedom, because its default is prepended to
  every constructor body — one place, one scope — so
  `px : i32[] = malloc<i32>(8)` is still legal there.

- **A distribution now ships four static archives, not two.**
  `libaxle_tls.a` / `axle_tls.lib` — TLS for `https://` — and
  `libaxle_reactor.a` / `axle_reactor.lib` — the IO event queue behind
  `async` — join the stdlib and runtime archives. The compiler passes all
  four on every link line and refuses to build without any of them, and a
  program that uses neither `https://` nor `async` still pays nothing for
  them: the linker's unit of inclusion is the object, so an archive no
  symbol reaches weighs zero. A packaging script or a self-built toolchain
  that copies fewer must be updated — build them with
  `cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor`.

- **`new BoundedChannel(0)` buffers one value instead of pairing a sender with
  a receiver.** A capacity of zero used to mean a rendezvous — `send` returned
  only once a receiver had taken the value in the same handoff. The channel now
  reads a capacity below one as one, so that `send` returns as soon as the
  value is queued. Only the zero capacity is affected; every other capacity
  behaves as before. A program that used `BoundedChannel(0)` as a synchronisation
  barrier should use a `CountDownLatch`, which is the primitive for that.

## [0.12.1] - 2026-09-02 — Minor fixes

### Fixed

- **A buffer handed back by a getter is no longer freed by its caller.** A
  method that returns storage its object still owns gave the caller a value
  nothing else in that scope named, and the caller released it — once per call,
  and once more when the object was destroyed:

  ```axle
  class Frame { pixels : i32[]; pub fn pixels(self) : i32[] { return self.pixels; } }

  fill(f.pixels(), i);            // ← the frame's own buffer, freed here
  ```

  A release is now filed only against storage this body can be shown to have
  obtained — an allocation made here, a call proven to hand back a fresh value,
  an `own` parameter transferred in. A call nothing proves fresh is released by
  nobody, which leaks rather than double-frees.

  The proof runs through the call graph, so a chain hands ownership on link by
  link: `fn wrap() : i64[] { return fresh(); }` gives its caller a buffer to
  release, and every single-owner return carries it — a `T[]`, a `Weak<T>`, an
  enum or struct value, not only a heap object.

- **A `catch` handler that neither yields a value nor exits is refused.** In
  value position, `expr catch e { … }` binds what the handler hands back — and
  a handler that hands back nothing left the binding written on no path:

  ```axle
  let p : Port = new Port(-1) catch e { Console::println("recovering"); };
  p.close();   // ← read of a binding nothing wrote; the program trapped
  ```

  It is now E0001 at build time. `catch e { exit(101); }` still compiles: that
  handler hands nothing back either, and is correct precisely because control
  never reaches the read. The two are the same shape, and what separates them
  is that `exit` never returns — a fact the compiler now asks instead of
  leaving to you.

- **A concatenated array is released again.** `let c = [ ...a, ...b ];` built a
  fresh buffer that nothing ever freed — and for a `Shared<T>` element type,
  the per-element reference the concat takes was never given back either, so
  the referents leaked too:

  ```axle
  let all : Shared<Node>[] = [ new shared Node(1), ...src ];
  ```

  A leak faults nothing and changes no answer, so only a counted run sees it.
  Concatenation now states its provenance like every other allocation, and both
  the buffer and its element references come back.

- **A `pub static` field of a `pub` class is now readable from a dependent
  crate.** The path resolved to the *type*, so the read came back typed as the
  class:

  ```axle
  // crate liba
  pub class Flags { pub static RESIZABLE : i32 = 1; }

  // crate app
  use liba::Flags;
  let x : i32 = Flags::RESIZABLE;   // ← Type mismatch: declared i32, initializer is Flags
  ```

  A static field is a global named `Class::FIELD`, and no `use` ever names one
  — you import the class and write `Flags::RESIZABLE` — so the entry has to
  travel with the class, and it did not. The whole point of a class-qualified
  static is that a published constant needs no `WINDOW_` prefix in its name;
  until now that held only inside the crate that declared it, and a library had
  to publish a top-level `const` beside every one.

  It reads under an import alias too (`use liba::Flags as F;` then
  `F::RESIZABLE`). A `pub(file)` static stays private across the boundary, like
  a `pub(file)` method.

- **A `match` written as the last thing in a value-returning function now
  compiles, in both of its shapes.**

  ```axle
  fn pick(m : i32) : i32 {          // every arm returns
      match m { 7 => { return 70; } _ => { return 0; } }
  }

  fn mixed(m : i32) : i32 {         // one arm returns, one yields
      match m { 1 => { return 11; } _ => 22 }
  }
  ```

  The first handed back nothing — the value the signature asks for is produced
  by the arms — and routing that into the function's `ret` produced a module
  LLVM refuses. The second was worse and silent: an arm that returns has no
  value to be typed by, so the whole `match` was typed as if it had none, the
  `22` was dropped, and the function ran off its own end. **A function running
  off its end is undefined behaviour, and undefined behaviour is not local** —
  in one measured program the optimiser used it to delete the exit edge of an
  unrelated `for` loop, and the binary hung.

  A `match`'s type now comes from the arms that yield one; an arm that returns
  contributes nothing, and is not measured against the others. The same shapes
  written with `if` had always worked, because an `if` is a statement and is
  never read as a function's tail.

- **A reassignment no longer takes the aliases of the name it moves.** Writing
  `a = c` when another binding still reads `a`'s buffer released that buffer
  twice, or not at all, depending on where the store was written:

  ```axle
  fn run(n : i32) : i32 {
      let a = malloc<i64>(4);
      let b = a;                  // one buffer, two names
      let c = malloc<i64>(4);
      if (n > 0) { a = c; }       // ← aborted: free(): double free detected
      return b[0] as i32;
  }
  ```

  `let b = a` and `a = c` look alike and are opposites. The declaration makes
  one storage out of two names, and collapsing them is what keeps the buffer
  from being freed twice. The store collapses nothing: `b` still holds the old
  buffer's address, and that buffer still owes exactly one release. Both were
  handled as the declaration, so the buffer `a` left behind lost its releaser —
  a leak at a top-level store, and a **double free** when the store sat inside a
  branch, where the ledger never saw it at all.

  A reassignment now moves the one name it names, and the release of the buffer
  it leaves passes to a binding that still reaches it — freed once, at that
  binding's own scope exit. Where no name is left the buffer is abandoned and
  leaks, as `a = malloc(...)` over a live pointer always has. A `free` you write
  by hand follows the name, so `a = c; free(a);` releases `c`'s buffer once and
  not twice.

  The same shapes over an object, a `Shared<T>`, a `Weak<T>`, a string, an array
  of arrays, an `own` argument, in a loop, across a `break`, through a swap and
  a three-way rotation are all covered by the matrix under
  `tests/samples/compile_pass/memory/realias_*.axle`.

- **A value crossing into a declared slot now arrives in the shape that slot
  holds — including a struct literal's field.** Two programs failed to compile,
  each with an internal `store_at` codegen error naming two LLVM types:

  ```axle
  enum Kind : i32 { None = 0, Quit = 1 }

  struct Event {
      kind  : Kind;   // an enum-typed field
      stamp : i64;    // a wider field than the value written into it
  }

  fn record(n : i32) : Event {
      return Event { kind: Kind::Quit, stamp: n };
  }
  ```

  Both halves were the same omission seen from two sides. An enum-typed field
  was handed a bare discriminant where the slot holds the enum's aggregate,
  because a variant reference produced a value that disagreed with its own
  type and every position an enum could cross into owed it a repair — a repair
  the field literal had never been given. A narrower expression in a wider
  field was stored at its own width, because assignability widens (`stamp` is
  `i64`, `n` is `i32`) and the literal, unlike a `let` and an assignment, did
  not reconcile the two.

  A variant reference now carries the enum's layout at the point it is
  produced, so no consumer has to lift it, and a field literal reconciles its
  width against the field's declared type. Programs that hit either error
  compile; programs that already compiled are unaffected.

## [0.12.0] - 2026-08-31 — Method visibility, class field initialisers and `static` fields

### Breaking

- **A method now sits on the visibility ladder, like a field.** One rule
  governs both halves of a class: a member is its declaring class's own unless
  a marker widens it, and the marker is the same word in both places.

  ```axle
  class Cache {
      entries : i32 = 0;                       // the class's own
      pub(file) hits : i32 = 0;                // every declaration in this file

      fn grow(mut self, n : i32) { … }         // the class's own
      pub(file) fn stats(self) : i32 { … }     // every declaration in this file
      pub fn get(self, k : string) : i32 { … } // everywhere
  }
  ```

  **Migration:** a method called from outside its class needs a marker. That
  includes a call from `main`, and from a sibling class in the same file — the
  unmarked rung is the *class*, not the file, which is what leaves `pub(file)`
  a rung worth writing. The compiler names each one (E0004), so building the
  program lists the work.

  Two members are exempt, and neither takes a marker: a **constructor** (a
  class you can name is a class you can build) and a **trait member**, which is
  as visible as the trait — so a method implementing a trait's contract stays
  reachable on the receiver's own type, not only through the trait.

  What this replaces: method privacy used to be spelled by *renaming* — a `__`
  prefix, refused from outside by E0519. That code is retired. The prefix keeps
  its three other jobs and still reads as internal, and the stdlib's helpers
  keep their names; what changed is that privacy is now a rung, so promoting a
  helper no longer means editing every call site, and `pub(file)` on a method —
  previously inexpressible — now exists. Writing a widening marker on a `__`
  name is refused: the name and the marker would say opposite things.

  The standard library declares its own rungs under the same rule, and the
  surface a program can reach is the set it could reach before: what was
  callable stays callable, and what the `__` prefix refused is now refused by
  the rung it carries.

### Added

- **A class field may carry an initialiser.** `n : i32 = 5;` on a class field
  now runs, where it was refused (E0746, retired):

  ```axle
  class Config {
      pub(file) retries : i32 = 3;
      pub(file) name : string = "axle";

      constructor(retries : i32) {
          self.retries = retries;   // the constructor may still overwrite it
      }
  }
  ```

  The initialiser is prepended to every constructor body, in declaration order,
  after a leading `super(…)` — so it is evaluated in the class's own scope (a
  `pub(file)` helper called from it resolves) and the constructor's own
  statements win over it. A class that declares an initialiser and no
  constructor gets one, so `new Config()` runs the initialisers rather than
  leaving the fields zeroed.

  A struct's default is unchanged: it is evaluated at the literal that omits the
  field, which is that shape's construction site.

- **A class may declare a `static` field.** One slot for the class rather than
  one per instance, read through the class:

  ```axle
  class Limits {
      static MAX_SIZE : i32 = 1024;
      static NAME : string = "axle";
  }

  fn main() : i32 { return Limits::MAX_SIZE; }
  ```

  It takes no space in an instance and no GEP offset. It requires a constant
  initialiser — nothing constructs a class-level slot per object, so there is no
  later moment at which it could be given a value — and that value is
  materialised at each use, which makes a `static` field a class-scoped
  **constant** today; assigning to one has no form yet.

  `static` is written after the visibility (`pub static MAX : i32 = 1024;`),
  like every other field modifier. A `struct` field and an `enum` variant refuse
  it: a struct is a value with no class behind it, and a variant is not storage.
  Both were previously consumed by the parser and dropped, so the modifier read
  as accepted and meant nothing.

### Fixed

- **A read after a bulk write, or after a call, now sees what was written.**
  The compiler remembers values it has already loaded so it can answer a second
  read of the same place without going back to memory. What it did not do is
  forget them when the memory underneath moved: filling or copying a buffer, or
  calling into the runtime — which may reallocate a buffer you still hold a
  pointer to — left those remembered values in place. A later read could answer
  with the value from *before* the write, and nothing said so.

  ```axle
  let buf : i32[] = malloc<i32>(4);
  let seen : i32 = buf[0];   // remembered
  fill(buf, 7);              // the memory moved underneath it
  return buf[0];             // could still answer the old value
  ```

  Both are now the writing operation's own responsibility rather than something
  each site had to remember, so the answer is the written one — at every
  optimisation level, since a value forwarded in place of a load is not
  something a later pass can recover. The extra reloads this costs land in
  unoptimised builds only; above `-O0` the optimiser was already collapsing
  them, from the memory as it really is.

- **An object the standard library built is now dispatchable in your own
  code.** Passing a stream you obtained from the library to a function of yours
  typed by the trait linked, ran, and aborted:

  ```axle
  fn drain(s : InputStream) : i32 ! IOException { … }

  let src : InputStream = new File(path).openRead();
  let n : i32 = drain(src);
  // axle: trait dispatch: receiver __type_id matched no implementor
  ```

  The two halves are compiled separately — the library allocates the stream
  inside its own module, while the dispatch that selects the method body is
  built where you wrote the call — and each was labelling the object's class
  with a number that only meant something inside itself. Every case missed, on
  a receiver whose class plainly implements the trait, and nothing was refused
  at build time. The label is now derived from the class's name, which means
  the same thing everywhere, so `is` checks and trait calls answer across that
  boundary. Programs that only ever built and dispatched objects within one
  module were never affected.

- **A standard-library class is now seen to implement the traits it
  declares.** Each stdlib source is analysed on its own, so a supertype
  declared by a sibling module — `class Socket : Closeable`, where `Closeable`
  lives elsewhere — did not resolve, and was dropped in silence rather than
  reported. The exported class then carried no trait at all: an unclosed
  `Socket` was never reported as a resource leak, and a stdlib value was not
  recognised where its trait was expected. The silence is now bounded by what
  is actually knowable, so those names resolve and the ones that genuinely do
  not exist are reported instead.

  **What you may notice:** the unclosed-resource diagnostic (E0511) now fires
  on standard-library resources it never reached — a `File` or a stream left
  unclosed. That is the enforcement the documentation already describes; pair
  the open with `defer f.close();` as it shows.

  A stdlib **handle** class — `Pattern`, `Socket` — is exempt, and always was
  in substance: the compiler emits a single scope-exit release on the sole
  owner of the handle, so asking for a visible `close()` would be asking for a
  call it already writes.

- **Re-binding a `T[]` array now writes the buffer it names.** A binding
  declared `T[]` and initialised from an inline constructor took the
  initialiser's fixed shape, so the slot became inline storage:

  ```axle
  let a : i32[] = i32[8](0);
  let b : i32[] = malloc<i32>(4);
  b[0] = 100;
  a = b;        // stored a pointer over the first elements
  a[0] = 35;    // still wrote the inline array
  return b[0];  // 100, not 35 — and b's buffer leaked
  ```

  Nothing was refused and nothing faulted: the write landed beside the buffer
  and the reads answered from the wrong memory. A binding the body ever
  re-binds now keeps exactly the type its declaration wrote, and its
  initialiser is materialised as a real buffer. Its bounds checks read the
  runtime length instead of a compile-time count, which is the cost of the
  binding being re-bindable at all; a binding that is never re-bound is
  unaffected.

- **A method call on a `T | null` receiver is refused rather than compiled.**
  `s.speak()` on a `Speaker | null` passed `axle check` and the produced binary
  faulted: the trait path dispatches by loading the receiver's type tag, and
  nothing had rejected the null. The rule now runs once, above the dispatch and
  for every receiver kind, so a concrete and a trait-typed receiver answer the
  same question — and the diagnostic names the null instead of reporting a
  parameter-slot mismatch on `self`.

- **A `T | null` field over a value payload keeps what was written into it.**
  `Point { tag: 7 }` on a `tag : i8 | null` field read back as `0`, and
  `tag != null` still answered true. That nullable is the tagged
  `{ present, value }` pair; a bare value stored into the slot landed on the
  present flag, so the flag became the low bit of the value and the value
  became `0` — a wrong answer with no diagnostic and no fault. A `let` was
  unaffected, which is why it went unseen.

  The wrap is now stamped once, where an annotated `let`, a struct literal's
  field and an assignment's right-hand side already share their coercion, so
  the three spellings cannot answer differently.

- **`obj?.field` reaches a field of any type.** `b?.value` on an `i32` field was
  refused — and refused by *codegen*, on an expression the author wrote, where a
  spanned diagnostic would belong if the form were genuinely unsupported. It was
  not: `x?.f` has type `typeof(f) | null`, which over a value payload is the
  tagged pair the nullable ternary and the `?.` method path already build. The
  field path now builds it through that same wrap, so a present `0` and an
  absent value stay distinguishable.

- **`obj?.method()` works on every receiver kind.** The safe form resolved on a
  primitive receiver and nowhere else — the guard binds the receiver to a temp,
  and the class and trait paths refused it as still nullable. It now reaches a
  class, a trait and a `struct` receiver alike, and reaches the *payload* in
  each: a `T | null` over a value type is a tagged pair in memory, and the guard
  now proves its temp non-null rather than relabelling it, so the read peels the
  tag instead of handing the method the pair's address.

- **An array whose address is handed out no longer lowers to an overlapping
  `memcpy`.** `&a` can rebind `a` with no assignment the write scan can see, so
  two names for one buffer read as provably distinct and the array-copy idiom
  emitted a `@llvm.memcpy` over overlapping memory — undefined behaviour. Such a
  binding now has no provable origin and the idiom declines.

- **A string local whose address is handed out is no longer freed at scope
  exit.** Same shape, opposite cost: the local was flagged an exclusive owner, so
  the scope-exit release freed whatever the pointer had last stored there.

- **An owned value passed straight into a call is released.** `sum(make(), 3)`
  leaked its buffer on every call, where `let b = make(); sum(b, 3)` did not —
  and the same held for an owned object, `take(mk(k))`. A value that never
  became a binding had nothing to release it, so `f(g())` and `f(new T())` grew
  the heap for the life of the program.

  It is released where the call is the whole statement — `let t = f(g());`,
  `f(g());`, `return f(g());`. Three shapes keep the old behaviour, for one
  reason: releasing them would mean moving an evaluation, which is a changed
  program rather than a fixed one. An argument to a call nested in a larger
  expression; one evaluated conditionally (behind `&&`, inside `? :`); and one
  that sits after an argument which can itself do something — `f(g(), make())`
  releases nothing, because giving `make()` a name ahead of the statement would
  run it before `g()`.

- **A constructor that stores a field twice releases the value it displaces.**
  The second store leaked the first, once per construction — so a field
  initialiser the constructor then assigns over (`buf : i64[] = malloc<i64>(4);`
  beside a `constructor() { self.buf = ...; }`) leaked its buffer on every
  `new`, and so did the same two stores written by hand. A scalar default cost
  nothing; one that allocated grew the heap for the life of the program.

- **The runtime aborts with a diagnostic when the OS refuses a thread.**
  `RLIMIT_NPROC`, an exhausted address space or a container's pid cap made
  thread creation panic across an `extern "C"` boundary, which is undefined
  behaviour. The refusal now aborts and names the OS error, the same contract
  the allocator-failure and handle-exhaustion paths beside it already took.

## [0.11.0] - 2026-08-30 — Ports and `@target` for per-platform code, and fields private by default

### Added

- **Ports — one module path, one implementation per backend.** Axle has no `cfg`
  expression language: a compilation unit is the closure of a file's `use` edges,
  and a boolean attribute grammar over arbitrary code would be a second language
  model beside that one. A crate instead declares its backends in `axle.toml`,
  and a module path resolves to a different file depending on the target:

  ```toml
  [port.win32]
  when = { os = "windows" }
  dirs = ["win32"]

  [port.x11]
  when = { os = "linux" }
  dirs = ["x11"]
  ```

  `use crate::video::sys_window;` then reaches `video/win32/sys_window.axle` or
  `video/x11/sys_window.axle`, and the source that imports it names neither. Two
  checks hold the arrangement honest: every port must provide every seam the
  crate promises, and two ports implementing one seam must offer the same
  surface — a function one backend exports and the other does not is caught
  before the other target is ever built.

- **`@target(…)` — the same rule at a declaration's granularity.** When what
  differs is one declaration rather than a whole module, a seam is ceremony:

  ```axle
  @target(os = windows)
  fn pageSize() : i32 { return systemInfo().dwPageSize as i32; }

  @target(os = linux)
  fn pageSize() : i32 { return sysconf(SC_PAGESIZE); }
  ```

  The filter runs before a single name is registered, which is what a boolean
  expression could not do: a declaration this target does not select never
  typechecks, so it may call an API this target does not have. Two declarations
  of one name do not collide, because only one survives. The axes are closed —
  a key nothing recognises is E0757 rather than a declaration that silently
  applies nowhere.

- **`target::os` and `target::arch` — the same facts, as a value.** When the
  declaration exists everywhere and only its answer changes, annotating a pair
  of them is ceremony for a one-line difference:

  ```axle
  let sep : string = match target::os {
      TargetOs::Windows => "\\",
      TargetOs::Linux | TargetOs::Macos => "/",
  };
  ```

  Both lower to a literal before any pass sees them, so the backend keeps one
  arm. The variants are the axis's whole value set, so the `match` is exhaustive
  with no `_` arm and a spelling no target has is an unknown-variant error rather
  than an arm quietly never taken.

- **`axle ports` and `axle check --target`.** The mechanism's own strength hides
  the seams: an import that never names a backend cannot be told from an ordinary
  one by reading the file. `axle ports` prints, per crate, the promises, each port
  with its predicate and directories, which one is active, and a matrix of
  seam × port naming the file to write for every hole. `axle check --target
  x86_64-unknown-linux-gnu` analyses the *other* backend's source from here, with
  no cross toolchain and no backend — which is how a Windows host finds a typo in
  its X11 port.

- **A dependency's `pub const` is an item a `use` can bind.** `use mathx::TAU;`
  reported an unknown name for a declaration the dependency had marked `pub`: the
  export table was built from the declaration kinds that had a home in it rather
  than from what `pub` means.

### Changed

- **A diagnostic names the file that produced it.** Every file of a crate used to
  be concatenated into one string before the compiler saw it, so an error raised
  in an imported module was reported against the file named on the command line,
  at a line counted from a text nobody wrote — for a two-file project, the wrong
  file and the wrong line. `build`, `run` and `check` now compile a unit of files
  that each keep their own path and line numbering, in a single-crate project and
  across a workspace alike.

### Breaking

- **A field is private until you say otherwise.** Axle has advertised field
  privacy since the beginning and enforced it nowhere: every file of a crate
  was merged into one translation unit before the compiler saw it, so "same
  module" meant "same compilation" and every field of every class was
  reachable from every file. The rule is now real, and it is a ladder:

  | marker | who reaches the field |
  |---|---|
  | *(none)* | the class that declares it — for a `struct`, the file |
  | `pub(derived)` | that class and every type deriving from it |
  | `pub(file)` | the file the class is declared in |
  | `pub(crate)` | the crate |
  | `pub` | everywhere, across the crate boundary |

  The places nest, so each rung admits everything the one before it did.
  `pub(derived)` is the one rung that names a set of types rather than a
  place; it covers subclasses and trait implementers alike, and replaces the
  `protected` a Java habit would reach for — Axle's version grants nothing to
  the file or the crate, only to the heirs.

  **The unmarked rung follows the declaration form.** A class hides its state
  behind its methods, so an unmarked class field belongs to that class. A
  struct *is* its state, so its unmarked fields belong to the file — which is
  why plain data keeps working:

  ```axle
  struct Vec2 { x : f64; y : f64; }        // unchanged: usable from this file

  class Account {
      pub owner       : string;             // everywhere
      pub(crate) tag  : i64;                // this crate
      pub(file) cache : i64;                // this file
      balance         : i64;                // this class only
  }
  ```

  **What to change in your code.** A class field that a free function or
  another file reads now needs a marker, and the compiler tells you exactly
  which one — E0004 names the field, the class that declared it, the rung it
  sits at, who that rung admits, and the markers that widen it:

  ```
  Cannot access field `value` of `Counter` - it is unmarked, so only
  `Counter` itself reaches it.
  Help: Mark it `pub(derived)`, `pub(file)`, `pub(crate)` or `pub` on its
  declaration to widen it.
  ```

  Write the narrowest marker that compiles, not `pub` everywhere: `pub(file)`
  in a single-file program, `pub(crate)` for a field genuinely shared across
  a project's modules.

  Two things deliberately stay open: a `S { … }` literal may still initialise
  a field the site cannot otherwise reach, and methods carry no visibility of
  their own.

### Fixed

- **`axle fmt` no longer deletes what it cannot print.** Three ways it
  returned a source its author did not write:

  - A brace literal's spread was dropped — `Material { r: 1.0, ..made(log) }`
    came back as `Material { r: 1.0 }`, which discards the initialiser for
    every field the literal does not name. Where the remaining fields had
    defaults, the result compiled and meant something else.
  - A blank line between two class members was removed, because the
    separation was measured at the member's body brace instead of at its
    `fn` / `constructor` / `drop` keyword — and there is never a blank line
    between a signature and its own brace.
  - An argument list you had stacked was collapsed whenever it fitted on one
    line. Width is not the only thing a list is judged on; a list whose `(`
    is followed by a newline now stays stacked, and every other list is laid
    out by width as before.

- **A `T[]` local declared and not yet assigned no longer segfaults on release.**
  A released array's header sits 16 bytes below its buffer, and both release
  paths computed that address before testing the pointer — so a null buffer
  became a read at `-16`.

- **A `defer` body runs while the bindings it names are still whole.** The
  deferred body and the scope's releases were one sequence ordered by two rules,
  so a body reading an owned local could run after that local had been dropped.

- **An inherited field is at one offset.** The layout pass permutes a record's
  fields to close padding holes and permuted a base and its subclass
  independently, so one inherited field sat at two offsets: a base method
  addresses it through the base's arrangement and runs on a derived instance,
  and the write landed at whichever the callee was compiled against. Nothing
  went red — the write happened, to the wrong bytes.

- **An annotation above a `struct` method is read.** A class body carried it
  out and a struct body dropped it, so the two forms disagreed on whether an
  annotation above a method means anything, and the answer for a struct was
  silently no.

## [0.10.1] - 2026-08-28 — `match` on text, `string.byteLength` and trait implementations held to their `!` contract

### Added

- **`string.byteLength`.** `s.byteAt(i)` reads an octet and `s.length` counts
  characters, so `length` was the wrong bound for a byte walk — short by the
  number of multi-byte characters — and there was no right one you could
  write. `byteLength` is that bound:

  ```axle
  let s : string = "héllo";
  s.length      // 5 — characters
  s.byteLength  // 6 — octets

  let i : i64 = 0;
  while (i < s.byteLength) {
      let b : i32 = s.byteAt(i);
      i = i + 1;
  }
  ```

  It costs nothing to read: a `string` already carries its byte count in a
  header, so the property compiles to that read with no call — unlike
  `length`, which scans.

- **`match` on text.** A `string` or `char` scrutinee now matches literals
  of its own kind, so branching on a command name is a `match` rather than
  an `if` chain of `.equals(…)` tests:

  ```axle
  match command {
      "start" => start(),
      "stop"  => stop(),
      _       => usage(),
  }
  ```

  String arms compare **content**, so a string assembled at runtime
  matches the literal it equals. A `string | null` scrutinee is guarded:
  an absent value simply matches no literal arm. Or-patterns
  (`"ping" | "pong"`) and `char` ranges (`'a'..='z'`) work as they do for
  integers. A `match` on text still needs a `_` arm — the compiler cannot
  prove a set of strings covers every string.

- **Duplicate literal arms are reported.** `match x { 0 => a, 0 => b }`
  used to compile, with the second body silently unreachable. It is now an
  error naming the arm. The check is per-value, so `0 => …, 0 | 1 => …` is
  still accepted: the second arm answers for `1`.

### Fixed

- **A class can now implement a standard-library trait that throws.** Any user
  class implementing `InputStream`, `OutputStream` or `Closeable` was rejected
  with E0029 — *"throws a checked exception not declared by the contract"* —
  even when it declared exactly the `! IOException` the trait declares. The
  contract's `throws` names were dropped on the way into `stdlib_meta.bin`, and
  a contract that could not be read was treated as one permitting nothing. The
  diagnostic still fires on an implementation that really does throw more than
  its trait promises.

- **`axle fmt` no longer breaks a file carrying a function type.** A field
  declared `extern "C" (ptr, u32) => i64` came back as
  `extern "C" fn(ptr, u32): i64` — a spelling the grammar has never accepted,
  so formatting made the file uncompilable. Function types now render in the
  surface form, and the formatter's output is checked by re-parsing it rather
  than only by re-formatting it.

- **A standard-library method's `!` set is now its complete contract.** The
  library used to be compiled under a permissive rule: only a `@checked`
  family had to appear in a signature, so a `RuntimeException` — an
  `IndexOutOfBoundsException` from a string cut, say — could reach you from a
  standard-library call that listed nothing. The asymmetry ran the wrong way:
  the code you cannot see, and call the most, was the code checked least, and
  what it hid surfaced in your program at run time as an exception no `catch`
  was written for. The library is now held to the same rule your own modules
  are. Nothing in your code changes; what changes is that a `!` set you read is
  the whole answer.

  `@checked` is unaffected in spelling but no longer decides anything — every
  family is attested now, so a checked branch and an unchecked one carry the
  same obligation. Read it as documentation.

- **A class built in one standard-library module is read correctly in the
  next.** Field accesses carry a type-based alias tag, and that tag was
  named after the type's internal id — a number assigned per compilation.
  The standard library compiles module by module and the results are
  merged, so one tag named one class in one module and a different class
  in another; after the merge the optimiser was told that two unrelated
  field reads had the same type, and believed it at every level above
  `-O1`. A field then answered with another object's bytes: in the HTTP
  client, a body's length came back as a number in the hundreds of
  billions and the next allocation failed. The tag now carries the type's
  name, which is the same in every module that compiles it.

- **`async fn` works as a class method.** Both forms were broken, in two
  different ways. A `static async fn` failed to build at all: the call was
  left pointing at the coroutine's resume entry while still carrying the
  caller's arguments, and the compiler stopped on an LLVM verification
  error. An `async fn` with a receiver did build — and answered wrong,
  reading every `self.field` off the coroutine's frame instead of the
  object, because the receiver alone was never moved onto that frame.
  Free `async fn`s were unaffected.

### Breaking

- **`@checked` is removed.** The annotation marked an exception root as one a
  *lenient* rule still forced into `!` signatures — a rule that no longer
  exists now that every family is attested everywhere, standard library
  included. It therefore decided nothing, and a marker that looks like it gates
  something while gating nothing is worse than none.

  **Migration:** delete the annotation. Nothing else changes — the exceptions
  that carried it keep their hierarchy, their `catch` behaviour and their
  obligations, which are the same obligations every other throwable already
  had.

  ```axle
  @checked                        // ← delete this line
  exception TransportError {}
  ```

- **A trait implementation may not raise outside its contract.** A method
  implementing a trait must declare a `!` set within the trait method's, for
  *every* family rather than only the branches `@checked` used to name. A call
  through a trait-typed receiver sees the contract and nothing else, so an
  implementation that can raise more hands the caller an exception no `catch`
  was written for.

- **A `const string` in pattern position now compares instead of
  binding.** `const START : string = "start"; match cmd { START => … }`
  previously treated `START` as a *new binding*, which matches everything —
  so that arm ran for every input and nothing said so. It now compares
  against the constant's value, the way an integer, `bool` or `char` const
  already did. Code that relied on the old behaviour was relying on a bug;
  to bind, use a name that does not shadow a `const`.

- **A range pattern's two bounds must agree in kind.** `'a'..9` mixes a
  character with a number; both lower to a 32-bit integer, so it used to
  compile into a comparison that ran and meant nothing. Write `'a'..='z'`
  or `0..=9`.

## [0.10.0] - 2026-08-26 — Bare `println`, number methods replacing the static utility classes, and `pub use`

**One backing, one release.** The compiler has always written your `free` for
you; this is the release where it stopped being able to write two.

Cleanup insertion is many independent producers each deciding, on its own
evidence, that some storage owes a release: a scope exit, a field teardown, a
reassignment, a `free` you wrote, a move into a callee. A double free is two of
them deciding it about the *same* storage — and the defence used to be a skip
list per pair of producers, which fails the same way every time: a new shape is
one consultation short of correct, and nothing says so.

The registry underneath now files every release against the **storage** rather
than against the name that reaches it. Two names for one buffer collapse onto one
entry, and a second filing is refused instead of created. Eight ways a program
could reach a double free or a leak closed with it, each with a program in the
corpus that runs 200 turns and crashes without the fix — a re-bound array
parameter, a hand-written `free` through a second name, an `own` parameter the
callee never wrote down, an object handed back from one, a container's abandoned
buffer, a `free` of a field, a delegating constructor, an unset reference field
that made LLVM delete `main`.

Two of them are visible in what the language accepts, so read **Breaking** first.


### Breaking
- **`free(p)` on a borrowed parameter is now rejected (E0514).** Since
  `malloc<T>(n)` produces a real `T[]`, a buffer can be passed to a `T[]`
  parameter — and a callee that released it double-freed, because the caller's
  own teardown releases the same block at scope exit. The crash landed in the
  caller, on a line that did nothing wrong.

  ```axle
  fn release(xs : i64[]) { free(xs); }        // E0514
  fn release(own xs : i64[]) { free(xs); }    // accepted — `own` transfers the buffer
  ```

  `own` both grants the right to release and suppresses the caller's teardown,
  so the fix is one keyword at the parameter.

- **The static utility classes are gone.** `Math`, `System`, `I32`, `I64`,
  `F64` and `Bool` held no state — each was a namespace wearing a class, the
  shape a language without free functions is forced into. Every member is now
  either a method on the value it was about, or a free function of its module:

  ```axle
  Math::sqrt(Math::absF64(x))   →  x.abs().sqrt()
  Math::maxI32(a, b)            →  a.max(b)
  Math::pi()                    →  math::pi()          // no receiver to invent
  I32::parse(s)                 →  s.toI32()
  I64::toString(v)              →  v.toString()
  I32::max()                    →  math::i32Max()      // the type's bound, not the binary op
  System::now()                 →  now()               // already bare in the prelude
  System::osName()              →  sys::osName()
  Process::exit(0)              →  exit(0)
  ```

  `Random`, `Async`, `Float` and `Char` stay: the first two hold a stream, and
  the last two serve `f32` and `char`, which the method dispatcher does not
  admit yet.

  `std::system` is now `std::sys` — `std::system::log` alone keeps its path.

- **A `use` path is checked against the module it names.** Only the last
  segment of a stdlib import was ever read: `use std::io::libc_malloc;` bound
  the same symbol as `use std::ffi::libc::mem::libc_malloc;`, and
  `use std::totally::bogus::thing;` compiled — the program then failed at code
  generation with an internal error, in a build that `axle check` had already
  called clean. The symbol must now exist in the module named, or in one below
  it, and the message names where it really lives (E0756).

  A short path is a feature and not an accident: naming a group finds a symbol
  its child module declares, so `use std::ffi::libc::malloc;` reaches
  `std/ffi/libc/mem`. What no longer resolves is a path that names the wrong
  group, or none at all.

- **`.length` on a single heap object no longer compiles.** The property
  answered for anything an index expression accepts, which includes every
  pointer to one object: `cell.length` compiled and loaded the eight bytes
  sitting *below* the object as if a length header were there. Nothing faulted
  — the read simply answered whatever the allocator had left in front of the
  block. The receiver must now be an array type (E0016 otherwise).

- **A class must have a constructor for the reference fields it declares
  (E0740).** A field typed `Shared<T>`, `Weak<T>`, an owned object, an array or
  a `string` cannot hold "nothing": left unassigned it starts as a null pointer
  its type says can never be null, and the object's teardown dereferences it.
  E0740 already rejected a constructor that skipped such a field on one path;
  it now also rejects the degenerate case — a class that declares one and has
  **no** constructor at all:

  ```axle
  class Holder { r : Shared<Leaf>, n : i64 }              // E0740
  class Holder { r : Shared<Leaf> | null, n : i64 }       // ✓ genuinely optional
  class Holder {
      r : Shared<Leaf>, n : i64,
      constructor(r : Shared<Leaf>) { self.r = r; self.n = 0; }   // ✓
  }
  ```

  This ends the "construct it empty, fill it later" idiom for reference fields.
  The migration is one of the two forms above: a constructor that assigns it,
  or `T | null` when the field really is optional. Numbers, booleans and
  already-nullable fields are unaffected — their zero is a value their type
  admits. Classes with a base class are still exempt, as they were.

### Added
- **`print`, `println`, `eprint`, `eprintln` are bare.** The most frequent
  call in any program cost sixteen characters before it said anything.
  `eprint` / `eprintln` are new and write to stderr. `Console::` still works.
- **25 more methods on numbers.** The trigonometric and logarithmic family
  (`sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `sinh`, `cosh`, `tanh`,
  `exp`, `ln`, `log2`, `log10`, `cbrt`), the integer conversions
  (`truncToInt`, `floorToInt`, `ceilToInt`), `sign`, `absChecked`, and radix
  rendering (`toHex`, `toBin`, `toOct`).

- **`pub use` re-exports.** A crate can hand a dependency's item on to its own
  dependents under its own name:

  ```axle
  pub use corex::quadruple;          // facade offers it as its own
  ```

  A bare `use` still brings a name in without offering it — which is the
  distinction `pub` draws everywhere else, and now here too.

### Changed
- **Releasing a dynamic array no longer carries an overflow guard.** The
  teardown recomputes `capacity × sizeof(T) + header` — the exact size the
  huge tier's `munmap` needs — and did so with a checked multiply, a checked
  add and a panic block, on every release site. The capacity it reads was
  written by an allocation that computed the same total and refused to wrap,
  so the recomputation cannot overflow. A function with two returns emitted
  three of these.

### Fixed
- **A class with an unset `Shared<T>` field no longer deletes your program.**
  A field the constructor never writes — and a class with no constructor writes
  none — is zeroed, so a `Shared<T>` field holds a null its non-nullable type
  denies. The load feeding its teardown carried `!nonnull`, LLVM concluded the
  path was undefined and folded `main` to nothing:

  ```axle
  class Holder { r : Shared<Leaf>; n : i64; }
  let h = new Holder();   // the program ceased to exist, at every -O level
  ```

  The teardown is now guarded and the load no longer lies. The class itself is
  now rejected at compile time (see **Breaking**), so the null never gets made
  in the first place.

- **An object handed back from an `own` parameter is no longer leaked.** `own`
  transfers the object in, so a function that returns it straight back leaves
  the caller its only owner — and nobody released it:

  ```axle
  fn hand_back(own n : Node) : Node { return n; }

  let b = hand_back(make(1));   // `b` was never torn down
  ```

  Whether the caller owns what a call returns is now read from the parameter's
  convention as well as from "was it allocated here". Builder chaining is
  unchanged: `return self` hands back the caller's own object, and that binding
  still owes nothing. The array shape never had the fault.

- **Giving an `own` parameter a second name and then handing it on no longer
  frees it twice.** `own` also means the callee *may* pass the storage along —
  to `free`, to another `own` callee, back to the caller, into a container — and
  a `let c = xs;` in front of any of those claimed a release of what had already
  been given away:

  ```axle
  fn take(own xs : i64[]) : i64 {
      let c = xs;
      let v = c[0];
      free(xs);          // crashed here, at every optimisation level
      return v;
  }
  ```

  The same second name on an `own` **object** had the opposite fault — it was
  never released at all, so the object leaked where the identical shape on an
  array did not. Both are now decided by the parameter's convention rather than
  by which declaration path its type happened to take.

- **An `own` parameter is released even when the callee never names it.**
  `own` hands the storage over — the caller stops releasing it — but the callee
  only ever released what it had *bound*, so a parameter the body reads and
  never binds was freed by nobody:

  ```axle
  fn take(own xs : i64[]) : i64 { return xs[0]; }   // the buffer leaked
  fn take(own xs : i64[]) : i64 { let b = xs; return b[0]; }   // this one did not
  ```

  Both forms now release it once. A body that hands the value on — `free(xs)`,
  `return xs`, a forward to another `own` callee, a store into a container — is
  unchanged: whoever received it still owes the one release.

- **Freeing a buffer through a second name no longer frees it twice.** Two names
  reach one buffer, so `free` through either of them speaks for both — and the
  scope-exit release of the first was emitted anyway:

  ```axle
  let a = malloc<i64>(4);
  let b = a;
  free(b);              // crashed at the end of the scope, every -O level
  ```

  The same shape through a callee (`sink(own b)`), through two hops
  (`let c = b;`), and on an owned object rather than a buffer are all covered by
  the one fix.

- **An abandoned container buffer is no longer released from the wrong scope.**
  `self.buf = malloc(...)` hands the buffer it replaced to a local that still
  reads it — but the release belongs to *that local's* block. Offered to a
  reader whose block had already closed, it fired in the wrong scope, and on the
  path where that block never ran it fired over a slot nothing had written:

  ```axle
  if (flag) { let seen = self.buf; }
  self.buf = malloc<i64>(4);      // crashed here at -O0
  ```

- **Giving a borrowed array parameter a second name no longer frees it twice.**
  A `T[]` parameter is the caller's buffer, and naming it inside the callee did
  not change that — but the release the callee registered for the new name did:

  ```axle
  fn sum(xs : i64[]) : i64 {
      let b = xs;            // crashed the CALLER, at its next scope exit
      let t : i64 = 0;
      for (i of 0..4) { t = t + b[i]; }
      return t;
  }
  ```

  `own` is unchanged: there the callee is the owner and still releases the
  buffer exactly once. Reading the parameter directly (`xs[i]`, no `let`) was
  never affected.

- **A constructor that only calls `super(...)` no longer loses the base's
  fields.** Reading an inherited field gave the right answer at `-O0` and
  `-O1`, and zero from `-O2` up:

  ```axle
  class Base { tag : i64; constructor(tag : i64) { self.tag = tag; } }
  class Mid : Base { mark : i64; constructor(tag : i64) { super(tag); } }

  let m = new Mid(7);
  m.tag              // 7 at -O0/-O1, 0 at -O2/-O3
  ```

  `super(...)` is a call whose receiver is not written down: the compiler
  synthesises the `self` pointer at the call site, so a constructor that
  delegates and stores nothing of its own contains no mention of `self` at all.
  The parameter analysis read that as a constructor which writes nothing,
  marked the pointer read-only, and LLVM took it at its word — answering every
  later read of an inherited field with the zero-initialiser.

- **`free()` on a `Shared<T>` is rejected (E0001).** A refcounted block is
  released by its count when the last reference leaves scope, so `libc::free` on
  one returns a block the value does not own. `Weak<T>` was already refused for
  that reason; the strong half was not.

- **An owned object that stays on the heap now gets its destructor.** Whether a
  `new T()` local is this scope's to release was read off its *shape* — a
  surviving heap allocation meant "someone else frees it" — and that reading is
  only true where the stack-promotion optimisation ran. It declines two whole
  classes of body, `async` functions among them, so a `drop()` there silently
  never fired:

  ```axle
  async fn work() : void {
      let g = new Guard();   // its drop() did not run
  }
  ```

  The escape verdict is now recorded on the allocation itself, so the answer is
  the same whatever the optimisation level.

- **A `use` now binds the declaration the module you named actually holds.**
  `std/io` declares `trait InputStream` and `std/net` a `class` of the same
  name; the path was resolved and then dropped, so `use std::io::InputStream;`
  bound `net`'s class and the program failed several lines later on
  `[E0006] Wrong number of arguments`, pointing at a line that was right.

- **A `use` whose path holds nothing is reported, instead of failing the
  build.** Only `std`-rooted paths are checked at the `use` line (E0756); every
  other root bound an "opaque link-time import" that nothing later resolved, so
  `axle check` reported success and `axle build` died on
  `Unsupported feature: call target not yet implemented`. Calling such a name is
  now **E0002** at the call. (An *unused* import of a name that exists nowhere
  is still silent.)

- **A function you declare now wins over the prelude word of the same name.**
  `fn println(x : i32)` used to declare a body nothing ever called: the prelude
  answered first and your code was dead, silently. Class methods, locals and
  `use` aliases were never shadowed this way, so the surprise was not even
  consistent. An import still names the library's — `use std::io::println as p;`
  says which one it means.

- **A `void` call no longer initialises a typed variable.** `let n : i32 =
  println("x");` type-checked, and `let s : string = println();` got as far as
  an internal codegen error. Both are now **E0001** at the initialiser.

- **Releasing a container's field by hand no longer double-frees it.** A
  destructor is written once per *class*, so it cannot know that one instance's
  field was already released — `free(bx.data)` and `bx`'s own teardown both
  aimed at the same block, and the program aborted. Freeing a place now clears
  it, and the teardown finds nothing left.

  ```axle
  class Box { data : i64[]; }
  let bx = new Box();
  bx.data = malloc<i64>(4);
  free(bx.data);            // was EXIT=127 from -O0 to -O3
  ```

  Which of the three spellings was safe used to depend on how the free was
  *written*: `drop() { free(self.data); }` worked, while freeing from outside or
  from an ordinary method did not. All three are now correct, including through
  a local that reaches the same storage (`let a = bx.data; free(a);`).

- **Two ways of giving one allocation a second name no longer free it twice.**
  A release is now filed against the *storage* rather than against the binding
  that names it, so how many names reach a buffer stops deciding how many times
  it is freed. Two shapes that crashed now run:

  ```axle
  let a = h.buf;          // two locals read one field…
  let b = h.buf;
  h.buf = malloc<i64>(4); // …the field abandons that buffer: one of them frees it

  let a = make(); let c = make();
  a = c;                  // one object, two names: freed once (a's leaks)
  ```

  The second case is what reassigning a single owner without a reclaim always
  costs — the overwritten object leaks, which is memory-safe and the direction
  the pass runs.

- **A loop that indexes only under a condition no longer traps on a bound it
  never reaches.** A counted loop whose `arr[i]` guard is loop-invariant has it
  replaced by a single check before the loop; that check speaks about the whole
  range `[0, n)`, and the pass was resting it on accesses that ran only on some
  iterations. A program indexing a short array under a guard was then aborted
  for an index it never formed:

  ```axle
  for (i of 0..100) {
      if (i < 3) { total = total + a[i]; }   // a.length == 4 — no fault here
  }
  ```

  It now returns, as it always should have. The check is only hoisted when some
  access to that array runs on every iteration — in which case a bound past the
  length reaches the offending index anyway, and the abort is moved rather than
  invented. Three shapes reached it: an access under an `if`, one in an inner
  loop that may run zero times, and one in a body the loop leaves on its first
  pass (`for (i of 0..n) { return a[i]; }` reaches only `a[0]`, whatever `n`
  says).

- **A loop that constructs an object now keeps its bounds checks.** A
  constructor is an ordinary call, and a call can reach an array through an
  alias and reallocate it — so a loop whose body ran one could have its array
  replaced underneath and its per-iteration guards elided against the *old*
  length:

  ```axle
  for (i of 0..n) {
      let s : Shrink = new Shrink(b);   // replaces b.data with a shorter array
      total = total + b.data[i];        // read past the end, no trap
  }
  ```

  The read went eight bytes past the block with nothing to stop it. The same
  omission covered a `super(…)` and the compiler-inserted teardown that runs a
  destructor, all of which run user code without appearing as a call.
- **A class hierarchy that loops no longer hangs the compiler.** `class A
  extends B` / `class B extends A` is reported as E0032, but the report does
  not cut the link — and `new A(1)` on a class that declares no constructor
  sends the arity check up a chain with no end. The build never returned, with
  the diagnostic already written. It now finishes and prints it.
- **A value parked in a field by a callee is no longer released twice.** A
  parameter written into a field outlives the call whatever its declared
  convention says, and the caller was still freeing it at scope exit while the
  object's teardown freed it too. The crash landed in the caller, on a line
  that did nothing wrong. Four shapes were affected: a constructor storing an
  argument (`new Holder(buf)` — the commonest), a value reaching the field
  through a local binding or a cast rather than bare, a parameter merely
  *forwarded* to a callee that keeps it (`fn make(xs) { return new Holder(xs); }`
  — no function in that program stores anything the caller can see), and any
  constructor with control flow (a straight-line one was inlined into the
  caller, which happened to hide the bug).

  A fourth shape went with them: a value handed to a callee the compiler
  cannot *name* — a trait method, a function value, a cross-module import.
  Reading "the callee does not keep this" off a body nothing examined is the
  same claim as reading it off a body that does not, and it freed the buffer
  the callee had just parked in a field.
- **An array allocation the machine cannot serve now aborts with a message.**
  `malloc<T>(n)` never checked the allocator's answer, so a request too large
  to satisfy — well-formed, neither negative nor overflowing — returned null and
  the buffer header was written through it: a segfault with no diagnostic, at a
  place that did not name the allocation. It now aborts with
  `array allocation: out of memory`, like the negative-count and size-overflow
  cases already did.
- **`(-0.0).abs()` returns `+0.0`, and so does `math::absF32(-0.0)`.** The sign
  branch tested `x < 0.0`, which is false for negative zero, so `abs` handed
  the operand back unchanged. `==` cannot see it (`-0.0 == 0.0`), so the wrong
  sign leaked out through `toString`, reciprocals, `copysign` and `atan2`.
- **`parseI32Base` / `parseI64Base` refuse a value they cannot represent.**
  The accumulator wrapped instead of throwing, so `parseI64Base("ffffffffffffffff", 16)`
  answered `-1` and `parseI32Base("10000000000000000", 16)` answered `0` — the
  `i32` range check could not catch it either, because by the time it looked
  the wrapped value was already inside the range. Both now throw
  `ParseException`; `i32::MIN`, `i32::MAX`, `i64::MIN` and `i64::MAX` still
  parse exactly.
- **`Float::isNaN` / `isInfinite` / `isFinite` (`f32`) read the encoding.**
  They asked the FPU — `v != v`, `(v - v) != 0.0` — about values a `@fast`
  function tells the optimiser do not exist, so under those flags a predicate
  whose whole job is to detect them could answer "no" for every input. The
  `f64` twins were already on the encoding; the `f32` ones now are too.
- **Printing a `char` prints the character.** `print`, `println`, `eprint` and
  `eprintln` all wrote the literal text `%c` and dropped the value: the runtime
  formatter understood `%s`, `%d` and `%f` but had no `%c` directive, so the
  directive was copied out as ordinary text. On the stderr side a second fault
  compounded it — `%c` and `%d` reach one runtime wrapper, and the stderr family
  was paired to its stdout twin by that shared wrapper name, so even a working
  formatter would have rendered a stderr `char` as its numeric code point.
- **Two diagnostics no longer name things you cannot write.** The float→int
  conversion errors suggested `Math::round(x)`, a class that no longer exists;
  they now suggest `x.round()`. And an uncaught exception from a primitive
  method reported the internal symbol it lowers to — `call to __stringToI32` —
  about a call spelled `s.toI32()`; it reports `toI32`.
- **A `T[]` argument a callee parks in a field is no longer freed twice.** A
  parameter's declared convention answers the *right to release*, not what
  happens to the value — so a `borrowed` array written into a field outlived
  the call while the caller's teardown released it anyway:

  ```axle
  class Box { data : i64[]; }
  fn keep(bx : Box, xs : i64[]) { bx.data = xs; }   // `xs` outlives the call
  ```

  The crash landed in the caller, on a line that did nothing wrong. Retention
  is now read from the callee's body as well as its signature.
- **A thrown exception named only inside a body compiles.** A class caught
  where it is thrown, with no `!` clause anywhere, failed to resolve unless
  some other part of the standard library happened to mention it first.

- **Numbers and strings answer about themselves.** `Math::sqrt(Math::absF64(x))`
  is `x.abs().sqrt()`, and the four spellings one idea needed — `absI32`,
  `absI64`, `absF32`, `absF64` — are one `abs`, resolved by the receiver's own
  type instead of by a suffix the author had to keep in step with it.

  On `f64`: `sqrt` `pow` `floor` `ceil` `trunc` `round` `abs` `min` `max`
  `isNaN` `isFinite`. On `i32` and `i64`: `abs` `min` `max`. On `string`:
  `toI32` `toI64` `toF64` `toBool`, which throw `ParseException` exactly as
  the `parseX` functions they call do.

- **`malloc<T>(n)` is a `T[]`, and stays one.** A buffer whose size is decided
  at run time could not leave the line that allocated it: the local took the
  initialiser's representation instead of the `T[]` its own declaration
  claimed, so it had the same type a single `new T()` has.

  ```axle
  let m : i32[] = malloc<i32>(n);
  m[0] = 7;          // worked
  m.length           // worked
  take(m)            // → expected i32[], found i32*
  for (v of m) { }   // → E0517
  ```

  Indexing and `.length` worked because the buffer really does carry the
  `[capacity|length]` header they read; what failed was every use that had to
  name the type. The annotation is now taken at its word, for a computed count
  as for a literal one, and a `malloc<T>(n)` buffer passes into a `T[]`
  parameter, comes back from a `T[]` return, and iterates with `for … of` —
  for every `T`, where only `i8` had an exception before.

- **A hand-written `free()` of a large dynamic array no longer hands an
  `mmap`'d region to `libc::free`.** An array past 2 MiB comes from the huge
  allocator and must be released through the matching one; the compiler's own
  scope-exit teardown already did, and an explicit `free(arr)` did not.

## [0.9.0] - 2026-08-23 — `extern "C"`, C function pointers and headers, named arguments, tuple destructuring and struct defaults

**Axle can talk to C in both directions, and a program says each thing once.**

Two subjects, and together they are why this is `0.9` rather than another
patch.

*The boundary.* One marker — `extern "C"` — now covers every position the C
boundary appears in: importing a symbol, exporting one of yours, describing a
record C's way, and naming a function pointer that is one machine word rather
than Axle's fat pair. That last one was blocking a whole class of program: an
OS callback, a `qsort` comparator, a window procedure. A grouped block says
which library its symbols come from, so the link line stops being a second
place to maintain. `native` is gone, and the migration is a rename.

*The surface.* A struct literal now names the field it fills, or takes it from
a default, or from a `..base`; an argument may carry the name of the parameter
it lands in; a tuple may name its own positions, and a caller may take it apart
in the binding; `for … of` walks an array without the index that only ever
existed to reach the element. None of it changes what a program means — it
removes the writing that said nothing.

Two things break, and both narrow something that was silently wrong: `native`
is no longer a keyword, and a brace literal must supply every field, because an
omitted one kept whatever the slot was zeroed to — `0` for a number, and
**null** held by a non-nullable type for a `string`, an array or an object.

Among the fixes, `defer` is the one to re-read your own code against: with more
than one `return` it ran on the first path the compiler lowered and on none of
the others, and a guard clause is usually written before the main return — so
the path that skipped its release was the ordinary one.

### Breaking
- **The C boundary is spelled `extern "C"`. `native` is no longer a keyword.**
  One marker now covers every position the boundary appears in, and the
  position says what it governs:

  ```axle
  extern "C" fn abs(v : i32) : i32;              // was: native fn
  extern "C" struct MSG { hwnd : ptr; … }        // was: native struct
  extern "C" class Handle { … }                  // was: native class
  ```

  Migration is a rename: `native` → `extern "C"` in front of `fn`, `struct`
  and `class`. Nothing else changes — the same declarations bind the same
  symbols and freeze the same layouts. Writing the old spelling is a parse
  error that names the new one, so the compiler walks you through it rather
  than reporting something about statements at the top level.

  The ABI string is **required**: a bare `extern` is rejected, and so is an
  ABI nobody implements. Defaulting it would mean guessing a calling
  convention at the one place a wrong guess produces no diagnostic — the
  caller passes arguments one way and the callee reads them another.

- **A `struct` literal must supply every field (E0743).** `P { x: 7 }` with `y`
  omitted compiled, and `p.y` read `0` — which the documentation had already
  said was rejected. A brace literal is the whole value: codegen stores the
  slots the literal names and no others, so an omitted field kept whatever the
  slot was zero-initialised to. For a number that is `0`; for a `string`, an
  array, or an object reference it is **null** held by a non-nullable type, and
  the first read of it faults. That is the same hazard E0740 already names for
  a constructor that misses a field on one path.

  The diagnostic names every unwritten field. If a field is genuinely optional,
  declare it `T | null` — null is then a value its type admits, and every read
  has to narrow before it dereferences.

  Naming the same field twice is now **E0744**: both writes reach one slot, so
  one value was discarded and which one survived was decided by emission order
  rather than by the source.

### Changed
- **`@link_name` is only needed when the names differ.** The symbol an
  `extern "C"` declaration binds is the name as written, so an import whose
  Axle name already matches the C symbol needs no annotation:

  ```axle
  extern "C" fn RegisterClassExW(wc : ptr) : i32;   // symbol: "RegisterClassExW"

  @link_name("labs")
  extern "C" fn longAbsolute(v : i64) : i64;        // the two differ, so it earns its line
  ```

  This was already how the symbol was resolved; what changes is that the
  annotation no longer has to be written to say the obvious. A file of
  Win32 bindings loses one line per declaration.

### Fixed
- **A struct literal now type-checks its field values (E0001).** `Point { x: "hello" }`
  where `x : i32` compiled, stored the string's pointer, and read it back as
  an integer — a miscompile with no diagnostic. The value is also now lowered
  against the field's declared type, as an annotated `let` always was, which
  fixes three silent wrong answers in the same place:

  ```axle
  struct Wide { small : i8; ratio : f32; }
  let w = Wide { small: -85, ratio: 1.5 };
  //  before: w.small == 0, w.ratio == 0
  //  now:    w.small == -85, w.ratio == 1.5
  ```

  Both boundaries go through one function now, so a value cannot mean one
  thing in a `let` and another in a literal.

- **A named function degrades to a thin `extern "C"` pointer at every
  boundary.** It worked in a declaration and a call argument; a store
  (`wc.lpfnWndProc = windowProc`), a struct-literal field, and a `return`
  each reported an ABI mismatch instead. Worse, the literal field accepted
  the value without consulting the refusals at all — a throwing or `async`
  function reached a C caller with nothing said. All four positions now
  behave alike, and E0748 names which of the three reasons applies.

- **`extern "C" from "<lib>" { … }` names its library across a crate
  boundary.** The library was recorded and then dropped for any build with
  more than one crate, so a dependency's block resolved at compile time and
  went missing at link time. A `[link]` entry in the consumer's manifest is
  no longer needed to make up for it.

- **A future cancelled by `.timeout()` no longer leaks its result.** When the
  deadline expired, the future was cancelled and whatever it had already
  produced was discarded as a plain number â€” so an owned `string` result was
  dropped without its buffer being freed:

  ```axle
  let host = await dnsResolveAsync(name).timeout(100);   // every timeout leaked
  ```

  It affects any offloaded future whose result is a `string`, which today means
  `dnsResolveAsync` and the async HTTP fetches. The leak was per timeout and
  unbounded, so it showed up as a server growing under exactly the load that
  causes timeouts in the first place â€” the one condition where the process can
  least afford it.

  Nothing in your source changes. A future that completes normally was never
  affected: `await` consumed the result, and only the cancel path let it go.

- **`defer` now runs on every exit path.** A function with a `defer` and more
  than one `return` ran its deferred statements on the *first* return the
  compiler lowered and on none of the others. A guard clause is usually written
  before the main return, so the path that skipped its release was the ordinary
  one:

  ```axle
  fn read(path : string) : string {
      let f = open(path);
      defer f.close();
      if (path == "") { return ""; }   // f.close() ran here…
      return f.readAll();              // …and nowhere else
  }
  ```

  The same held for an `if`/`else` whose arms both return: the second arm got
  nothing. A single-exit function was always correct, which is why this
  survived. Anything that releases through `defer` — a file, a lock, a buffer —
  should be re-read with this in mind.

- **A `static fn` can be called from above its declaration.** The call was
  lowered as if it took a receiver, so it arrived with one argument too many
  and reported `E0006 Wrong number of arguments: expected N, found N+1` against
  the callee — a count that had nothing to do with the cause. Member order in a
  class is now free, as it already was for free functions.

- **An inline `catch` no longer reports a leak against a name you cannot
  write.** `let x = mayFail() catch e { … };` where the result implements
  `Closeable` was rejected with `E0511 Resource '__catch_tmp' … no close() call
  is visible`, naming the compiler's own temporary and suggesting a call on it.
  The obligation belongs to `x`, and is still enforced there.

- **Storing a `struct` parameter into a field no longer demands `own`.** A
  value type is copied into the slot, so nothing can outlive its owner and
  `E0513` had nothing to protect: `fn set(mut self, p : Point)` is now written
  without the keyword. It still applies — deliberately — to a `struct` that
  *owns* a resource (one holding a `string`, an object, a `Shared` handle or an
  array), where the copy does duplicate a handle.

### Added
- **C function pointers.** A function can now be handed to something that
  calls back into Axle — a `qsort` comparator, a window procedure, a thread
  entry point — and an address obtained at run time can be called:

  ```axle
  extern "C" fn qsort(base : ptr, n : i64, size : i64,
                      cmp : extern "C" (ptr, ptr) => i32) : void;

  fn cmpI32(a : ptr, b : ptr) : i32 { … }

  qsort((&xs[0]) as ptr, 4, 4, cmpI32);
  ```

  `extern "C" (A, B) => R` in type position is a **thin** function pointer:
  one machine word holding the function's own address, called with exactly
  the parameters written. An ordinary Axle function value is the fat
  `{ code, env }` pair — that is what lets a capturing lambda and a bare
  function share one call shape, and it is exactly what a C caller cannot
  accept.

  A named `fn` **degrades** to the thin shape where one is expected, at an
  argument or a variable's declared type. Nothing is converted; the address
  was always there. A lambda that captures nothing degrades too.

  Three properties make one word impossible, and each earns its own
  **E0748** message because each has a different fix: the function
  **captures**, it **can throw** (the unwind would cross a frame the
  foreign caller owns, which has no landing pad for it), or it is
  **`async`** (the body is a state machine, not something a caller can
  invoke and wait on). A binding or field that merely holds a function
  value is refused as well: what is handed over is a function's own
  address, so it has to be one the program declares.

  The reverse — `addr as extern "C" (…) => R`, and `f as ptr` — is a cast,
  and **E0707** outside `unsafe`. Nothing about it can be checked: the
  address may be null, may have another signature, may not point at code.
  That is the `GetProcAddress` / `dlsym` / `vkGetInstanceProcAddr` shape,
  and it is what OpenGL past 1.1, Vulkan and D3D need.

- **`@packed`, `sizeof<T>()` and `offsetof(T, field)`** — an `extern "C"`
  record can now be *measured*, which is what lets a declaration replace a
  table of hand-written byte offsets:

  ```axle
  extern "C" struct MSG {
      hwnd : ptr; message : u32; wParam : u64; lParam : i64;
  }

  wc.cbSize = sizeof<WNDCLASSEXW>() as i32;
  let at = base + offsetof(MSG, message);
  ```

  `@packed` beside the marker refuses the padding as well as the reordering,
  for a wire format or an on-disk header where the bytes are the contract:
  `@packed extern "C" struct BmpHeader { magic : u16; size : u32; }` is six
  bytes, not eight.

  Both measurements are refused on a type whose layout is **not** promised
  (**E0752**). An ordinary record is arranged for density by a heuristic the
  compiler is free to improve, so its size is a decision rather than a
  contract — and a program that wrote that number into a file would break on
  a compiler upgrade with nothing to point at. Declaring the type `extern
  "C"` is what turns the number into one you can rely on. `@packed` without
  the marker is **E0751** for the mirror-image reason: nothing outside the
  program is reading those bytes.

  Two refusals keep the promise keepable. A field with no C representation —
  a `string` (the runtime's `{ ptr, len }` pair), a class reference, a
  `Shared<T>` — is **E0749**: an offset to it would be honest about *where*
  the field sits and wrong about what is found there. And an `extern "C"
  class` that something inherits from is **E0750**: a class with a subclass
  earns a leading type-id word that shifts every field after it, so the
  declaration breaking the promise is the subclass's, written elsewhere.

- **`extern "C" from "<lib>" { … }`** groups a file of imports and says
  where they come from:

  ```axle
  extern "C" from "user32" {
      fn RegisterClassExW(wc : ptr) : i32;
      fn CreateWindowExW(style : i32) : ptr;
  }
  ```

  It expands to exactly the declarations the long form produces, and the
  library name reaches the link line beside whatever `axle.toml`'s
  `[link]` and `--link-lib` already asked for.

- **Exporting an Axle function, and generating its C header.** The same
  `extern "C"` marker with a **body** goes the other way: this program
  defines the symbol, and something outside it calls in.

  ```axle
  extern "C" struct Vec3 { x : f64; y : f64; z : f64; }

  extern "C" fn axle_dot(a : ptr<Vec3>, b : ptr<Vec3>) : f64 {
      unsafe { return (*a).x * (*b).x + (*a).y * (*b).y + (*a).z * (*b).z; }
  }
  ```

  ```console
  $ axle build lib.axle --emit=object -o lib.o
  $ axle build lib.axle --emit=header -o lib.h
  $ cc main.c lib.o -laxle_runtime
  ```

  Which direction the marker means is read off the presence of a body —
  `;` imports, `{ … }` exports — so one word covers both. An export keeps
  external linkage and survives the post-link internalisation every other
  function undergoes, and `--emit=object` no longer requires `fn main`: an
  object file is linked into someone else's program, and that program
  brings the entry point.

  `--emit=header` writes the declarations a consumer needs — the exported
  functions and the `extern "C"` records their signatures reach, in
  dependency order, with `@packed` spelled for both MSVC and GCC/Clang. It
  writes **no offsets and no sizes**: those are the consumer's compiler's
  to compute from the declaration, and a second answer would be wrong the
  first time the two disagreed.

  An exported signature must be one the other side can build and read
  (**E0753**). Beyond the types with no C representation — a `string`, a
  class, a `Shared<T>` — that includes a **record passed by value**, which
  is representable and still refused: Axle hands a record to a function
  through a pointer to the caller's storage while the C ABI classifies its
  fields into registers, so the callee would read the wrong bytes and
  report nothing. Take a `ptr<T>` instead.

- **Struct field shorthand.** A field whose value comes from a binding of the
  same name may be written without the colon:

  ```axle
  let x = 1.0; let y = 2.0; let z = 3.0;
  let v = Vec3 { x, y, z };        // = Vec3 { x: x, y: y, z: z }
  ```

  It mixes with the long form (`Mix { a, b: 20 }`) and accepts a trailing
  comma. The expansion happens in the parser, into the field-init the long form
  already builds, so an unknown field name and an undefined binding are the
  same two diagnostics they always were.

- **Struct field defaults and `..base`.** A struct field may declare the value
  a literal uses when it does not supply one, and a literal may fill the rest
  from a base:

  ```axle
  struct Material {
      r : f64 = 0.5;
      g : f64 = 0.5;
      b : f64 = 0.5;
      shine : f64;
  }

  let dull   = Material { shine: 1.0 };            // r/g/b default to 0.5
  let bright = Material { shine: 64.0, ..dull };   // the rest from `dull`
  ```

  Together these are what make "every field must be supplied" livable: the
  fields with an obvious value say so once, at the declaration, instead of at
  every construction site.

  A field's value comes from the first source that supplies it — the literal,
  then `..base`, then the default — and what remains is E0743. The base is
  evaluated **once**, however many fields come out of it. A **class** field may
  not declare a default (**E0746**): a class is built by its constructor, and
  nothing else would run the initialiser, so the value would be written
  nowhere. A `..base` of a different struct is **E0747** — the spread reads by
  slot, and two structs have no correspondence to read across.

- **Named arguments.** An argument may carry the name of the parameter it is
  written in front of, so a call site of same-typed values says what each one
  is:

  ```axle
  Texture::checker(size: 128, cells: 8, a: orange, b: brown);
  ```

  It works on free functions, constructors, instance methods, and static
  methods, and mixes with positional arguments. The label is checked against
  the declaration and then removed, so the lowered call is exactly the one the
  positional form produces.

  A label **annotates a position; it does not move the value.** `checker(cells:
  1, size: 2)` is **E0745**, not a reorder — a swapped pair becomes a compile
  error instead of a runtime bug, which is the point. Reordering is a separate
  question, because arguments evaluate left to right as written and permuting
  the list would change that order observably. A name the callee has no
  parameter for is E0745 too, and so is a label written at a call whose
  parameters are not reachable — a variadic builtin such as
  `Console::println` names none. A label is never silently ignored: dropping
  one would leave a wrong label reading as correct.

- **Tuple destructuring — `let (a, b) = expr;`.** One initialiser, several
  names, evaluated once:

  ```axle
  let (quotient, remainder) = divmod(17, 5);
  const (lo, hi) = bounds();          // `const` binds the same way, immutably
  ```

  It binds by position, and every position is bound: a name list that does not
  cover the tuple is `E0755` rather than a silent drop, and a non-tuple
  initialiser is `E0754`. The names may shadow an outer binding exactly as a
  single-name `let` may.

- **Named tuple elements — `(w: i32, h: i32)`.** A tuple's *type* may name its
  positions, and a value of that type can then be read by name:

  ```axle
  fn clientSize() : (w: i32, h: i32) {
      return (1280, 720);
  }

  let size = clientSize();
  size.w          // 1280 — the same element as size.0
  ```

  **A name is a reading aid over a position, not part of the type.**
  `(w: i32, h: i32)` and `(i32, i32)` are the same type: a labelled tuple flows
  into an unlabelled parameter and back, two libraries that both return a pair
  of `i32` stay interchangeable, and a caller never has to repeat the names to
  hold the value. Reading a name no position of the type carries is `E0016`,
  which says which names it does carry.

- **`for … of` iterates arrays.** `for (v of xs)` now walks an array's elements
  directly, wherever the type says array — an array literal, a static `T[N]`, a
  `T[]` parameter, an array-returning call:

  ```axle
  fn sum(xs : i32[]) : i32 {
      let total = 0;
      for (v of xs) { total = total + v; }
      return total;
  }
  ```

  It is defined as, and lowered to, the loop you would otherwise write:
  `for (i of 0..xs.length) { let v = xs[i]; … }`. So `v` binds exactly what
  `xs[i]` reads, an element that owns something behaves as it does on that line,
  and the iterable is evaluated once — a call is bound to a temporary first, a
  binding is re-read as written. The counted form is also the one the
  bounds-hoisting pass recognises, so the shorter source keeps the per-element
  guard elision instead of paying for it.

  Still **E0517**: a collection (`ArrayList<T>`, `HashMap<K, V>`) — there is no
  iterator protocol yet — a `string`, and a buffer held through a plain pointer.
  A local declared `T[]` and initialised with `malloc<T>(n)` falls in that last
  group: it types as `T*`, which is also what a single heap object types as, so
  the compiler cannot tell the buffer from the object. Index those over
  `0..items.length`. The E0517 message now says which iterables it accepts
  rather than naming only ranges.

- **An `enum` payload may carry another `enum`**, as long as that one carries
  no payload of its own. A tag-only enum is an integer at its backing width and
  owns nothing, so it costs the teardown nothing — which makes the shape a
  tagged union exists for finally writable:

  ```axle
  enum Event {
      Quit,
      KeyDown(i64, Scancode, bool),
      Resized(i64, i32, i32),
  }
  ```

- **`T | null` works over a value type** — a `struct` or an `enum`, not only a
  class or a `string`. It lowers to the same tagged `{ present, value }` pair
  the numeric nullables use, so a queue can answer `null` when it is empty
  instead of inventing an empty value:

  ```axle
  fn next(mut self) : Entry | null {
      if (self.count == 0) { return null; }
      …
  }
  ```

  Comparison follows: `colour == Colour::Green` reads the payload through the
  same tag unwrap the bare comparison uses, and `== null` still asks the
  present flag, so an absent value is unequal to every concrete one.

  Previously the type passed `axle check` and then failed LLVM verification at
  `axle build`. A value type that *owns* a resource is refused instead, with a
  message naming the reason: its release would have to be gated on the present
  flag, and no teardown emits that shape yet — so the answer is a diagnostic,
  not a leak.

## [0.8.9] - 2026-08-21 — Arena-resident classes with `drop` and factory-call promotion

The arena stops refusing objects that have something to do when they die.

Axle's cheapest memory tier allocates by advancing a cursor and frees by
rewinding it — the chunks come back as raw bytes, with no record of what lived
in them. That is the whole performance claim, and it is why an object with a
`drop()` was kept out: the rewind would skip the teardown. The compiler now
keeps a list of the objects that *asked* for one, so the class with a
destructor gets the cheap tier and its `drop()` still runs.

### Changed
- **A class with a `drop()` can live in the arena.** An object whose teardown
  does something registers it with the allocator when it is created, and every
  scope that rewinds runs what it registered — in reverse order of creation,
  before the storage goes back — the function scope and the per-iteration loop
  scope alike. The allocation itself becomes a cursor bump instead of a
  `malloc`, and its release a rewind instead of a `free`.

  A program of plain data pays nothing for this: only a non-trivial class ever
  registers, and a scope that registers nothing emits neither the call nor the
  comparison it would be measured against. What decides is what the teardown
  *does*, folded along the inheritance chain — a class whose destructor only
  releases its own fields counts as much as one that closes a handle, and a
  class the compiler knows nothing about keeps the heap.

- **An allocation behind a factory call is promoted at the call site.** The
  escape analysis works one function at a time, so `let a = new Node(i)` could
  be promoted out of the heap while `let a = make(i)` could not — inside `make`
  the object is returned, which is an escape there, and it stayed a `malloc`
  and a `free` per call. A factory whose body is exactly one returned
  allocation now has that allocation spliced into the binding, and the *caller*
  gets its own verdict: a binding that stays local is promoted, one whose value
  is stored somewhere that outlives the frame is not.

  A loop calling such a factory once per iteration now runs at the speed of the
  same loop with the allocation written inline — which at `-O0` and `-O1` is a
  large difference, and at `-O2` none, because LLVM already inlined the factory
  and removed the pair itself. The gate is deliberately narrow: no `let` in the
  factory body, the result owned by the caller, no `own` parameter, and
  arguments simple enough to duplicate. Every refusal is queryable through
  `axle_why` rather than deducible from the source.

### Fixed
- **A destructor ran over an object the binding no longer held.** When a local
  was declared with an object the compiler had placed off the heap and was then
  reassigned — `let t = new Tracker(0); while (…) { t = new Tracker(i); }` —
  the teardown was registered against the *binding*, so at scope exit it fired
  exactly once, over whatever the binding last held: never the object the
  declaration allocated, and never at all for the ones reassigned away. Each
  object now runs its own `drop()`, at the scope that owns it, in reverse order
  of creation. The teardown of the object the declaration itself allocated is
  withheld rather than run over another object's storage, so that one leaks.

## [0.8.8] - 2026-08-20 — Lookahead prefetch on gathers

A loop that reads `table[index[i]]` — a *gather* — now issues a cache hint a
fixed number of iterations ahead of the read it anticipates. This is the one
access pattern the hardware prefetcher cannot help with: the address of the
next load is a value the current iteration has not read yet, so past the
last-level cache that stall is the loop.

Nothing about it is annotated and nothing about it is a new keyword. The
compiler recognises the shape, and the *decision to act on it is made by the
machine running the program*, not by the one that compiled it.

### Added
- **Lookahead prefetch on gathers, at `-O1` and above.** A `for … of` loop whose
  body reads an array through an index taken from another array — the histogram,
  the permutation walk, the lookup table — gets a `prefetch` for the element it
  will read `128` iterations later. The lookahead is clamped into the index
  array's own range, so it never reads outside it and never changes an answer.

  The pass is deliberately narrow: the outer index must be unpredictable (an
  in-order walk is already prefetched by the hardware, so a hint there is pure
  cost), the inner index must move in step with the loop, and it must be plain
  arithmetic over the loop variable — a call, a load or an assignment in that
  position is refused rather than run three times per iteration. A gather sitting
  under an `if`, inside a nested loop, or in a `try` is left alone: hoisting its
  index to the head of the body would evaluate it on iterations the program does
  not.

  Every loop that did not get one files a refusal naming the premise it was
  missing, readable through the `axle_why` tool the MCP server exposes
  (`target: not:prefetch`).

### Changed
- **Whether the hint fires is decided at run time, against the host's cache.**
  A prefetch pays on a table larger than the last-level cache and costs about as
  much as it saves on one that fits — so the threshold is a property of the
  executing machine, and the compiler emits a size test rather than baking in a
  number. The runtime reads the figure from `cpuid` or the operating system;
  `AXLE_LLC_BYTES` overrides it, and a host whose cache cannot be read issues no
  hints at all, behaving exactly as before. The test itself is lifted out of the
  loop, so a loop that declines the hint pays a compare and nothing more.

## [0.8.7] - 2026-08-20 — Unsigned integers and casts between any two integer types

Axle gets unsigned integers — `u8`, `u16`, `u32`, `u64` — and refuses the one
thing that makes them dangerous in C: mixing them with signed integers without
saying so. They reach as far as the stdlib containers, so `ArrayList<u32>` and
`HashMap<u64, V>` sort and compare their elements as what they are.

Two things that had nothing to do with unsigned integers came out with them,
because writing programs in the new types is what exposed them: `-85` is now a
negative literal rather than a negation applied to `85` (which is what made
`i64`'s own minimum unwritable), and printing a `T | null` works at all —
`println(xs.get(0))` on a container was a compiler error.

### Breaking
- **`u8`, `u16`, `u32` and `u64` are now reserved words.** A variable,
  parameter, field, or function named `u8` / `u16` / `u32` / `u64` no longer
  compiles; rename it. Identifiers that merely *start* with one of them
  (`u32_count`, `u8buf`) are unaffected, and so is the SIMD spelling `u8x16`.

### Added
- **The stdlib generics instantiate over the unsigned types.**
  `ArrayList<u32>`, `HashMap<u64, V>`, `HashSet<u8>` and the rest. Each unsigned
  width has its own ABI dimension rather than sharing the signed slot of the
  same size, so a container's `sort`, `compare` and `toString` read its elements
  as what they are: `[4000000000, 1]` sorts to `[1, 4000000000]` in an
  `ArrayList<u32>`, and the same bits sort the other way in an `ArrayList<i32>`.

- **The four unsigned integer types.** `let n : u32 = 4000000000;` holds a value
  no `i32` can, and every operation on it selects the unsigned instruction —
  division, remainder, comparison, right shift, widening, and conversion to
  float. `u64` prints its full range, so `18446744073709551615` reads as itself
  rather than as `-1`.

  There is no literal suffix. A literal takes the type of what it is written
  against: `n != 4000000000` compares two `u32`s, and `let x : u8 = 300;` is
  rejected because 300 is not a `u8` — with the type named in the message.

- **Casts between any two integer types.** `x as u32`, `x as i64`, `x as u8` and
  every other pair, including same-width pairs that change only the reading of
  the bits (`-1 as u32` is `4294967295`). Unsigned values convert to float
  correctly too: `u64::MAX as f64` is about `1.8e19`, not `-1.0`.

### Fixed
- **Printing a `T | null` works, and prints `null` when there is nothing.**
  `println(xs.get(0))` on an `ArrayList<i32>` — the most direct use a container
  has — was an internal compiler error, and an out-of-bounds read could not be
  printed at all. A `T | null` has two representations and both were read as a
  pointer: over a value primitive it is a tagged pair, not a pointer with `null`
  for a sentinel. A `string | null` also printed its address rather than its
  text. Both now render through the inner type's own rule.

- **`>>` on an unsigned value shifted in the sign bit.** The instruction was
  picked from the *operator* rather than the operand's type, so `>>` always
  meant an arithmetic shift: `u32(4000000000) >> 1` answered 4147483648 instead
  of 2000000000. The same held for `>>=`, and for the width reconciliation of
  `& | ^`, which sign-extended a narrow unsigned operand and let the invented
  high bits through the mask.

- **`u8x16` was two different types depending on how it was written.** The SIMD
  vector carried its lane signedness in a flag beside the element type, and the
  two spellings of the same vector filled them differently — comparing unequal
  while rendering identically, so a mismatch read `declared u8x16, initializer
  is u8x16`. Signedness now lives in the lane type, and there is no flag.

### Changed
- **`-85` is a negative literal, not a negation applied to `85`.** It always
  parsed, but the sign was a separate operator, so a declared type reached the
  magnitude and not the value: `let x : i8 = -85;` was rejected, and `i64`'s own
  minimum had no spelling at all (its magnitude is not an `i64`). An
  out-of-range negative literal now also names the value and the window it
  missed.

- **A bare integer literal takes the type of the slot it flows into**, wherever
  that slot is known — a declared type, a call argument, a SIMD lane. `xs.add(1)`
  on an `ArrayList<u32>` passes a `u32` rather than reporting "expected u32,
  found i32".

- **SIMD lane arguments are checked against the lane's exact type.**
  `u32x4(…)` takes `u32`s; building one from an `i32` needs a cast. Bare
  integer literals adopt the lane type, so `u32x4(1, 2, 3, 4)` is unchanged.
  Unsigned loops also auto-vectorise now, which they never did.

- **Mixing signed and unsigned in one operation is an error (E0037), not a
  silent conversion.** `a + b`, `a < b`, `a & b` where one side is signed and
  the other is not must say which reading is meant, with a cast on one side.

  This is the one rule that keeps the types worth having. The same 32 bits are
  `-1` read signed and `4294967295` read unsigned, and the two disagree about
  whether `-1 < 1u` — C answers *false* there. Rather than pick a side, Axle
  asks. Shifts are exempt (`x << n` does not join its operands), and mixing an
  integer with a float is unchanged (`u32 + f64` is `f64`).

- **Unary `-` on an unsigned type is an error (E0038).** It is well-defined —
  Axle's integer operations wrap, so `-a` on a `u32` holding 5 is 4294967291 —
  and that is the reason: the expression reads as "minus five". Use `~x` for
  the bitwise complement, or `0 - x` for a subtraction from zero.

- Out-of-range integer literals now name the type they overflow. The message
  said `<sized int>` for any type it had not been taught by name.

## [0.8.6] - 2026-08-19 — `-O0` means no optimisation and `-O1` becomes the default

`-O` becomes a ladder you can actually stand on: its lowest rung now runs none
of the compiler's own rewrites, which is what makes "is one of your
optimisations responsible for this?" a question with an answer. The same work
turned `@upsert` from a promise into a proof — the compiler checks the claim a
container's annotation makes instead of taking it, so a container that would
have miscompiled is now simply left alone.

### Breaking
- **`-O0` now means *no optimisation*, and the default is `-O1`.** Every level
  used to run the same fifteen HIR rewrites, with `-O` choosing only the LLVM
  pipeline behind them, so there was no way to compile a program without the
  compiler's own optimisations — and therefore no way to ask whether one of them
  is responsible for a behaviour. The ladder is now:

  | level | HIR rewrites | LLVM IR passes |
  |---|---|---|
  | `-O0` | only what correctness requires | none |
  | `-O1` *(default)* | all | none |
  | `-O2` / `-O3` | all | `-O2` / `-O3` |

  **No build changes what it produces:** a plain `axle build` was `-O0` and is
  now `-O1`, which runs exactly what it always ran. Scripts that pass `-O0`
  explicitly and expect optimised output want `-O1`. The one capability given up
  is LLVM's own `-O1` pipeline, which the numeric ladder spends on the new
  floor; `-O2` is the first level with an LLVM pipeline.

  `-O0` is a diagnostic instrument, not a fast-build mode: it compiles about
  twice as fast, and the binary is slower.

### Fixed
- **A user `drop()` no longer depends on where the object was allocated.** An
  owned class local that stayed on the heap — which is what happens with the
  escape/stack promotion turned off — got neither its destructor call nor its
  free, so `drop()` silently never ran and the object leaked. Reachable before
  only through internal tooling; `-O0` would have made it reachable from the
  command line, so the promotion is now required rather than optional while the
  heap path is fixed.
- **A container whose `@upsert` methods do not match the shape the fusion calls
  no longer breaks the build.** Declaring `@upsert("slot_write")` on a method
  taking one argument fewer than the rewrite passes it ended the compilation in
  an LLVM verification error, with no source location and nothing naming the
  annotation. The signatures are checked before the container is accepted, so a
  mismatch costs the fusion and nothing else.

### Changed
- **`@upsert` slot validity is proven, not promised.** The annotation says which
  method plays which part; it never said anything the compiler checked about
  whether that method is *safe* to call with a slot in hand. A `slot_read` or
  `slot_write` that reallocated the container would have had the fused form
  write through a stale index into a freed buffer. Both are now read: a method
  that stores a whole field, allocates, frees, or calls something that does is
  refused, and its container keeps its two probes. Which parameter carries the
  slot is read off the body too, so declaring `(self, value, slot)` is declined
  rather than silently crossed.

  The roles still say what they always said about *meaning* — that `probe` names
  the slot `lookup` would have read, and that `slot_write` targets an occupied
  one. Those stay yours to honour; their failure is a wrong number, never a bad
  write.

### Added
- **`axle_why` answers about three more kinds of decision.** Asking why a
  recursion was not turned into a loop, or why a pointer parameter carries no
  `noalias`, returned nothing at all — and nothing is also what a question with
  no refusals to report gives back, so the two were indistinguishable. Both now
  name the missing premise, as does the lookup-then-update fusion: which role a
  container never declared, which method is not proven, which parameter owns its
  argument. Each answer says what would have to change.

## [0.8.5] - 2026-08-18 — `--alloc-stats`, `@upsert`, `@checked` and owned children laid out inside their parent

Memory, where the language actually spends it. A struct now sits in memory the
way its alignments want rather than the way it was written; a class-typed field
its parent owns outright moves *inside* the parent; and the small buffer behind
every `string` is recycled instead of returned to the allocator and asked for
again. None of it changes what you write — the same source gets the denser
layout and the shorter round-trip — and `axle build --alloc-stats` is there to
show what your program asks the allocator for, since none of the static tiers
say how many times a site actually ran.

### Added
- **`axle build --alloc-stats` — what the program asked the allocator for.**
  Every memory decision the compiler makes is legible statically, and none of it
  says how many times a site *ran*: a site that allocates once and one that
  allocates three times per iteration carry the same stamp. The flag prints a
  parseable tally at exit — allocation count, bytes, frees, reallocs, and a
  size histogram — covering every allocator entry a compiled module can call,
  including the ones the stdlib and the runtime make on your behalf. Off costs
  nothing: without the flag the emitted code calls `malloc` exactly as before.
  The counts are exact, but the *duration* is not your program's — each
  allocation pays a call and two atomics, so time it with the flag off.
- **`@upsert("…")` — tell the compiler which of your methods probe, read a slot,
  and write one.** A keyed container written the ordinary way is asked for the
  same key twice:

  ```axle
  let c = counts.getOrDefault(word, 0);
  counts.put(word, c + 1);
  ```

  hashes `word` twice, walks the probe chain twice, and compares the key twice.
  Annotate five methods — `@upsert("lookup")`, `"insert"`, `"probe"`,
  `"slot_read"`, `"slot_write"` — and the compiler fuses the pair into a single
  probe followed by a hit/miss branch. `std::collections::HashMap` carries the
  annotations already, so the idiom above costs one probe with no change to your
  code. Any container of your own earns the same by declaring the same five
  roles; the compiler reads the roles and never a method name, so what you call
  them is your business.

  The pair need not be adjacent — a branch on the looked-up value may sit
  between them, as long as it calls nothing and touches neither the container nor
  the key. Anything else is left exactly as written.
- **`@checked` — an exception declares its own contract.** Which exceptions must
  be declared by their throwers used to be a list of nine names inside the
  compiler: no library could add to it, and renaming an exception would have
  moved it out of the checked family with nothing to say so. An exception root
  now marks itself `@checked`, and a subclass inherits the verdict through its
  base chain.
- **A stdlib module is reachable by its last segment.** `use std::math;` finds
  `std/numeric/math` because a module is spelled by its own name under its own
  root — a rule now, derived from the module list, where it used to be a
  written-out table that a new module was absent from until someone remembered
  to add a line. A stem two modules share resolves to neither, and an ambiguous
  spelling is reported as the unresolved name it is.
- **`native struct` / `native class` — a layout the compiler leaves alone.**
  Axle lays a type out by descending field alignment, not in the order you wrote
  it: `struct M { a : i8; w : i64; b : i8; }` is 24 bytes as declared, 14 of them
  padding, and 16 packed. The reordering is invisible to Axle code, because every
  access is translated at one point. It is *not* invisible to C, which computes
  offsets from the declaration. Mark a type `native` when its address crosses the
  FFI boundary, and its fields keep C order and C offsets — and no child object
  is ever folded into it. What `native fn` is to a call, `native` on a type is to
  a layout. Only mark what actually crosses: a `native` type gives up the
  packing, so one C never sees pays padding for nothing.

### Fixed
- **A thread that ends now returns the memory blocks its recycler still held.**
  Freed blocks are kept on a per-thread free-list so the next allocation of that
  size is a pointer pop, and a depth cap bounds what one *live* thread keeps —
  but a thread that ended kept whatever it last held, reachable from nothing.
  Since `spawn` is an OS thread, a program that spawns in a loop grew by a
  bounded amount per thread and an unbounded amount over its life.

### Changed
- **A field sits where its alignment wants, not where it was written.**
  `struct M { a : i8; b : i64; c : i8; }` cost 24 bytes, fourteen of them
  padding; packed by descending alignment it costs 16. A third off the type is
  a third more of them per cache line, which is the point — this is a cache
  lever, not an instruction-count one. The reordering is invisible to Axle
  code, because every field access is translated at a single point. Excluded,
  each because its layout is an ABI rather than a preference: stdlib types,
  exception classes, `async fn` frames, and anything marked `native`.
- **An owned child now lives inside its parent.** `class Pair { a : Wrap;
  b : Wrap; }` was three heap objects and two indirections; it is now one
  object, and `p.a.value` is a fixed offset instead of a dependent load. The
  compiler folds a class-typed field into its parent when the child is created
  by that parent and never observed apart from it. Passing it to a function is
  fine when the callee provably keeps no copy and frees nothing — which is what
  makes a class that owns its parts and lends them to helpers benefit. Bound to
  a name, returned, stored elsewhere, or read through `?.` keeps the old pointer
  field, as do refcounted `Shared<T>` fields, anything in a class hierarchy,
  and anything marked `native`. On a loop building one such object per
  iteration: **three times fewer allocations, 57 % less wall clock**. Nothing
  to write differently — the same source gets the denser layout.
- **A `string` key is no longer copied when it is already present.** The copy a
  container takes of a key it stores now happens only on the branch that inserts,
  because that is the only branch that keeps it.
- **The buffer behind a `string` is recycled rather than returned and asked for
  again.** Measured over the bench corpus, the allocation volume of this
  language is not objects — it is millions of 8-to-15-byte string buffers, one
  taken and released per element. Both ends now go through a per-thread
  size-classed free-list, so the common case is a pointer pop instead of an
  allocator round-trip. At `-O3`, best of five, interleaved: a word-frequency
  count over three million allocations **472 → 334 ms (-29 %)**, a
  string-keyed map over half a million **105 → 89 ms (-15 %)**. The gain
  tracks allocation volume, so a program that allocates little sees little.

## [0.8.4] - 2026-08-18 — MCP introspection tools: `axle_why`, `axle_matrix` and `axle_trace`

Ask the compiler *why*. Every tool until now reported a state — this is the HIR,
these are the facts, here is the IR — and left the question that actually costs
hours unanswered: why did this optimisation not apply *here*, and why does this
instruction exist. An unapplied optimisation leaves a default value behind, and
a default cannot be told from a pass that never looked.

The compiler now keeps two records while a tool asks for them, and three
`axle_mcp` tools read them. Nothing is recorded, built or allocated on an
ordinary compilation, and a build made while recording emits a byte-identical
binary.

### Added
- **`axle_why` — the direct question.** `not:<subject>` lists every refusal,
  each naming the premise that is missing *and* what would supply it;
  `fn:<name>` gives every verdict taken inside one function; `summary` ranks
  where the proofs are failing; and `ir:<ssa-name>` goes from an emitted value
  back to the node that produced it and to what was decided about it. On
  `a[i - 1]` under `if (i >= 0 && i < a.length)`, the answer is `upper=true
  lower=false` → *prove the index non-negative* — the guard proves `i <
  a.length` and says nothing about `i - 1 >= 0`.
- **`axle_matrix` — N sources × M configurations, reporting only what differs.**
  A configuration is an optimisation level *and* a set of transforms to run
  without, which is the only way to attribute an effect to a pass rather than
  argue it from the pass's source. Counting the HIR and counting the emitted
  LLVM are separate stages on purpose: "the transform changed nothing" and "the
  transform changed something and LLVM reached the same place anyway" are
  identical in the IR and opposite in meaning.
- **`axle_trace` — the pipeline, pass by pass**, each row saying whether it ran
  and whether the program came out different. Total by construction: a pass
  nobody instrumented still reports.
- **An annotated HIR dump**, opt-in, adding one line per decision with the pass
  and rule behind it. `--emit=hir` is unchanged.

## [0.8.3] - 2026-08-16 — Minor fixes

Three memory bugs that produced a wrong answer rather than a crash: a lost
write, a read of freed memory, and a free aimed inside its own allocation. All
three are silent — no diagnostic, no signal, just a value that is not what the
program computed.

### Fixed
- **Writing through an inline array field now reaches the object.**
  `class Box { slots : i64[4]; }` holds its array inside itself, and
  `self.slots[i] = v` addressed a *copy* of the field: the store landed in a
  temporary discarded on the next line. The field read back as whatever it held
  before. The same hole reached one level down, so `outer.inner.slots[i] = v`
  and `boxes[i].slots[j] = v` were lost the same way. A write now resolves its
  receiver to the receiver's own storage, which a read never needed to.
- **Rebuilding an owned field from its own old value no longer reads freed
  memory.** `self.buf = new Buf(self.buf.len + 1)` — the ordinary
  grow-from-the-old-one idiom — released the field *before* the assigned value
  was evaluated, so the read that sizes the new object landed in the block just
  freed. It read plausible bytes rather than crashing, which is what made the
  wrong answer look like an arithmetic bug. The release is now skipped on that
  shape; the displaced value leaks instead, which is the safe direction and the
  one every other case of this release already takes.
- **`free(buf)` on a `malloc<T>(n)` buffer now releases the allocation instead
  of a pointer 16 bytes inside it.** The buffer is laid out
  `[ capacity | length | data… ]` and the binding holds the data pointer, so
  the block the allocator owns starts earlier; the emitted free aimed at the
  data. That is heap corruption, not a failed call — it surfaces as a crash
  somewhere after the free rather than at it. Above 2 MiB the same free also
  handed an `mmap`'d region to `libc::free`; it is now unmapped at its exact
  original size. Only a hand-written `free()` was affected: the scope-exit
  release the compiler inserts has always been correct.

## [0.8.2] - 2026-08-14 — Leaner `-O0` builds, word-at-a-time string hashing and key leak fixes

Correctness fixes where the compiler told LLVM something that was not true —
about what a pointer may alias, what a parameter may write, and what a value may
be — plus a round of work on what a `-O0` build costs.

### Fixed
- **A container no longer leaks the copy it made of a `string` key when a slot
  is removed and the container later grows.** `remove` marked the slot as a
  tombstone without releasing what it held, and the growth path carries over
  only live slots and frees the old buffer flat — so the container's own copy
  died with it. The window is exactly *remove, then rehash*; teardown always
  covered it. Affects `HashMap` and `HashSet` keyed by `string`.
- **A buffer written through a parameter is no longer marked read-only.** A
  parameter whose *interior* address escapes — the shape behind
  `core::bytes::putStr`, where the address is handed to a copy that writes
  through it — was treated as only read, which licenses LLVM to keep a value
  the copy has since overwritten. Taking an interior address now counts as an
  escape.
- **A field handed to `free` is no longer also advertised as never null.** The
  emitted IR claimed `nonnull` and `dereferenceable` on a pointer loaded from a
  zero-initialised struct and freed two instructions later. Nothing acted on the
  contradiction until a redundancy pass forwarded the zero into the load.
- **An unreachable value no longer reads as an unbounded one** in the interval
  domain, where a logical shift folded "not provably non-negative" together with
  "cannot happen". A contradiction that answers *unbounded* is how a bound comes
  to be licensed by code that never runs; bounds and division guards rest on
  this domain.
- **A call through a trait is no longer treated as an unknown callee** by the
  throws analysis: the implementer set is closed and known, so a program that
  cannot raise stops paying for exception checks that can never fire.
- **A relational minimum is now bounded below by both of its operands**, not one.

### Changed
- **`-O0` builds are smaller and do less work.** Allocation sizes are emitted as
  numbers instead of expressions LLVM has to fold; a narrowing cast that
  provably keeps its value says so, and LLVM folds the widen/narrow round trip;
  the arena's chunk base and capacity ride registers instead of being reloaded
  from thread-local storage each iteration; and the `-O0` pipeline runs the one
  redundancy fold it was missing. These change no result — a `-O0` binary
  computes what it always did, with fewer instructions.
- **Writing an element through a container no longer blocks optimisation across
  the whole program.** An indexed store carried no alias tag — it was typed as
  though it produced nothing, which classifies as *may alias anything* — so LLVM
  had to assume every `ArrayList<T>.set` (and every `setUnchecked`) could touch
  any memory at all, and stopped moving loads, hoisting them out of loops or
  dropping dead ones across it. The matching read always carried its tag, so
  this was the write side of every container, one-sided.
- **`string` hashing and equality read machine words instead of bytes**, which
  is felt by every `HashMap<string, …>` and `HashSet<string>` lookup.
- **Freeing a large buffer no longer reads as writing everything.** The huge-tier
  release carried no description, so a call to it was assumed to clobber every
  location the caller holds; it touches the buffer being freed and the
  allocator's own bookkeeping, and now says so.
- **A vector load or store is aligned to its element type** rather than to one
  byte, so an indexed `f64x8.load` no longer advertises the weakest possible
  alignment to the backend.
- **More bounds checks are proven away**: a container's size accessor now
  witnesses the truncation it performs, a shift by one is recognised as a
  halving and earns the same bound as a division, and the width established by a
  bounds proof is read back where a narrowing cast needs it.
- **An allocation whose count is provably non-negative drops its sign check** —
  including counts that are bounded without being written as a literal, such as
  a `T[n]` under `if (n >= 0)` or a masked index.
- **A loop proven to run a handful of times is no longer vectorised.** The trip
  count is now established before the pass that decides, so a short loop stops
  paying for a vector body, an epilogue and a horizontal reduction it cannot
  repay.

## [0.8.1] - 2026-08-11 — Generic structs and faster `HashMap` and `HashSet`

A release about who owns a `string` and who pays for a bounds check. A container
now takes its **own** copy of a `string` element instead of the caller's buffer,
which removes a class of use-after-move error from ordinary code and closes three
paths where an owned string was freed while something else still held it — one of
them a hard abort inside `catch`. The performance work is on the containers
themselves and on the checks a debug build carries.

### Breaking
- **A generic `struct` may no longer be instantiated with another generic's type
  parameters.** `struct Slot<A, B>` used as `Slot<A, B>` *inside* `Box<A, B>` is
  now rejected with E0001. It previously compiled and produced wrong values: a
  struct is a value type, so its layout **is** the instantiation, and forwarding
  left the template's own field lowering in place — `Box<i64, f64>` returned a
  wrong `f64` and still exited 0. Migration: instantiate the inner struct with
  concrete types (`Slot<i64, f64>`), or make it a `class`, which surfaces as a
  pointer and may forward. This affects declarations only; no existing *correct*
  program is rejected.

### Added
- **Generic structs.** `struct Pair<A, B> { k : A; v : B; }` can now be
  instantiated with concrete type arguments, and each instantiation is its own
  value layout — so `Pair<i64, f64>[]` stores the pair **inline**, one array slot
  per element, with no pointer chase. Previously only generic *classes* existed.
- `std::collections::HashMap` / `HashSet` keyed by `string` can now hand the same
  key to two containers (`a.put(k, 1); b.put(k, 2);`), each keeping its own copy.

### Changed
- **A container copies a `string` element instead of consuming it.** Reading a
  `string` after handing it to a container used to be E0501
  (`use_after_consume`); it now compiles, because the container acquired its own
  copy:

  ```axle
  let s : string = "k_" + suffix;
  m.put(s, 1);
  return s.length;      // was E0501, now fine — `s` is still yours
  ```

  The acquisition follows the element type: a `Shared<U>` element takes a
  reference count, a `string` is copied, and a plain class is still **moved**
  (reading it afterwards remains E0501 — a class has no payload-copy operation).
  The copy is skipped where it would be wasted: a value whose only owner is dying
  at the call (`m.put(I64::toString(i), i)`) is handed over untouched, and a
  string literal is passed bare. On 400 000 puts of a dying producer that is
  30 ms against 39 ms.

  What this costs when the copy does happen, measured in isolation: ~20 ns per
  acquisition. The equivalent Rust `HashMap<String, i64>` clones on every insert
  too, so this is not a relative cost.
- **`HashMap` / `HashSet` grow 4x while small and 2x once large** (crossing at
  65 536 slots). Fewer rehashes on the way up, and the peak allocation stays
  where doubling puts it. Measured at `-O3`: a 3-million-key map **1.65x**,
  a mixed-workload map **1.30x**, resident memory equal or lower. A constant 4x
  was measured and rejected — it costs 21% of the time win and 62% more memory on
  the large map, because the final grow overshoots fourfold.
- **A scalar-keyed map stores its key/value pair as one array of entries.** For
  `HashMap<i64, i64>` and friends, a lookup touches one cache line instead of two
  and a rehash walks one buffer instead of two. Measured at `-O3`: **1.06x** on an
  integer-keyed map, **1.14x** mixed, **1.39x** on a 3-million-key map. The gain
  is the halved allocation and copy churn per grow, not the cache level — a map
  small enough to sit in L2 measures 1.00x. A `string` key keeps the two-array
  layout, which measurement prefers there.
- **Copying a `string` is now inline code rather than a call into the runtime.**
  The optimiser can see through it — alias analysis learns about the fresh
  buffer and registers stop spilling around it — which is the difference between
  ~20 ns and ~114 ns per copy. The runtime entry point remains for the cold
  edges (a null source, an oversized payload, a failed allocation), so the
  out-of-memory behaviour is unchanged.
- **Debug (`-O0`) builds carry fewer redundant checks.** Bounds checks on the
  write path of the hash containers are roughly halved (15 to 7 traps on an
  integer-keyed workload, 17 to 9 string-keyed, 11 to 5 for a set), and a
  hand-written open-addressing map in user code goes from 26 to 11 — the proof no
  longer depends on the container's grow helper being named with a `__` prefix, or
  on its mask being read straight off the field rather than through a local. A
  `malloc<T>(n)` whose count is provably non-negative no longer emits the `n < 0`
  compare and its panic block, and one whose count has a proven ceiling drops the
  checked size arithmetic too. Optimised builds already removed most of these, so
  `-O3` timings are unchanged by that part.
- **A bound now follows a value through a call and back.** It reaches a *method's*
  parameter, not only a free function's, and survives a cycle where a caller's loop
  feeds its argument from the callee's own return (`s = mix(s, …)`). An internal
  `/` or `%` on such a value lowers unsigned instead of carrying a signed remainder
  with divisor-zero and `INT_MIN / -1` guards. On a mixed-workload map benchmark
  that is **1.07x** at `-O3`, interleaved run by run.

### Fixed
- **Reading an exception's message inside `catch` aborted the process.**
  `let m : string = e.getMessage();` freed the exception's own `message` field,
  and the allocator killed the process on the second release
  (`free(): double free detected`). A standard-library method with no visible body
  was classified as returning a freshly allocated buffer purely from its
  signature; it now reports whether it hands back a field of its receiver, and
  that answer travels with the standard library. The abort only appeared when the
  result was **bound** to a local, which is why comparing it in place never
  showed it.
- **An owned `string` passed to a constructor was freed while the new object
  still held it.** `new Node(s)` (and the heap, shared, arena, array-literal and
  tuple forms) did not count as an escape, so the string was released at the end
  of the statement that stored it.
- **An owned `string` stored by a standard-library container method was freed
  twice.** A parameter of a container body was reported as non-retaining
  whenever that body was not visible in the current compilation, so the caller
  released a buffer the container had kept.
- **An owned `string` read out of an array through a named binding could be
  freed twice.** `let k = keys[i]; f(k);` hid the element pointer behind a
  binding, which the element-ownership walk did not follow.
- **A bounds check was dropped on an index whose bound was never proven.** A
  function returns through two forms — an explicit `return e;` and an implicit
  trailing expression — and the interprocedural return bound was derived from
  the first alone. A body with both then advertised a bound its own tail path
  breaks, and a caller indexing with that result compiled the access with no
  guard:

  ```axle
  fn pick(x : i64) : i64 {
      if (x < 0) { return 0; }   // the analysis read only this
      x + 3;                     // …and this is what runs
  }
  let slots : i64[4] = [ … ];
  slots[pick(1)]                 // index 4, unguarded
  ```

  The same program with `return x + 3;` was always correct, so the shape was
  invisible to any test that spelled its returns out.
- **Storing an exception's message in a container aborted the process.**
  `m.put(e.getMessage(), v)` handed the container the exception's own `message`
  buffer instead of a copy, and both then released it. `Exception::getMessage`
  returns a field of its receiver rather than a fresh buffer, and the
  container-acquisition pass was re-deriving "is this a fresh buffer?" with a
  rule that missed exactly that case. Reading the same field directly
  (`m.put(e.message, v)`) was unaffected.
- **An owned `string` in an eagerly-evaluated operand position leaked.** Only a
  fixed list of positions was scanned for temporaries to release; anything else
  — including positions added later — silently leaked. Every expression form is
  now classified, and a new one cannot opt out by omission.

## [0.8.0] - 2026-08-09 — `Exception` becomes the only exception root, plus fixes for `Shared` and `spawn` lifetimes

The release is dominated by one internal campaign — every semantic fact the back
end consumes now travels from the front end as data instead of being worked out
twice. Most of the fixes below were found by it, and they share a shape: a fact
re-derived in codegen, kept in agreement with its upstream twin by a
`debug_assert!` that asserts nothing in a release build. **Changed** says what
that means going forward.

### Breaking
- **`Throwable` and `Error` are gone; `Exception` is the root of the hierarchy.**
  Every exception derives `Exception`, implicitly when it names no base, and
  `Exception` itself derives nothing. Migration: `catch e : Throwable` becomes
  `catch e : Exception` — it was already the catch-all in practice, since nothing
  outside the `Exception` branch was ever throwable — and anything written
  `: Error` derives `Exception` instead. Nothing in the standard library or the
  sample corpus named either type, so this should be invisible outside code that
  spelled them explicitly.
- **`Object` is no longer catchable.** It was reaching the throwable circuit by
  name, which made `catch e : Object` legal. It is a plain class; catching it is
  now rejected (E0001).
- **A `class` may no longer sit in the exception hierarchy, and an `exception`
  may no longer derive a class.** `class Foo : Exception` was already rejected,
  but `class Foo : IOException` — or any other stdlib exception — compiled
  *silently* and produced a class that inherited `message`, was neither throwable
  nor catchable, and carried a field layout the exception ABI does not expect.
  Both directions of the crossing are now E0001. Declare it
  `exception Foo : IOException { … }`.

### Added
- **`getMessage()` works on every exception.** The accessor is declared on the
  root and inherited by the whole hierarchy. Before this release it resolved on
  nothing — `e.getMessage()` on any caught exception failed with "method not
  found" — so `e.message` was the only reading. Both now name the same slot.

  One caveat, because it bites on Linux and not on Windows: **do not bind the
  result to a local** (`let m : string = e.getMessage();`). The value is the
  exception's own field, but the compiler classifies a synthesised stdlib
  method's `string` return as a fresh buffer and emits a release for it — an
  invalid free that glibc aborts on. Compare or pass it in place, or read
  `e.message`. Tracked as a defect; the classification is a property of how the
  declaration is spelled rather than of what the callee returns.
- **E0742** rejects a class whose base's field layout cannot be resolved. Laying
  out a derived class without its base shifts every own field down by the number
  of inherited ones, and codegen transcribes those offsets into GEPs with no
  diagnostic. Hint: declare or import the base before the class that extends it,
  and keep the inheritance chain within the depth limit.

### Changed
- **Semantic facts are decided once and carried, not re-derived.** The compiler's
  founding contract is that `axle_sema` decides and `axle_codegen` transcribes.
  This release makes it structural rather than aspirational: the facts codegen
  reads — allocation tier, index signedness, division guards, enum payload
  teardown, TBAA alias class, receiver ABI, constructor initialisation, async
  result disposition — are now total enums carried on the HIR node itself, and
  codegen reaches the HIR through a single reading surface instead of walking it
  wherever it likes. A proven fact can also carry *which pass concluded it, and
  from what*.

  What that buys a user is narrow but real. The defect shape this release fixes
  repeatedly — two places computing the same classification, agreeing today,
  drifting on the next change, with a release build asserting nothing — becomes
  hard to write rather than merely discouraged: the classification lives in one
  function, a new variant is a compile error in every consumer instead of a
  silent fall-through, and CI gates reject the patterns that used to reintroduce
  it. It does not make the compiler correct. It removes one class of silent
  divergence, and makes the next member of that class fail loudly.

  Some of those gates exist because the failure already happened. One now checks
  that the hash-seed initialiser and the sites reading the seed answer to the
  same predicate: they had drifted, and every hash keyed against zero — no crash,
  no diagnostic, no wrong answer, just the HashDoS resistance the containers
  advertise silently absent.
- **More load metadata is emitted, where sema can actually back it.** A `char`
  load carries its representation range, and a returned owned object is marked
  dereferenceable to its size. Proofs from the flow-sensitive value-range
  analysis deliberately stay in `@llvm.assume` rather than `!range`: `!range`
  asserts a property of *every* execution of the instruction it sits on, and LLVM
  hoists speculatable loads with their metadata attached, so a bound established
  by a branch would become false above it — poison, folded to `unreachable`.

### Fixed
- **Auto-vectorisation could drop a bounds check.** A loop of the shape
  `d[i] = -s[i]` vectorised while the source's index stayed unproven, and the
  emitted load carries an elided bounds check by contract — an out-of-bounds read
  on an index nothing established.
- **`f32[N]` and `f64[N]` buffers could be sized and zeroed wrong.** The element
  width was recovered by printing the LLVM type and comparing the text against
  `"float"`. Too small a width zero-fills only part of the buffer and leaves the
  tail holding whatever the allocator last left there; too large writes past the
  allocation. It now comes from the element type's storage size.
- **A `Shared<T>` could be freed while another binding still named it.** When the
  initialiser reached its value through a chain containing a call
  (`b.me().item`), the co-ownership `RefcountInc` was correctly refused — running
  the chain twice would run the call twice — but the scope-exit `RefcountDec`
  fired anyway, decrementing a count nobody had raised.
- **A buffer handed to `spawn` could be freed while the thread still read it.**
  The reclaim walks did not model `spawn`, so a reassignment after the spawn
  released a buffer the new thread was still using.
- **An enum payload that owns a resource could leak on drop.** Codegen re-derived
  which payload fields own something and kept it in step with the sema-side
  classification by a `debug_assert!`. In a release build, a field classified as
  owning upstream but unmatched there emitted a drop that freed nothing.
- **Owned locals leaked when a call threw.** The post-call unwind edge bypasses
  the statement list, so the scope-exit cleanups sema had stamped for the
  throwing call were never replayed on it.
- **An inlined division could adopt a neighbour's guard decision.**
  `inline_trivial` splices a `return <arith leaf>` body into every call site as a
  renumbered copy, and each copy must carry its own answer to "signed or
  unsigned, guard or no guard". A copy that picked up another site's "both
  operands proven `>= 0`" lost the guard its own operands needed.
- **A divisor whose range narrowed to nothing kept no guard.** An empty interval
  is vacuously bounded below by one — every statement holds of a set with no
  members — so read as a proof it said "this divisor is `>= 1`" and discharged
  the signed-division guard. A contradiction now proves nothing on either side.
- **Two HIR nodes could share one identity.** Implicit numeric widening at an
  argument or return boundary, and nullable-parameter wrapping, built their cast
  node reusing the id of the operand that survived as its own child. Every
  per-node cache and id-keyed table treats an id as unique, so a collision at
  those boundaries could return one node's answer for another's.
- **Generic traits ignored their own type parameters.** A `trait List<T>`'s
  method signatures resolved `T` to nothing, because the trait's parameters were
  never pushed into the resolver's scope.
- **A `--target-cpu` / `--features` build could compile against the wrong
  machine.** The target-machine cache key omitted both, so two differently tuned
  builds in one process shared the first machine created.
- **E0740 no longer fires on two shapes that cannot dangle.** A native
  constructor's empty body is a declaration, not a path through construction, and
  a static `T[N]` field is inline storage with no pointer to leave null. It also
  now sees a `self.f = …` written in a nested position. What it tests is whether
  leaving *this* field at zero hands back a live pointer that is not there — an
  `i32` at 0 is harmless, and a `Nullable<T>` at null is what the language says.

## [0.7.1] - 2026-08-08 — Typed raw-pointer indexing and fixes to string-keyed tables

### Added
- **`p[i]` indexes a typed raw pointer**, reading and writing the element at
  that stride — `*p` at an offset, the same projection `*p` performs. It
  previously typed as `void`: the read was absorbed silently and the write was
  rejected as "cannot assign to a slot of type void". Like every other raw
  pointer operation it is confined to an `unsafe` block.

### Breaking
- **`hashString` and `hashI64` return different digests.** `hashString` is now
  SipHash-1-3 (seed 0) rather than a multiply-mix, and `hashI64`'s SplitMix64
  finaliser uses the zero-filling `>>>` its specification calls for rather than
  the sign-propagating `>>`. Both remain deterministic and stable across runs,
  but a digest persisted by an older build — a content-addressed cache key, an
  on-disk checksum — will not match one computed now.
- **The byte-buffer helpers in `std/core/bytes` take a `ptr<i8>`**, not an
  `i64` address: `putByte`, `getByte`, `putStr`, `putStrLen`, `putUtf8` and
  `utf8Valid`. A caller holding an integer address converts once at the
  boundary; carrying the buffer as a pointer is what keeps each access a
  `getelementptr` instead of an `inttoptr` alias analysis cannot see through.

### Changed
- **`HashMap<string, V>` and `HashSet<string>` hash their keys with
  SipHash-1-3**, a keyed pseudo-random function, in place of a keyed
  multiply-mix. HashDoS resistance is a claim about collisions under an unknown
  key, and the previous construction keyed only the ends of the mix: its
  finaliser was a bijection over an already-collapsed state, so two keys
  collided under every key or none. Measured cost on hash-dominated workloads:
  `word_freq_topk` +27%, `hashmap_string` +17%; integer-keyed tables are
  unaffected. Code hashing trusted input that wants the old speed can call
  `fnv1aBytes` directly.

### Fixed
- **`&arr[i]`, `&obj.field` and `&*p` now yield the address of the element, the
  field, and the pointee.** They previously evaluated the operand as a value,
  spilled that value into a hidden stack temporary, and handed out the
  temporary's address — with no error and no warning. Since the only use for such
  a pointer is to give it to something that writes through it (a `memcpy`, an FFI
  shim), the write landed in dead memory and the real target kept its old
  contents. Any code that passed `&<element>` to a native function was silently
  writing nowhere; it now writes where it reads. `&42` and other by-value
  operands keep their previous meaning — a fresh temporary, since they name no
  storage.
- **String-keyed tables were hashing against a key of zero.** The seed is drawn
  from the OS CSPRNG in `main`'s prologue, but the flag deciding whether to draw
  it only saw a `hash_key` call the user source spelled — and a container's call
  arrives by instantiation of a stdlib template, which never crosses that path.
  Every `HashMap` / `HashSet` in existence therefore ran unkeyed, and the
  HashDoS resistance the containers advertise was absent. There was no crash and
  no wrong answer; the digests were simply predictable.
- **A local `string[]` leaked every payload it held.** The scope-exit release
  freed the pointer buffer and never walked the strings, so a function that
  filled an array with fresh strings and abandoned it lost all of them: 157.9 MB
  of RSS at 5 000 × 1 000 strings, now flat at ~1.8 MB. The elements are freed
  only where this scope provably owns them alone — an array whose elements are
  moved into a container, handed to a caller, or bound to a name keeps releasing
  the buffer alone.
- **`realloc` no longer receives a wild pointer when growing a
  never-allocated buffer.** The recognised grow idiom hands the old buffer's
  allocation base to `realloc`, computed as `pointer − 16`; on the first growth
  of a zero-initialised field that pointer is null, and `−16` from it is not.
  A null buffer now reaches `realloc` unoffset, where the C standard defines it
  as `malloc`.

## [0.7.0] - 2026-08-06 — Enforced field and method privacy, and bounds proofs between values

### Breaking
- **Field and method privacy is now enforced.** Three things that previously
  compiled are now errors:
  - reading or writing a private field from outside its module (`E0004`);
  - calling a `__`-prefixed private method from outside its own class (`E0519`);
  - exposing a private type through a public signature (`E0035`).

  *Migration*: make the member `pub` if it is genuinely part of the type's
  surface, otherwise route through a public accessor. The diagnostic names the
  member and the module boundary it crosses.

  This is not only hygiene, and it is why the release is built around it. Every
  proof in **Changed** below rests on an invariant like "`self.keys.length` equals
  `self.cap`" or "`self.len <= self.cap`", and such an invariant holds only while
  the class's own methods are the only writers. Enforcing privacy is what turns
  "nobody else writes this" from an assumption into a fact, and what makes the
  set of call sites for a private helper finite and enumerable — the premise the
  whole-program stage discharges its preconditions against. Without the
  enforcement, the optimisation would be unsound rather than merely weaker.

### Changed
- **The compiler now proves relationships *between* values, not just ranges of
  one.** Until now an index was checked against what was known about it alone —
  "`i` is in `[0, 8)`". That misses almost every real access, because the useful
  fact is a *relation*: `i < len`, `mask == cap - 1`, `parent <= i`,
  `slot <= mask`. The new analysis carries those relations through a function,
  around its loops, and across calls into other functions, and combines them with
  the per-value ranges through a single question — *is `0 <= index < bound`?* — so
  an access whose upper half comes from one source and whose lower half comes from
  another is now proven, where before neither source could close it alone.

  What that removes, concretely:

  - **Bounds guards.** Across a 110-module corpus the analysis poses 861
    obligations and discharges 224 of them, removing the runtime compare and the
    trap branch at each. The shapes it reaches are the ones real code is built
    from: an index masked by a capacity (`slot = h & self.mask`), a heap's
    sift-up/sift-down neighbours (`(i - 1) / 2`, `2 * i + 1`), a field-length
    relation (`self.keys.length == self.cap`), a size floor established by a
    caller and consumed inside the callee, and a stencil loop's neighbour
    offsets.
  - **The fault machinery around accessor calls.** A function that returns `null`
    or throws *only* when a relation holds — `ArrayList.get` returning `null` when
    `index` is out of range, `set` throwing — is fault-free once the caller
    proves that relation false. The nullable box the callee builds, the caller's
    `?? default` unwrapping, the callee's throwing status, and the exception
    poll after the call all die together, because they ride the same branch. On
    the `dijkstra_heap` benchmark at `-O0` that is **40 nullable boxes and 13
    exception polls** removed from one module. Nothing here is
    container-specific: the rule is about a fault guarded by a relation, so a
    user's own `Matrix.at(r, c)` or `RingBuffer.peek()` gets the same treatment.

  **Where it stops, deliberately.** An index read *out of* an array
  (`dist[node]` where `node` came from an `i32[]`) is not elidable — nothing in
  the program states its range — and the analysis leaves those checked rather
  than guessing. Same for an index whose bound needs a fact about an array's
  *contents* (a CSR prefix sum), or a mask wider than the array it indexes, where
  eliding would be an out-of-bounds write rather than an optimisation. An
  unproven access keeps exactly the check it had.

  **Compile time.** The analysis only runs its expensive whole-program stage on
  functions that give it something to prove: on `dijkstra_heap` that stage goes
  from 3.7 ms to 38.5 ms, taking the whole compile from 0.11 s to 0.14 s. A
  program that offers no candidate pays nothing measurable.

- **A hand-written grow-and-copy is compiled as one `realloc`.** The common
  container-growth idiom — bind the old buffer, allocate a bigger one, copy the
  live prefix across, free the old — is recognised as a single reallocation and
  handed to the allocator, which extends the block in place when it can. The copy
  and the free are *deleted*, not made cheaper: on `dijkstra_heap` at `-O3` the
  growth path is one `realloc` call with the copy loop gone. Any shape that does
  not match exactly is left alone — a free that also tears elements down (a
  `realloc` moves elements, it does not destroy them), a zero-filled allocation
  (nothing can zero the tail `realloc` adds), an old buffer still read after the
  free, or an allocation on a tier the C allocator does not own.

- **An immutable `let` now folds like the `const` it means.** A value bound once
  and never reassigned propagates into the code that reads it, so a `let` used to
  name a constant no longer costs more than writing the constant. A binding the
  body writes anywhere — including through `&x` — is left alone.

### Fixed
- **A re-bound buffer is guarded against the buffer it actually holds.** A
  buffer's compile-time element count was recorded from its *declaring*
  initialiser and never invalidated, so after

  ```
  let a : i32[] = malloc<i32>(64);
  a = malloc<i32>(4);
  ```

  every bounds check on `a` still compared against 64. Writing `a[20]` therefore
  passed the guard and stored four bytes at offset 80 of a sixteen-byte
  allocation — sixty-four bytes past its end, with no trap and no diagnostic.
  Silent heap corruption in a program that looks correct. Both the checks and the
  optimiser's own proofs believed the stale count, so the miscompile survived
  every downstream pass.

  A re-bound buffer is now guarded against the length of the buffer live at the
  access, read from the allocation's own header. The mirror case is fixed by the
  same change: re-binding to a *larger* buffer previously aborted a correct
  program at the old, smaller bound.

  If you have code that re-binds an array variable, this release is the one that
  makes its bounds checks mean what they say.

## [0.6.9] - 2026-07-23 — Fast division by a loop-invariant value

### Changed
- **Dividing by a loop-invariant runtime value is now several times faster.**
  When a signed integer `/` or `%` inside a loop divides by a value that does
  not change across the loop — a parameter, or a local set once before the loop
  (e.g. a divisor read from input, a grid width, a batch size) — the compiler
  now replaces the ~40–90-cycle hardware division in the loop body with a
  multiply-based sequence whose one-time setup is computed once, before the
  loop, and reused every iteration. LLVM only ever did this for *constant*
  divisors; a runtime divisor previously paid the full hardware division on
  every iteration even at `-O3`. A tight loop dividing by such a value drops
  from ~0.9 s to ~0.2 s (≈4× faster). Results are bit-identical to the hardware
  division for every divisor, including negatives and `INT_MIN`; the transform
  is applied only at `-O1` and above, and array-index computations keep their
  existing (already-optimised) lowering.

## [0.6.8] - 2026-07-23 — Cheaper `Shared` allocation, no RTTI header for monomorphic classes and an `-O2` refcount miscompile fixed

### Breaking
- **`new shared T()` out-of-memory now aborts the process** instead of raising a
  catchable `IllegalStateException` — the same policy as `Box::new` / `Rc::new`
  and the arena / heap allocator tiers. A `try`/`catch` can no longer recover a
  `new shared` allocation failure; every other exception, including a throwing
  constructor, stays fully catchable. Only the allocation-failure path changed —
  and that is what lets the allocation inline (see **Changed**).

### Changed
- **Integer division by a non-negative helper parameter now lowers unsigned.**
  When a function's integer parameter is proven `>= 0` at every call site, its
  internal `/` and `%` (and the constant `/2`, `/4`, … power-of-two divides)
  emit the shorter unsigned form — a bare shift instead of the signed
  sign-correction sequence, and `udiv`/`urem` with a lighter guard — value-
  equivalent because the operands are non-negative. A Newton integer-square-root
  kernel (Project-Euler #9) drops ~32% at `-O0` (143→97 ms) and ~26% at `-O3`
  (142→104 ms); the loop-carried `/2` that previously stayed signed even at `-O3`
  is now a single shift. The divide-by-zero guard is unchanged (`>= 0` does not
  imply `!= 0`), and a parameter that any call site could pass negative keeps the
  signed lowering.
- **`Shared<T>` allocation churn is ~4× cheaper.** The reference-counted heap
  now recycles freed blocks through a thread-local, size-classed free-list
  instead of returning each one to the system allocator: a loop that allocates a
  `shared` object per iteration and drops the previous pays the allocator once to
  warm a size class, then reuses the same storage with an unlocked free-list
  pop/push. A refcount micro-benchmark drops from ~96 ms to ~22 ms with no change
  in peak memory. Correctness is unchanged — over-large objects and full classes
  fall straight through to the system allocator, and a cross-thread free is
  recycled safely on the freeing thread.
- **`new shared` allocation now inlines.** With out-of-memory aborting (see
  **Breaking**), the allocation no longer calls into the exception runtime, so it
  folds into the caller as a self-contained leaf with no per-allocation
  out-of-line call and no post-allocation exception poll. On its own this drops a
  refcount micro-benchmark from 84 ms to 66 ms (before the free-list cache above).
- **Monomorphic classes carry no RTTI header.** A class whose runtime type tag is
  never read — no base, no subclass, no trait, never an `is` / trait-dispatch
  receiver — drops its leading `__type_id` word, so a `{ tag, value }` leaf
  becomes `{ value }`. The arena fast path now bump-aligns to each object's own
  alignment instead of a blanket 16 bytes, so the halved leaf packs at its
  natural stride — roughly halving that tier's memory traffic. Stdlib class
  layouts are unaffected (frozen for cross-crate agreement).
- **A `Shared<T>` drop skips the weak-count bookkeeping when the whole program
  creates no `Weak<T>`.** With no `downgrade` anywhere the weak count is always 1,
  so the last strong drop frees the block directly instead of paying an atomic
  weak decrement plus an acquire fence.
- **Borrow read-through constructor arguments are stack-resident.** A `new C(tmp)`
  argument the constructor only reads (storing no reference) is a frame-local
  temporary; it now lands on the stack — where SROA dissolves it to registers —
  instead of the arena. `arena_micro` drops from ~80 ms to ~0 ms at `-O3`, the
  allocations eliding entirely, matching C++ / Rust.

### Fixed
- **Refcounted programs miscompiled at `-O2`.** `axle_shared_alloc` returns a
  pointer 16 bytes into its allocation (past the refcount header), yet carried
  allocator attributes (`allocsize` / `allockind`) that assert the returned
  pointer *is* the allocation base. LLVM's `-O2` allocator passes then treated the
  block as an eliminable object, dropped the constructor's initialising stores as
  unobserved, and read uninitialised memory — a miscompile of essentially every
  refcounted program at `-O ≥ 2` (`-O0` / `-O1` were unaffected). The
  allocator-model attributes are removed; `malloc` / `huge_alloc`, which do return
  the block base, keep them.
- **Corrected the `memory()` attribute encoding** so a read-only function is no
  longer told it may ignore globals. The four attribute locations were packed into
  three, silently emitting "does not read globals" on read-only natives — a latent
  `-O2` / `-O3` reordering miscompile the instant a mutable global or reachable
  module state exists. Not reachable in current sources; fixed pre-emptively.

## [0.6.7] - 2026-07-21 — Async I/O past the C10K cliff, `spawn` of async functions and an opt-in incremental build cache

A performance-and-correctness release. The async I/O runtime is rebuilt around a
real readiness reactor and made thread-per-core-ready, the arena fast-path drops
its per-frame FFI calls, and a cluster of ownership / teardown bugs that could
double-free or leak are fixed. Sources correct on 0.6.6 stay correct, except one
unsound SIMD shuffle that is now rejected (see **Breaking**).

### Breaking
- `v.shuffle(indices)` now rejects any index outside the vector's own lanes
  `[0, lanes)` (**E0716**). An index in `[lanes, 2·lanes)` — e.g. `4` on an
  `i32x4` — previously compiled but selected an undefined second operand,
  silently poisoning that result lane. Rewrite masks to reference only
  `[0, lanes)`.
- A postfix `!` on an expression (`n!`) is now a reserved parse error — the
  signposted surface for capturing a fallible expression's outcome, which has no
  lowering yet.

### Changed
- **Async I/O scales past the C10K cliff.** The event loop is now a real
  readiness reactor (epoll on Linux, kqueue on BSD / macOS, event-ports on
  illumos, IOCP on Windows) instead of an O(n) `poll(2)` scan every tick. An
  HTTP server that collapsed at concurrency 1000 now sustains it — roughly a 13×
  throughput jump on the benchmark.
- **Async is now thread-per-core-ready.** The task table and reactor are
  thread-local, so each spawned thread drives its own event loop. Async handles
  (`Task<T>` / `Future<T>`) belong to the thread that created them; passing one
  to another thread is caught at the boundary (**E0729**).
- **Arena frames pay no FFI call per invocation.** The entry-block snapshot and
  the scope-exit rewind are now emitted inline (a bump-pointer compare plus a
  bare store on the common path), so the win lands at `-O0`, not only under the
  optimiser.
- **`spawn asyncFn()` is allowed.** Starting an async function on a new thread
  composes the thread and coroutine worlds into a `Task<T>` (the previous
  spawn-of-async rejection is lifted).

### Fixed
- **A handle moved into an async function was double-freed.** The coroutine and
  the caller both closed it; an HTTP server crashed after its first request. The
  caller no longer closes a handle it moved into an async callee.
- **Owned locals live across a suspension point are now freed** instead of
  leaked.
- **A thrown exception object now has exactly one owner** — the throw path no
  longer double-frees or leaks it.
- Corrected teardown on several paths: enum drop, exception-object free, and
  stdlib-handle release, plus accurate LLVM attributes on `string_concat_n`.
- A cluster of ownership fixes across collections, handles, and enums, a
  trait-field initialisation gate, and id-refresh regressions in the optimiser.
- Soundness fixes in the optimiser: the escape-reassignment guard, the
  loop-bounds-hoist id refresh, and the positive-range division stamp.
- **`--emit=bitcode` now writes a valid bitcode stream.** `llvm-dis`,
  `clang -flto`, and the LTO plugin rejected the old output as "Invalid bitcode
  signature" — a stray terminator byte left it non-word-aligned. The file is now
  exactly the stream, so external tooling can read it and feed it to link-time
  optimisation.
- A cross-crate `use dep::missing;` reporting "no such item" collided with the
  unrelated **E0027** (static member reached with `.` instead of `::`) — both
  diagnoses shared the same code. The cross-crate case now reports **E0036**;
  E0027 stays the stable code for the static-access diagnostic.
- Stdlib metadata serialization is canonicalised, keeping the embedded blob
  reproducible.

### Added
- Stdlib: a JSON validator written in Axle, `Float` / `Char` boxing, and
  `with_or_default` accessors.
- Tooling: an opt-in incremental build cache, an MCP stdlib-freshness check, and
  LSP hover for `await all`.

## [0.6.6] - 2026-07-19 — `await all` and array spread and concatenation

An additive release: two language capabilities land on top of 0.6.5's hardened
floor. Sources correct on 0.6.5 stay correct.

### Added
- `await all` / `Async::all` — await a list of futures concurrently and collect
  their results into an array. The join is a real suspending state machine, and
  a `Future<T[]>` is now a storable, first-class value. Misuse is caught at
  compile time (**E0738** operand is not a `Future<T>[]`, **E0739** wrong arity).
- Array spread (`[...a, ...b]`) and concatenation (`a + b`, `a.concat(b)`),
  building a fresh dynamic array. Owning elements (`Shared<T>` / owned objects)
  are refcounted through the copy — no leak, no double-free. Misuse is rejected
  at compile time: **E0735** (spread outside an array literal), **E0736** (a
  non-array operand), **E0737** (a resource-owning element that must be wrapped
  in `Shared<…>`).

## [0.6.5] - 2026-07-19 — Stricter constructors and class initialisation, plus parser, async and miscompile fixes

A correctness-and-hardening release: a wide pass over the optimiser and the
memory-management machinery. Sources correct on 0.6.4 stay correct; a cluster
that silently miscompiled, leaked, or crashed now doesn't, and several
constructs that were unsound-but-accepted are now rejected with a diagnostic
(see **Breaking**).

### Breaking
- A constructor that can reach a normal exit with a non-nullable heap field
  (`Shared<T>`, owned object, array, string) still unassigned is now rejected
  (**E0740**). It previously compiled to a zero-initialised (null) field whose
  teardown dereferenced a null header — a crash. Assign the field on every path
  (including every `if` / `do-while` branch that can `break` or `continue`), or
  declare it `T | null`.
- Brace-initialising a class — `Point { x: 1 }` — is now rejected (**E0741**);
  it produced an object with no runtime type tag (breaking `is` / trait
  dispatch) and null non-nullable fields. Construct classes with `new Point(...)`;
  brace-init stays for plain `struct`s.
- A dependency crate's `pub` top-level global is no longer resolvable across
  crates: `use dep::G` reports a clear **E0035** instead of a misleading "no such
  item" (E0027).
- `throw`ing a non-exception pointer-like value (e.g. a `Shared<i32>`) is now
  rejected (**E0001**) instead of stamping a bogus exception tag.

### Changed
- A flat 3-or-more-part string interpolation compiles to a single variadic
  concatenation — O(N) instead of the previous O(N²) prefix recopy.
- Faithful math and string-reader natives now carry accurate LLVM `memory` /
  `nofree` attributes, unlocking more hoisting and dead-code elimination around
  them.

### Fixed
- **A failed turbofish speculation no longer corrupts the token stream.** `a >> b`
  / `a >= b` after an identifier could be silently re-parsed with the wrong
  precedence (e.g. `(a > b)`) — a different program with no diagnostic. The
  split is now undone on rollback.
- **Deeply-nested source returns a parse error instead of overflowing the
  stack** (a crash on `axle build` and in the editor).
- **Async / coroutine memory.** An awaited owned string, and a
  resolved-but-cancelled coroutine's owned result, are now freed on frame
  teardown / cancel — the async server's per-request reply-body leak (RSS
  growing with load) is closed on the affected paths. A panicking offload job no
  longer unwinds its worker thread out of the pool, and an async `catch` keeps
  its caught-exception binding on the coroutine frame.
- **Miscompiles.** A mixed-width ternary no longer builds an invalid phi;
  exception class-ids are assigned in a stable order so a cross-module `catch`
  matches the right type; LICM / CSE no longer hoist a trapping load, merge
  across a store, or miss a `&local` taken in an enclosing scope; a
  constructor-inlining pass no longer skips unrelated constructors; the array
  fill / copy / move idioms are gated on a proven buffer length (no
  out-of-bounds bulk op); and no `!align` metadata is attached to a tagged
  nullable value load.
- **Diagnostics.** Three gates corrected (E0511, the E0510 loop-condition case,
  an E0001 error-cascade), and a nullable-`Future<string>` cancel leak plus a
  div-guard / `fpext` edge closed.

## [0.6.4] - 2026-07-17 — Fixes for a dropped divide-by-zero guard and a stack-promoted loop object

A hardening and correctness release — not additive. It closes a cluster of
miscompiles that all had the same shape: an optimisation firing on a fact that
was *almost* sufficient. Sources that were correct on 0.6.3 stay correct;
several that silently miscompiled now don't.

### Fixed
- The divide-by-zero guard was wrongly dropped when range analysis proved both
  operands `>= 0` (`>= 0` does not imply `!= 0`; `udiv x, 0` is still poison).
- A non-escaping loop-local object was stack-promoted into a reused entry-block
  slot and aliased across iterations, so an accumulator could read a stale `0`.
- Owned-string ownership was decided from how a call was *written* rather than
  what the callee *is*, so `Console::print(s)` and native async shims leaked;
  peak memory on the affected paths drops from linear growth to flat.
- A loop the analysis cannot classify no longer grants the termination proof, so
  LLVM stops deleting provably-hanging recursion and whole loops at `-O3`.
- The native-handle-vs-heap decision now keys on the ABI, fixing a double-free of
  a shipped stdlib handle class (`Process`).
- A constructor's memset-skip optimisation no longer skips a field's
  initialisation when a conditional early return precedes it.
- The CLI refuses to run against a stale embedded stdlib, which could compile a
  grown `throws` list as if it were still empty and drop a checked exception.

## [0.6.3] - 2026-07-16 — Loops folded into `memset` and `memcpy`, wider bounds-check coverage and a worker pool for blocking work

Additive performance release; 0.6.2 sources compile and run identically, faster.

### Changed
- Loops fold into bulk memory ops where provable: fill → `memset`,
  copy → `memcpy`, in-place affine shift → `memmove` (including multi-statement
  bodies via loop fission).
- A bounds check already covered by a wider dominating check on the same array
  is dropped.
- `borrows` / `consumes` per-parameter refcount convention elides net-zero
  increment/decrement pairs.
- Blocking work (file, DNS, HTTP) runs on a bounded worker pool with
  notification wakeup.

### Fixed
- `ArrayList<class>` elements no longer alias a single slot (silent corruption).

## [0.6.2] - 2026-07-15 — `s.length` as a property, non-atomic `Shared` counts and loops on par with C++ and Rust

### Breaking
- A string's length is now the property `s.length` (UTF-8 codepoint count), not
  the method `s.length()` — matching `arr.length`. `File.length()` and
  `StringBuilder.length()` stay methods. Migrate `s.length()` → `s.length`.

### Changed
- Index-heavy loops now match and slightly beat equivalent C++ and Rust: a
  loop-carried range analysis proves an index in-bounds and drops both the bounds
  check and the `T | null` box, compiling `get(i) ?? d` to a bare indexed load.
- `Shared<T>` reference counting goes non-atomic when sema proves the class never
  crosses a thread, and stays atomic exactly when an instance can reach another
  thread (`spawn` / FFI). Decided per class.

### Fixed
- `noundef` / `nonnull` were stamped on functions that may throw, whose unwind
  edge returns `undef`; at `-O2`+ the optimiser used that to delete the caller's
  `catch` and segfault. Now gated off `may_throw` (`-O0` was unaffected).

## [0.6.1] - 2026-07-15 — A faster optimiser on standard-library-heavy programs, and inlined runtime free paths

Additive and behaviour-preserving; the compiler is faster and more honest about
what it guarantees.

### Changed
- Stdlib-heavy compiles are ~22% faster in the optimiser: dead pre-monomorphised
  stdlib/runtime bodies are pruned before the expensive passes run.
- Runtime free-leaves (`Shared<T>` and owned-string drops) inline into the user
  module at `-O`≥1, so allocation and string-concat loops emit zero calls to
  them (`-O0` and cross-compiles keep the plain call).

### Documented
- `Shared<T>`'s atomic refcount protects the *counter*, not the payload;
  concurrent cross-thread field mutation is a data race — guard payloads with
  `synchronized`.
- "No borrow checker" is reframed as **ownership checking without lifetime
  annotations**: Axle checks ownership flow-sensitively (E0501–E0513); what it
  lacks is Rust-style lifetime syntax.
- The async event loop is single-threaded cooperative (no work-stealing / M:N).

## [0.6.0] - 2026-07-14 — Bounds-check elision from range analysis, vectorised reductions and LLVM 21

A performance and toolchain release. Additive: 0.5.2 sources compile and run
identically, just into faster, smaller binaries.

### Added
- **Bounds-check elision from a value-range analysis.** `arr.length` is exposed
  on static *and* dynamic arrays; a per-iteration bounds check in `for (i of
  0..n)` and counted `while` loops is hoisted once out of the loop, or elided
  entirely when the index is proven in range. `ArrayList<T>.get/set` skip the
  redundant backing check.
- Auto-vectorised integer reductions (`acc = acc + s[i]`), C-style `for`
  memset/memcpy idiom recognition, and tail-recursion elimination on
  expression-bodied functions.

### Changed
- **The codegen backend moved from LLVM 18 to LLVM 21.1.8** — the same LLVM rustc
  ships. The compiler now links only the x86-64 + aarch64 backends it emits, and
  on `windows-msvc` links the static CRT to match the LLVM release.
- Smaller binaries via `--as-needed`, `--exclude-libs,ALL`, `-z noexecstack`,
  `/OPT:REF,ICF` on Windows, and a non-PIE final link (`--pie` restores the
  position-independent build).

## [0.5.2] - 2026-07-13 — `ArrayList.sort()` written in Axle, and `getUnchecked`

Additive; 0.5.1 sources are unchanged.

### Added
- **`ArrayList<T>.sort()`, written entirely in Axle, beats Rust
  `slice::sort_unstable` and C++ `std::sort`** on 2M random `i64` (53.8 ms vs
  59.4 ms vs 149 ms, `-O3 -march=native`, byte-identical output). It picks its
  algorithm at monomorphisation by element type via `match type T`: an in-place
  LSD radix sort for integer / `bool` / `char` / `f32` / `f64`, and a comparison
  introsort over `compare(a, b)` for `string` / class.
- `sort(dir : Sort)` with `enum Sort { Up, Down }`, `sortDescending()`, and
  `reserve(capacity)` (pre-sizes the backing buffer, like `Vec::with_capacity`).
- `getUnchecked` / `setUnchecked` (E0708) — bounds-guard-skipping array
  read/write, confined to `unsafe` (the counterpart of Rust `get_unchecked`).
- `sortKey(x) : i64` — an order-preserving radix key builtin.
- `|`-alternation in `match type` patterns (`i8 | i16 | i32 => …`), and `match
  type` in statement position.

### Fixed
- Method overloading on a generic stdlib class (every overload but the first was
  being dropped).

## [0.5.1] - 2026-07-13 — Minor fixes

A pure performance release: 0.5.0 sources run unchanged, the compiler hands LLVM
more of the facts it proved — path-aware struct-field and SIMD-lane TBAA,
return-position `noalias` on fresh allocations, sound
`readonly`/`writeonly`/`nocapture` parameter attributes, cold-arm branch weights,
and `fastcc` on internal functions. Added `--target-cpu` / `--target-features`.

## [0.5.0] - 2026-07-12 — First-class functions, closures and their capture rules

The function-value milestone. Additive.

### Added
- First-class functions: non-capturing lambdas, function values, fn-typed
  fields, and indirect calls, carried through a uniform fat-pointer ABI.
- Closures: by-value scalar capture, and `Shared<T>` capture by co-ownership
  balanced by escape analysis and drop insertion.
- Diagnostics E0700–E0734 gating the capture / spawn / await rules.

## [0.4.4] - 2026-07-10 — Value-range analysis and wider auto-vectorisation

Performance; language unchanged, 0.4.3 sources carry fewer runtime checks.

### Added
- **A value-range (integer interval) analysis.** Sema tracks the range each
  integer expression can hold — narrowed by loop guards, preserved across
  provably-fitting narrowing casts, confined to two's-complement width. From it:
  bounds checks proven in-bounds are elided, the signed div/mod UB guard is
  dropped on a provably-positive divisor, signed `/2ⁿ` and `%2ⁿ`
  strength-reduce to shifts, and `x ?? const` lowers to a branchless select.
- Wider auto-vectorisation: lane count chosen from the target's real
  capabilities, main-loop interleaving, multiply-add → FMA contraction.

## [0.4.3] - 2026-07-09 — Stack-resident owned object graphs

Performance; language unchanged, 0.4.2 sources allocate less.

### Changed
- A non-escaping owned object graph and its owned children are now stack-resident
  (they were being placed in the arena, the wrong tier). `arena_micro` drops from
  ~73 ms to 7.8 ms across `-O0`–`-O3` — the hot loop becomes pure arithmetic with
  zero allocations.

### Fixed
- A latent double-free at teardown of a mixed-tier owned graph whose container's
  constructor was inlined at the `let` site.

## [0.4.2] - 2026-07-09 — A real `-O0` pipeline and a nested-arena use-after-free fix

Performance; the default `-O0` build stops sacrificing speed, and the arena
matures into a real composable tier. Two opt-in floating-point annotations added.

### Changed
- `-O0` now runs a real canonicalisation pipeline (always-inline, mem2reg, SROA,
  simplifycfg, mergefunc + ICF) and applies the codegen attribute/metadata
  campaign, so a default build honours `alwaysinline` and small non-recursive
  functions actually inline.

### Fixed
- **A silent use-after-free in nested arena use.** An arena-using callee used to
  free-all on exit, reclaiming arena objects its caller still held. Each frame
  now snapshots and rewinds to exactly the bump position it inherited, so one
  arena function can call another.

## [0.4.1] - 2026-07-08 — Overwritten owned heap slots are freed

Closes a whole class of memory leaks; language unchanged.

### Fixed
- **Overwriting an owned heap slot now frees the value it displaces.** Every
  `self.buf = grow()` / `s = malloc(...)` reallocation used to leak its old
  buffer. The reclaim is done end to end — field reassignment, local
  reassignment (including in tail position), and field-alias promotion (the
  pattern stdlib `HashMap` uses to grow: RSS 382 MB → 1.9 MB). On any doubt the
  compiler declines the reclaim (a bounded, safe leak) rather than emit a wrong
  free, so double-free / use-after-free stays impossible by construction.

## [0.4.0] - 2026-07-07 — `self` replaces `this`, explicit method receivers and the end of `extends` and `implements`

A surface-language refonte plus a capability jump: structs and enums become full
method carriers that can implement traits, and a heterogeneous `dyn Trait[]`
becomes expressible.

### Breaking
- **`this` → `self`.** The receiver keyword is now `self`.
- **Explicit method receiver with a mutability modifier** — `fn f(self)` (borrow,
  read-only), `fn f(mut self)`, `fn f(own self)`. Writing a field through a plain
  `self`, or calling a `mut`/`own` method on it, is rejected with **E0283**.
  Constructors and destructors carry an implicitly mutable receiver.
- **`extends` / `implements` removed.** A class, struct, enum, or exception
  declares its supertypes in one unified `: A, B, …` clause.

### Changed
- `exception` is now a first-class HIR variant rooted at `Throwable` (no longer
  desugared to a `class extends Exception`), with its own catch-matching circuit.

## [0.3.2] - 2026-07-05 — Minor fixes

Soundness consolidation; no surface break. A large batch of double-free /
use-after-free fixes in ownership analysis (container-owned field aliases,
stack-dtor realias, per-iteration arena escape), destructors that chain
derived-before-base, three const-eval miscompiles closed, and
`axle run <target> -- args...` now forwards argv and inherits stdio.

## [0.3.1] - 2026-07-04 — Minor fixes

Consolidation; no surface break. Introduces the **L0 kernel layer**
(`axle_sema_kernel`, `axle_codegen_kernel`) that all codegen IR plumbing now
routes through, plus a batch of memory-safety fixes (arena-promotion UAF through
enum / array-repeat / cast, owned-string teardown on the await-unwind edge, the
`Shared` tail-result co-ownership double-free, E0501 move-into-slot).

## [0.3.0] - 2026-07-01 — Real traits and monomorphised generics

A full type-system rework.

### Breaking
- **`interface` is dropped in favour of real `trait`s.** The `abstract` construct
  is removed.

### Added
- **Monomorphised generics** backed by an instantiation cache, including
  user-side monomorphisation of generic stdlib classes (no more per-`(K,V)`
  collection factories) and generic free functions.
- Structural trait conformance, `<T: A + B>` bounds (E0601), trait default
  bodies, per-trait `@derive`, a compile-time `match type <T>` switch, and
  turbofish `f<T>()`.
- Enum payloads can own a heap object, freed exactly once at scope exit.

## [0.2.x] - 2026-05-16 → 2026-06-29 — The standard library, concurrency, SIMD and workspaces

The language grew from a working core into a batteries-included system. Rather
than list 22 point releases, the landmarks:

### Added
- **The standard library, written in Axle** over a thin `#[axle_native]` FFI
  layer (v0.2.0, completed through v0.2.10): `collections` (`ArrayList`,
  `HashMap`, `HashSet`), `io`, `text`, `numeric`, `time`, `concurrent`, `net`
  (sockets + HTTP client), `system`.
- **Concurrency** (v0.2.15): OS threads (`spawn` → `Task<T>`) and `async`/`await`
  on cooperative coroutines (`Future<T>`), sharing one handle space.
- **SIMD** (v0.2.5): explicit vector types and builtins lowering to real vector
  instructions.
- **Multi-crate workspaces, full enums, and abstract classes** (v0.2.16); a
  Cargo-shaped project + dependency system (v0.2.11).
- **A new error model and interface dispatch** (v0.2.17); message-carrying
  exceptions (v0.2.8); nullable values with `>>>` (v0.2.21).
- **Editor tooling** (v0.2.22): a project-aware LSP, a faithful source formatter,
  and the VS Code extension.

### Changed
- HashDoS-resistant maps, `unsafe`-gated raw-pointer memory safety, O(1) strings,
  and a broad `-O0` / scalar-transform optimisation pass.

## [0.1.x] - 2026-04-27 → 2026-05-10 — The first compiler, language server and optimisation passes

First packaged release and the initial capability build-out.

### Added
- The `axle` compiler driver and `axle-lsp` language server, distributed as a
  `.deb` (Linux x86-64, GPG-signed) and an `.msi` (Windows x86-64).
- Language features landed across the series: pattern-matching extensions
  (v0.1.25), end-to-end nullable types + RTTI + composite `spawn` (v0.1.36),
  loop-unroll auto-hints (v0.1.47), and a monotonic-flag → `break` transform
  (v0.1.56).
- Memory / performance: a HIR-level optimisation pass — inlining, const-fold,
  for-of phi, load caching, noalias (v0.1.28); a huge-page-aware allocator
  (v0.1.48–v0.1.52); stack-alloca for small byte-replicable arrays (v0.1.54).

### Fixed
- A segfault on return from `main` (v0.1.8); a per-block cache-rotation
  correctness bug (v0.1.30).

_(The bulk of the 0.1.x patch releases were Debian/apt packaging and CI
iteration and are not itemised here.)_
