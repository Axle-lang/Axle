---
label: Fetch a URL
file: fetch.axle
notes:
  C: >-
    A third-party library, four setopt/getinfo calls, manual cleanup — for one GET.
  'C++': >-
    The standard library ships no HTTP — you reach for a third-party client.
  Rust: >-
    Add the reqwest crate; the language ships no HTTP of its own.
  Go: >-
    Go ships net/http — closest in spirit. Axle folds the error into the signature.
  Java: >-
    Builder, client, request, body handler — four objects to read one response.
---

```axle
use std::net::HttpClient;

fn fetch(url : string) : string ! IOException {
    return HttpClient::get(url).body();
}
```

```c
long fetch(const char *url) {
    CURL *c = curl_easy_init();
    if (!c) return -1;
    curl_easy_setopt(c, CURLOPT_URL, url);
    curl_easy_perform(c);
    long code = 0;
    curl_easy_getinfo(c, CURLINFO_RESPONSE_CODE, &code);
    curl_easy_cleanup(c);
    return code;
}
```

```cpp
std::string fetch(const std::string& url) {
    httplib::Client c(url);     // third-party header
    auto res = c.Get("/");
    return res ? res->body : "";
}
```

```rust
fn fetch(url: &str) -> reqwest::Result<String> {
    reqwest::blocking::get(url)?.text()
}
```

```go
func fetch(url string) (string, error) {
    res, err := http.Get(url)
    if err != nil {
        return "", err
    }
    defer res.Body.Close()
    b, err := io.ReadAll(res.Body)
    return string(b), err
}
```

```java
String fetch(String url) throws Exception {
    var client = HttpClient.newHttpClient();
    var req = HttpRequest.newBuilder(URI.create(url)).build();
    return client.send(req, BodyHandlers.ofString()).body();
}
```
