//! Settings for the mimalloc allocator both programs use.

/// Use in a program that has mimalloc as its global allocator.
///
/// On macOS mimalloc commits each new arena whole, and macOS counts that
/// against the app's memory even before it is used (about 7 MB more in the
/// idle desktop app). Committing on use instead loads big files just as
/// fast. Linux (overcommit) and Windows (already on use) are left alone.
///
/// The choice is made when the first arena is made, at the first Rust
/// allocation, which happens before `main`: so this sets it in a load-time
/// initializer, before the Rust runtime starts.
#[macro_export]
macro_rules! mimalloc_commit_lazily {
    () => {
        #[cfg(target_os = "macos")]
        #[used]
        #[unsafe(link_section = "__DATA,__mod_init_func")]
        static MIMALLOC_COMMIT_LAZILY: extern "C" fn() = {
            unsafe extern "C" {
                fn mi_option_set(option: i32, value: ::std::ffi::c_long);
            }
            extern "C" fn commit_lazily() {
                /// `mi_option_arena_eager_commit` (the same number in mimalloc 2 and 3).
                const ARENA_EAGER_COMMIT: i32 = 4;
                // SAFETY: setting a mimalloc option needs nothing set up first.
                unsafe { mi_option_set(ARENA_EAGER_COMMIT, 0) }
            }
            commit_lazily
        };
    };
}
