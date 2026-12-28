# Rust style

Use the [pinned toolchain](../rust-toolchain.toml) with Edition 2024 and the [module boundaries](architecture/01-codebase.md). Keep code, identifiers, interface text and Git history in English.

- Use four spaces, a 100-column budget and stable rustfmt. Group related statements together. Separate logical steps with one blank line. Keep guards with their input, docs with their item and setup, action and assertions distinct in tests.
- Group standard, external and local imports separately. Use `name.rs` with children in `name/`. Introduce modules for a real caller. Keep the executable entry point small.
- Follow Rust naming conventions. Prefer focused functions, guard clauses, explicit units and the narrowest visibility. Keep state decisions independent of I/O and system clocks. Avoid clones on hot paths without a reason.
- Distinguish zero, partial, missing and failed data. Use checked arithmetic and recoverable errors on fallible runtime paths. Keep raw account data, paths, history and login URLs out of diagnostics.
- Keep unsafe code in [native wrappers](architecture/08-rust.md). For each block document ownership, lifetime, thread and pointer invariants with `// SAFETY:`. Do not unwind across native callbacks.
- Keep unit tests near the decisions they exercise. Use disposable fixtures for process tests. Explain why a regression test matters and what unique behavior it covers. Justify lint exceptions at the narrowest scope.

Follow [change-based verification](CHECKS.md) and [PR delivery](COMMITS.md).
