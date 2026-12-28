# Rust toolchain and conventions

Use stable **Rust 1.101.0** and **Edition 2024**. The project pins the [24 December 2026 release](https://blog.rust-lang.org/2026/12/24/Rust-1.101.0/) for reproducible review. Treat the minimum supported Rust version (MSRV), the edition and the exact release compiler as separate decisions.

## Build contract

Keep the following excerpts aligned with [rust-toolchain.toml](../../rust-toolchain.toml) and [Cargo.toml](../../Cargo.toml).

```toml
# rust-toolchain.toml
[toolchain]
channel = "1.101.0"
profile = "minimal"
components = ["rustfmt", "clippy"]
```

```toml
# Cargo.toml excerpt
[package]
name = "win-prompt"
edition = "2024"
rust-version = "1.101"
publish = false

[lints.rust]
unsafe_op_in_unsafe_fn = "deny"
unused_must_use = "deny"
let_underscore_drop_guard = "deny"

[lints.clippy]
undocumented_unsafe_blocks = "deny"

[profile.release]
lto = "thin"
trim-paths = "object"
```

Start with `x86_64-pc-windows-msvc`, the MSVC build tools and Windows SDK. Keep pointer sizes native, including window user data and callback arguments. Validate `aarch64-pc-windows-msvc` on real hardware before advertising native ARM64 support. Record the SDK, compiler and C toolchain versions alongside release measurements. Avoid `target-cpu=native` for distribution.

## Use recent stable features where they remove work

| Feature | Use in WinPrompt | Boundary |
| --- | --- | --- |
| [Slice `split_once`](https://doc.rust-lang.org/std/primitive.slice.html#method.split_once) (1.101) and `trim_suffix` (1.100) | Split a borrowed pipe or rollout buffer at LF and strip one optional CR. | Copy only a frame spanning buffers. Enforce the byte cap before growing a scratch buffer. |
| [`std::mem::DropGuard`](https://doc.rust-lang.org/std/mem/struct.DropGuard.html) (1.100) | Undo partial initialization if a later graphics, hook or process step fails. Name the guard and dismiss it when a long-lived owner takes over. | Prefer `OwnedHandle` and ordinary destructors for permanent ownership. Never run cleanup twice. |
| [`ChildExt::main_thread_handle`](https://doc.rust-lang.org/std/os/windows/process/trait.ChildExt.html) (1.100) | Resume an owned suspended CLI after assignment to its private job, with a borrowed thread handle. | Keep `Child` alive during the call. A failed assignment or resume must terminate and reap that child. |
| [`File::try_lock`](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock) (1.89) | Acquire the single-instance lock before opening SQLite. | Open for read and write without truncation. Distinguish contention from access errors. |
| [Edition 2024 let chains](https://doc.rust-lang.org/edition-guide/rust-2024/let-chains.html) (1.88) | Validate optional evidence and current generation in one short guard. | Use explicit matches when missing, expired and unsupported require different outcomes. |
| [Cargo `trim-paths`](https://doc.rust-lang.org/cargo/reference/profiles.html#trim-paths) (1.101) | Limit developer paths embedded in release objects. | Inspect the actual PE and PDB. Keep symbol files and `*.trim-paths.json` outside public bundles. |

For a complete frame already in the current read buffer, both results borrow from the original allocation.

```rust
fn next_frame(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (line, rest) = bytes.split_once(|&byte| byte == b'\n')?;
    Some((line.trim_suffix(b"\r"), rest))
}
```

A missing LF means read more, subject to the source-specific limits in [verification](07-verification.md). This helper frames bytes only. The caller validates encoding, envelope and fields. Borrowed Serde fields may live until the next buffer refill. Convert only validated observations to owned data before crossing a thread boundary.

### Windows-specific choices

[`CommandExt::inherit_handles`](https://doc.rust-lang.org/std/os/windows/process/trait.CommandExt.html#tymethod.inherit_handles) was stabilized in 1.101. Setting it to `false` indiscriminately can break the redirected handles required by stdio. Keep unrelated handles non-inheritable and test a child with explicit pipes. The suspended-launch path has a short interval before job assignment when abnormal parent death can leave a suspended process. If containment must hold even at that instruction boundary, use a Windows creation-time [job and handle list](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute) in `platform/process.rs`. Keep unstable `spawn_with_attributes` out of the release path.

Keep `domain`, `app`, `codex`, `usage` and `storage` under `#![forbid(unsafe_code)]`. Localize unsafe operations to reviewed platform and rendering wrappers. Every unsafe block documents ownership, pointer validity, lifetime, thread affinity and how failure is signaled. Keep all raw HWND and COM calls behind those wrappers, including the native wait used by the runtime. Never mark thread-bound state `Send` to satisfy a channel.

Use [explicit unsafe blocks](https://doc.rust-lang.org/edition-guide/rust-2024/unsafe-op-in-unsafe-fn.html) even in unsafe callbacks. Keep the release unwind strategy compatible with catching panics before an FFI return. On an unexpected panic, return an appropriate Win32 failure value and initiate controlled teardown. Never resume partially mutated state. Configure a child's environment on its command. Avoid process-wide environment mutation after threads start.

## Delivery boundary

Start with a per-user, unpackaged build. Embed an `asInvoker` manifest, per-monitor DPI awareness and version information. Bundle the catalog and resources. Keep the Codex installation independent. Verify the executable's dynamic library dependencies on a clean Windows 11 VM before declaring the distribution self-contained.

Offer optional startup via a single application-owned value in the [current user's Run key](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys). Use the quoted absolute executable path and validate the command length. Respect system policy and changes made outside WinPrompt. Never rewrite a disabled registration on every launch. On removal clean up only a matching registration owned by this installation.

Apply upgrades with the old process stopped. Keep settings and cache outside the install directory. Test upgrade and rollback against older and newer schemas using [the storage rules](06-storage.md). Catalog updates ship with the binary and can reprice retained facts. No updater daemon is part of the design.

## Upgrade and optimization policy

- Commit `Cargo.lock` for the executable. Run pinned builds with `--locked`. Keep a second CI lane on current stable so incompatibilities appear before the next pin update.
- On a stable release, review the [release notes](https://doc.rust-lang.org/releases.html), bump the pin in an isolated change and rerun the compatibility, idle, size and throughput suite. Raise `rust-version` when code or dependencies actually require it. Check the claimed minimum independently if it differs from the pin.
- Review dependency upgrades separately. Inspect `cargo tree -e features`, duplicate versions, licenses and transitive native toolchains. Enable only needed bindings. Keep preview SDK, beta and nightly experiments outside the release build.
- Compare ThinLTO against the default release linker settings before settling the profile. Test [`#[optimize(speed)]` or `#[optimize(size)]`](https://blog.rust-lang.org/2026/12/24/Rust-1.101.0/) on a measured hot parser or cold error path only. The attributes are hints. Require a reproducible benefit on the same fixtures, with unchanged accounting and recovery behavior. Do not introduce a custom allocator or SIMD code to compensate for avoidable buffer copies.

---

[Architecture overview](README.md) · [Verification plan](07-verification.md)
