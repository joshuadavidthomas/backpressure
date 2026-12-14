use std::ffi::c_void;
use std::process::ExitCode;

use backpressure::cli::Cli;
use clap::Parser;

fn main() -> ExitCode {
    use_mimalloc_for_tree_sitter();
    Cli::parse().run()
}

/// Parse with mimalloc instead of the system allocator. Tree-sitter allocates throughout a parse,
/// and with a parser on every core the macOS allocator's contention more than doubled parse time.
fn use_mimalloc_for_tree_sitter() {
    let allocator = tree_sitter::Allocator {
        malloc: ts_malloc,
        calloc: ts_calloc,
        realloc: ts_realloc,
        free: libmimalloc_sys::mi_free,
    };
    // SAFETY: the four functions come from one allocator, return libc-aligned memory, never
    // return null for a non-zero size, and are installed before any other tree-sitter call, on
    // the main thread, before workers start.
    unsafe { tree_sitter::set_allocator(Some(allocator)) };
}

/// Abort when out of memory, as tree-sitter's own allocator does, instead of returning null.
fn or_abort(ptr: *mut c_void, size: usize) -> *mut c_void {
    if ptr.is_null() && size != 0 {
        std::process::abort();
    }
    ptr
}

unsafe extern "C" fn ts_malloc(size: usize) -> *mut c_void {
    // SAFETY: `mi_malloc` accepts any size.
    or_abort(unsafe { libmimalloc_sys::mi_malloc(size) }, size)
}

unsafe extern "C" fn ts_calloc(count: usize, size: usize) -> *mut c_void {
    // SAFETY: `mi_calloc` accepts any count and size, returning null on overflow.
    or_abort(
        unsafe { libmimalloc_sys::mi_calloc(count, size) },
        count.saturating_mul(size),
    )
}

unsafe extern "C" fn ts_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: tree-sitter only passes null or a pointer from these same functions.
    or_abort(unsafe { libmimalloc_sys::mi_realloc(ptr, size) }, size)
}
