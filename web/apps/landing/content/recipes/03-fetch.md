---
file: fetch.axle
title: 'The network can fail. The compiler knows.'
note: >-
  HttpClient ships in the standard library. get declares ! IOException, so the failing branch is not optional — the program does not compile until it exists.
---

```axle
use std::net::HttpClient;
use std::text::json::jsonValidate;

fn main() : i32 ! ParseException {
    let http = new HttpClient();
    try {
        let url = "https://api.github.com/repos/axle-lang/axle";
        let body = http.get(url).body();
        if (!jsonValidate(body)) {
            println("not JSON");
            return 1;
        }
        println("ok, " + body.length + " bytes");
    } catch e : IOException {
        // `get` declares `! IOException`. Not optional.
        println("fetch failed: " + e.message);
        return 1;
    }
    return 0;
}
```
