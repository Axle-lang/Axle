/*
 * axle_setjmp / axle_longjmp — thin C shims around the libc
 * setjmp/longjmp primitives so we don't depend on their compiler-
 * intrinsic semantics leaking into Rust.
 *
 * The Axle runtime stores jmp_buf-sized byte buffers in a thread-
 * local stack. These shims treat `env` as opaque storage: the
 * caller allocates JMP_BUF_SIZE bytes (queried via
 * axle_jmp_buf_size) and passes a pointer to them. The actual
 * layout is the libc jmp_buf of the host platform.
 */

#include <setjmp.h>
#include <stddef.h>
#include <stdint.h>

/* Cross-platform: on MSVC jmp_buf is a typedef array, elsewhere
 * it's commonly a typedef struct — either way, taking its size
 * tells the caller how many bytes to allocate.
 */

size_t axle_jmp_buf_size(void) {
    return sizeof(jmp_buf);
}

int axle_setjmp(void *env) {
    return setjmp(*(jmp_buf *)env);
}

void axle_longjmp(void *env, int val) {
    longjmp(*(jmp_buf *)env, val);
}
