use std::process::ExitCode;

/// Also serves what is written in C, such as the JavaScript engine, in place of `malloc`.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    tenkacloud_host::command::main()
}
