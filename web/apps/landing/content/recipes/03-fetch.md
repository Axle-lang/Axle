---
file: fetch.axle
title: 'Fetch the web. No dependencies.'
note: >-
  HttpClient ships in the standard library — no third-party crate, no curl bindings, no glue.
---

```axle
use std::net::HttpClient;

fn main() : i32 ! IOException {
    let body : string = HttpClient::get("https://example.com");
    Console::println(body);
    return 0;
}
```
