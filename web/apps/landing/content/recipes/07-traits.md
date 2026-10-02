---
file: reader.axle
title: 'One contract. Many bodies.'
note: >-
  A trait is the contract; a dyn-typed receiver dispatches to the concrete class at runtime off its type header. Different bodies, one call site — no vtable to wire by hand.
---

```axle
trait Reader {
    fn read(self) : i32;
}

class Mem : Reader {
    v : i32,
    constructor(v : i32) {
        self.v = v;
    }
    fn read(self) : i32 {
        return self.v;
    }
}

class Const : Reader {
    constructor() {}
    fn read(self) : i32 {
        return 12;
    }
}

// Dispatched at runtime, off r's own type header.
fn pull(r : dyn Reader) : i32 {
    return r.read();
}

fn main() : i32 {
    let n : i32 = pull(new Mem(30)) + pull(new Const());
    Console::println(n);                        // 42
    return 0;
}
```
