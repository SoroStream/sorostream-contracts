//! # Governance contract — `create_proposal` cost-scaling benchmark (#1067)
//!
//! Follows the stream crate's `cost_bench.rs` pattern: run one contract call,
//! read `env.cost_estimate().resources()` right after it, print a resource
//! table, and assert against the Soroban mainnet per-transaction limits.
//!
//! On top of that, it measures `create_proposal` after 1, 10, 100 and 500
//! earlier proposals and asserts the contract's cost does **not** grow with
//! the count. Proposals are stored one persistent entry per id and the
//! counter is a single instance value, so creating proposal N+1 must:
//!
//! * read and write exactly the same ledger entries and bytes as creating
//!   proposal 2 (a proposal index kept in a growing `Vec` or map would grow
//!   the bytes; a scan over ids would grow the entry count);
//! * stay within the mainnet limits even after 500 proposals.
//!
//! CPU and memory are printed but not compared across N: the native test
//! host's own CPU and memory figures grow with the total number of ledger
//! entries and calls in the test `Env` (roughly 1.3k instructions and 1 KB
//! per earlier proposal here), even though the contract touches a fixed
//! three entries. Ledger I/O has no such host noise, and it is exactly what
//! an O(N) proposal index would change.
//!
//! ## How to run
//! ```text
//! cargo test -p sorostream-governance cost_bench -- --nocapture
//! ```

extern crate std;

use std::println;

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env, Vec,
};

// ── Soroban mainnet per-transaction limits (same values as stream/cost_bench) ─
const CPU_INSN_LIMIT: i64 = 100_000_000;
const MEM_BYTES_LIMIT: i64 = 40 * 1024 * 1024;
const MAX_READ_ENTRIES: u32 = 40;
const MAX_WRITE_ENTRIES: u32 = 25;
const MAX_READ_BYTES: u32 = 200_000;
const MAX_WRITE_BYTES: u32 = 66_560;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sample {
    instructions: i64,
    mem_bytes: i64,
    read_entries: u32,
    write_entries: u32,
    read_bytes: u32,
    write_bytes: u32,
}

struct Bench {
    env: Env,
    gov: Address,
    proposer: Address,
}

fn setup() -> Bench {
    let env = Env::default();
    env.mock_all_auths();
    let gov = env.register(GovernanceContract, ());
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    let proposer = Address::generate(&env);
    StellarAssetClient::new(&env, &token).mint(&proposer, &1_000);
    GovernanceContractClient::new(&env, &gov).initialize(
        &Address::generate(&env),
        &Address::generate(&env),
        &token,
        &100u64,
        &10u64,
        &0u64,
        &0u64,
    );
    env.ledger().set_timestamp(1_000);
    Bench { env, gov, proposer }
}

fn create(b: &Bench, target: &Address) -> u64 {
    GovernanceContractClient::new(&b.env, &b.gov).create_proposal(
        &b.proposer,
        target,
        &Symbol::new(&b.env, "set_fee"),
        &Vec::new(&b.env),
    )
}

fn sample(env: &Env) -> Sample {
    let r = env.cost_estimate().resources();
    Sample {
        instructions: r.instructions,
        mem_bytes: r.mem_bytes,
        read_entries: r.read_entries,
        write_entries: r.write_entries,
        read_bytes: r.read_bytes,
        write_bytes: r.write_bytes,
    }
}

fn print_sample(label: &str, s: &Sample) {
    println!(
        "\n[cost_bench: {label}]\n\
         instructions      : {:>12} / {CPU_INSN_LIMIT:>12}\n\
         mem_bytes         : {:>12} / {MEM_BYTES_LIMIT:>12}\n\
         read_entries      : {:>12} / {MAX_READ_ENTRIES:>12}\n\
         write_entries     : {:>12} / {MAX_WRITE_ENTRIES:>12}\n\
         read_bytes        : {:>12} / {MAX_READ_BYTES:>12}\n\
         write_bytes       : {:>12} / {MAX_WRITE_BYTES:>12}",
        s.instructions, s.mem_bytes, s.read_entries, s.write_entries, s.read_bytes, s.write_bytes,
    );
}

/// Creates `existing` proposals with an unlimited budget, then measures the
/// next `create_proposal` under the default (realistic) budget.
fn measure_after(existing: u64) -> Sample {
    let b = setup();
    let target = Address::generate(&b.env);

    // Setup calls share one Env, whose budget is cumulative rather than reset
    // per transaction; lift it for setup and restore it for the measured call.
    b.env.cost_estimate().budget().reset_unlimited();
    for _ in 0..existing {
        create(&b, &target);
    }
    b.env.cost_estimate().budget().reset_default();

    let id = create(&b, &target);
    assert_eq!(id, existing, "proposal ids are sequential");

    let s = sample(&b.env);
    print_sample(&std::format!("create_proposal after {existing} proposals"), &s);
    s
}

fn assert_within_limits(s: &Sample, label: &str) {
    // 10 % CPU/memory safety threshold: native Rust under-counts vs WASM.
    assert!(s.instructions < CPU_INSN_LIMIT / 10, "{label}: CPU {} over 10 % of limit", s.instructions);
    assert!(s.mem_bytes < MEM_BYTES_LIMIT / 10, "{label}: memory {} over 10 % of limit", s.mem_bytes);
    assert!(s.read_entries <= MAX_READ_ENTRIES, "{label}: read_entries {}", s.read_entries);
    assert!(s.write_entries <= MAX_WRITE_ENTRIES, "{label}: write_entries {}", s.write_entries);
    assert!(s.read_bytes <= MAX_READ_BYTES, "{label}: read_bytes {}", s.read_bytes);
    assert!(s.write_bytes <= MAX_WRITE_BYTES, "{label}: write_bytes {}", s.write_bytes);
}

fn assert_same_io(base: &Sample, later: &Sample, n: u64) {
    assert_eq!(
        (later.read_entries, later.write_entries, later.read_bytes, later.write_bytes),
        (base.read_entries, base.write_entries, base.read_bytes, base.write_bytes),
        "create_proposal ledger I/O grew with proposal count (N = {n})"
    );
}

#[test]
fn bench_create_proposal_first() {
    let s = measure_after(0);
    assert_within_limits(&s, "create_proposal (first)");
}

/// Ledger I/O of `create_proposal` is identical after 1, 10, 100 and 500
/// earlier proposals: the same 3 entries and the same byte counts.
#[test]
fn bench_create_proposal_ledger_io_is_flat_in_proposal_count() {
    // Baseline is the second proposal: the very first call also creates the
    // proposal counter, so it reads a few bytes less.
    let base = measure_after(1);
    for n in [10u64, 100, 500] {
        let later = measure_after(n);
        assert_within_limits(&later, "create_proposal");
        assert_same_io(&base, &later, n);
    }
}
