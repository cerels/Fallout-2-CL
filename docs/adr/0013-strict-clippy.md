# Strict Clippy and rustfmt, enforced in CI

Status: accepted

The launcher is meant to stay readable for someone who doesn't know Rust well (ADR 0005). Review
alone doesn't keep it that way: small habits slowly pile up, like nested `if let`s that could be
one condition, `as` casts that can silently truncate, 200-line functions, and ad-hoc `eprintln!`s.
Before this ADR nothing checked any of that, and `cargo clippy` reported about 40 default and
about 170 pedantic warnings.

Decision: lint and format strictly, and make CI fail on any violation.

- `Cargo.toml`'s `[lints]` table turns on `clippy::all` and `clippy::pedantic`, plus a few
  restriction lints: no `dbg!`/`todo!`/`unimplemented!`, no `println!`/`eprintln!` outside
  `backend::log` (the one sanctioned stderr channel), and no `#[allow]`.
- CI runs `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check`.
- CI uses the latest stable toolchain on purpose; the version is not pinned. New Rust releases
  add lints, and when CI goes red because of one, the fix is to adapt the code, not to pin an
  older toolchain or silence the lint.
- `rustfmt.toml` pins `max_width = 120` and `use_small_heuristics = "Max"`. That's the style the
  code was already written in, so adopting it reformatted the least.

When a lint really is wrong for a piece of code, silence it right there with
`#[expect(clippy::lint_name, reason = "why the code is clearer as-is")]`. Never silence one for
the whole crate. `#[expect]` (not `#[allow]`) fails the build once the exception stops being
needed, so stale exceptions can't build up. The current exceptions are a few deliberate
float/int casts in GUI and schema code, and two plain state structs that are mostly bools.

Fixing a lint should make the code clearer, not just quieter. For example: splitting a long
function into named steps, using `let ... else` instead of a `match` that only returns early,
using `try_from` or a checked helper instead of a bare `as`, or using an enum instead of a ±1
integer.
