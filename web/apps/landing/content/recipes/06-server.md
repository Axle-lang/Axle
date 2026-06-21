---
file: server.axle
title: 'A socket server. No framework.'
note: >-
  ServerSocket is in the stdlib — bind, accept, done. defer closes every handle the moment its scope ends.
---

```axle
use std::net::ServerSocket;
use std::net::Socket;

fn main() : i32 ! IOException {
    let srv : ServerSocket = new ServerSocket(8080);
    srv.bind();
    defer srv.close();
    let peer : Socket = srv.accept();
    defer peer.close();
    return 0;
}
```
