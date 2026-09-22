---
file: server.axle
title: 'A socket server. No framework.'
note: >-
  One peer's error ends that peer, not the loop. defer releases the listener whichever way the function leaves.
---

```axle
use std::net::{ServerSocket, Socket};

/** Read one request and answer it. Any socket error ends this peer only. */
fn serve(peer : Socket) : void {
    try {
        let req = peer.getInputStream().readString(1024);
        let out = peer.getOutputStream();
        out.writeString("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nhi\n");
        out.flush();
    } catch e : IOException {
        Console::println("peer dropped: " + e.message);
    }
    try {
        peer.close();
    } catch e : IOException {
        // Already gone: nothing left to release, nothing to report.
    }
}

fn main() : i32 {
    try {
        let srv = new ServerSocket(8080);
        srv.bind();
        defer srv.close();
        Console::println("listening on " + srv.getLocalPort());
        for (i of 0..3) {
            serve(srv.accept());
        }
    } catch e : IOException {
        Console::println("cannot listen: " + e.message);
        return 1;
    }
    return 0;
}
```
