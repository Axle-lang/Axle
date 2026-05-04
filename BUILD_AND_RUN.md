# Build and Run Hello World

## Prerequisites
Ensure LLVM 18 is installed and `llc` is in PATH, or set:
```bash
export LLVM_SYS_181_PREFIX=/path/to/llvm-18
```

## Build the program
```bash
cargo run -p axle_cli -- build samples/hello.axle
```

This generates:
- `a.ll` - LLVM IR
- `a.out` - wrapper script for lli

## Execute
```bash
lli a.ll
```

## Output
```
Hello, World!
The answer is 42
```

## One-liner
```bash
cargo run -p axle_cli -- build samples/hello.axle && lli a.ll
```

---

## Alternative: Check only (no build)
```bash
cargo run -p axle_cli -- check samples/hello.axle
```
