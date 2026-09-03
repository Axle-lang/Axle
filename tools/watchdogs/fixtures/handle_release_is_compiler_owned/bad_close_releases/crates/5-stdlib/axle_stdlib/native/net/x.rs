#[axle_native]
fn __axle_stdlib_net_Wire_close(handle: i64, _err: *mut AxleException) {
    handles::with::<WireHandle, ()>(handle, |w| w.shutdown());
    handles::release::<WireHandle>(handle);
}

#[axle_native]
fn __axle_stdlib_net_Wire___release(handle: i64) {
    handles::release::<WireHandle>(handle);
}
