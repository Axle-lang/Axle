fn main() {
    cc::Build::new()
        .file("csrc/setjmp_shim.c")
        .compile("axle_setjmp_shim");
    println!("cargo:rerun-if-changed=csrc/setjmp_shim.c");
}
