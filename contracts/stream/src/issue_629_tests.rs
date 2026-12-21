//! Tests for issue #629 — `get_pending_fee_update` must return `None` after
//! `execute_fee_change` runs, as a distinct assertion from the fee value
//! having taken effect.
//!
//! Acceptance criteria:
//!   • Before any proposal, `get_pending_fee_update` returns `None`.
//!   • After `propose_fee_change`, `get_pending_fee_update` returns
//!     `Some((new_fee_bps, unlock_time))`.
//!   • After the timelock elapses and `execute_fee_change` runs successfully,
//!     `get_pending_fee_update` transitions back to `None`.
//!   • `execute_fee_change` is rejected with `StreamLocked` while the
//!     48-hour timelock is still running.
//!   • The new `fee_bps` value reported by `get_protocol_fee_info` reflects
//!     the executed change.

#![cfg(test)]

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, Env,
};

struct TestEnv {
    env: Env,
    contract_id: Address,
    admin: Address,
}

fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let contract_id = env.register(SoroStreamContract, ());
    let admin = Address::generate(&env);

    SoroStreamContractClient::new(&env, &contract_id)
        .initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));

    TestEnv { env, contract_id, admin }
}

fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract_id)
}

/// 48 hours expressed in seconds — mirrors `FEE_UPDATE_TIMELOCK_SECONDS` in lib.rs.
const TIMELOCK: u64 = 48 * 60 * 60;

// ─── Tests ──────────────────────────────────────────────────────────────────

/// Before any proposal has been made the query must return `None`.
#[test]
fn test_629_no_pending_fee_update_at_start() {
    let t = setup();
    let c = client(&t);

    assert!(
        c.get_pending_fee_update().is_none(),
        "no proposal yet — get_pending_fee_update must be None"
    );
}

/// After `propose_fee_change` the pending update is visible.
#[test]
fn test_629_pending_fee_update_visible_after_proposal() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(1_000);

    c.propose_fee_change(&t.admin, &50u32);

    let pending = c.get_pending_fee_update();
    assert!(
        pending.is_some(),
        "proposal must be visible via get_pending_fee_update"
    );
    let (new_bps, unlock_time) = pending.unwrap();
    assert_eq!(new_bps, 50, "pending fee_bps must equal the proposed value");
    assert_eq!(
        unlock_time,
        1_000 + TIMELOCK,
        "unlock_time must be proposal_time + 48 hours"
    );
}

/// `execute_fee_change` must be rejected before the timelock expires.
#[test]
fn test_629_execute_before_timelock_rejected() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(1_000);

    c.propose_fee_change(&t.admin, &50u32);

    // Advance time but stay inside the 48-hour window.
    t.env.ledger().set_timestamp(1_000 + TIMELOCK - 1);

    let err = c
        .try_execute_fee_change()
        .expect_err("execute_fee_change must fail before timelock lapses");

    use crate::errors::StreamError;
    assert_eq!(
        err.unwrap(),
        StreamError::StreamLocked,
        "error must be StreamLocked while timelock is running"
    );

    // Pending update must still be present — no mutation occurred.
    assert!(
        c.get_pending_fee_update().is_some(),
        "pending update must still exist after a rejected execute"
    );
}

/// Core: after `execute_fee_change`, `get_pending_fee_update` returns `None`.
#[test]
fn test_629_pending_fee_update_clears_after_execute() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(1_000);

    c.propose_fee_change(&t.admin, &75u32);

    // Advance past the 48-hour timelock.
    t.env.ledger().set_timestamp(1_000 + TIMELOCK + 1);

    c.execute_fee_change();

    // This is the key assertion the issue requires: the pending slot must be None.
    assert!(
        c.get_pending_fee_update().is_none(),
        "get_pending_fee_update must be None immediately after execute_fee_change"
    );
}

/// The new fee value must actually take effect once executed.
#[test]
fn test_629_fee_bps_takes_effect_after_execute() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(1_000);

    let new_bps: u32 = 100; // 1 %
    c.propose_fee_change(&t.admin, &new_bps);
    t.env.ledger().set_timestamp(1_000 + TIMELOCK + 1);
    c.execute_fee_change();

    let (applied_bps, _) = c.get_protocol_fee_info();
    assert_eq!(
        applied_bps, new_bps,
        "protocol fee must equal the executed proposal"
    );
}

/// Re-proposing after execution creates a fresh pending entry (not a stale one).
#[test]
fn test_629_re_proposal_after_execute_creates_fresh_entry() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(1_000);

    // First cycle.
    c.propose_fee_change(&t.admin, &50u32);
    t.env.ledger().set_timestamp(1_000 + TIMELOCK + 1);
    c.execute_fee_change();
    assert!(c.get_pending_fee_update().is_none());

    // Second proposal.
    let second_ts: u64 = 1_000 + TIMELOCK + 500;
    t.env.ledger().set_timestamp(second_ts);
    c.propose_fee_change(&t.admin, &200u32);

    let pending = c.get_pending_fee_update();
    assert!(
        pending.is_some(),
        "a second proposal must create a new pending entry"
    );
    let (bps, unlock) = pending.unwrap();
    assert_eq!(bps, 200, "second proposal fee_bps must be 200");
    assert_eq!(
        unlock,
        second_ts + TIMELOCK,
        "second proposal unlock_time must be anchored to its own proposal timestamp"
    );
}
