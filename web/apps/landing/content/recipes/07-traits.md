---
file: reader.axle
title: 'One contract. Many bodies.'
note: >-
  A trait is the contract; a dyn-typed receiver dispatches to the concrete class at runtime off its type header. Different bodies, one call site — no vtable to wire by hand.
---

```axle
trait Reader {
    fn read() : i32;
}

class Mem : Reader {
    v : i32,
    constructor(v : i32) {
        this.v = v;
    }
    fn read() : i32 {
        return this.v;
    }
}

class Const : Reader {
    constructor() {}
    fn read() : i32 {
        return 12;
    }
}

fn pull(r : dyn Reader) : i32 {   // dispatched at runtime from r's type
    return r.read();
}

fn main() : i32 {
    Console::println(pull(new Mem(30)) + pull(new Const()));   // 42
    return 0;
}
```
