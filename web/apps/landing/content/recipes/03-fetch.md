---
file: fetch.axle
title: 'The network can fail. The compiler knows.'
note: >-
  HttpClient ships in the standard library. get declares ! IOException, so the failing branch is not optional — the program does not compile until it exists.
---

```axle
use std::net::HttpClient;
use std::text::json::jsonValidate;

fn main() : i32 {
    let http = new HttpClient();
    try {
        let body = http.get("https://api.github.com/repos/axle-lang/axle").body();
        if (!jsonValidate(body)) {
            Console::println("not JSON");
            return 1;
        }
        Console::println("ok, " + body.length + " bytes");
    } catch e : IOException {
        // `get` declares `! IOException`, so this branch is not optional:
        // the compiler refuses the program until the failure is handled.
        Console::println("fetch failed: " + e.message);
        return 1;
    }
    return 0;
}
```
