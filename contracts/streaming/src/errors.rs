use soroban_sdk::contracterror;

/// Typed errors returned by a small subset of streaming contract entry points.
///
/// # Panic vs. `StreamingError` split
///
/// Only three entry points return a `Result<_, StreamingError>` and are therefore
/// catchable via `try_`-style client calls:
///
/// | Entry point   | Returned variant        |
/// |---------------|-------------------------|
/// | `get_stream`  | `StreamNotFound`        |
/// | `get_proposal`| `ProposalNotFound`      |
/// | `bump_ttl`    | `StreamNotFound`        |
///
/// Every other entry point — `create_stream`, `sponsor_stream`, `claim`,
/// `cancel`, `renew`, `propose_stream`, `approve_proposal`,
/// `discard_proposal`, and `reject_proposal` — signals failure by panicking
/// (via `assert!` or `panic!`) rather than returning a `StreamingError`.
/// Those panics are **not catchable** through a `try_`-style invocation;
/// callers must guard preconditions before calling them.
///
/// This split is intentional: query and maintenance paths need a typed error
/// so off-chain tooling can distinguish "not found" from an unexpected host
/// error, while state-mutating paths treat precondition violations as
/// programming errors that must be prevented by the caller.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum StreamingError {
    StreamNotFound = 1,
    ProposalNotFound = 2,
}
