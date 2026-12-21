//! Issue — resume_stream end_time calculation is exact across multiple pause/resume cycles
//!
//! `resume_stream` extends `end_time` by exactly `now - last_pause_time`
//! (the wall-clock seconds the stream was paused). The concern is that
//! rounding or truncation errors accumulate over repeated pause/resume
//! cycles, causing the recipient to receive less than the promised total.
//!
//! This module confirms:
//!   1. Single pause/resume: `end_time` shifts by exactly the paused duration.
//!   2. The adjusted `end_time` is not off by one in either direction.
//!   3. Multiple pause/resume cycles on the same stream preserve exactness:
//!      the cumulative shift equals the sum of all individual pause durations.
//!   4. The recipient can claim the full promised deposit after all cycles.

#[cfg(test)]
use super::*;
#[cfg(test)]
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::{Client as TokenClient, StellarAssetClient},
    Address, Env, String,
};

// ── helpers ───────────────────────────────────────────────────────────────────

#[cfg(test)]
struct TestEnv {
    env: Env,
    contract_id: Address,
    token_id: Address,
    admin: Address,
    sender: Address,
    recipient: Address,
}

#[cfg(test)]
fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.ledger().set_timestamp(0);

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token_id = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    let admin = Address::generate(&env);
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    StellarAssetClient::new(&env, &token_id).mint(&sender, &10_000_000);

    let c = SoroStreamContractClient::new(&env, &contract_id);
    c.initialize(&admin, &String::from_str(&env, "1.0.0"));
    c.add_token_to_whitelist(&admin, &token_id);
    c.set_min_duration(&admin, &0u64);

    TestEnv { env, contract_id, token_id, admin, sender, recipient }
}

#[cfg(test)]
fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract_id)
}

#[cfg(test)]
fn params(nonce: u64) -> CreateStreamParams {
    CreateStreamParams {
        cliff_seconds: 0,
        nonce,
        renew_count: None,
        recurrence: None,
        lock_until: 0,
        allow_recipient_termination: false,
        non_transferable: false,
        holdback_amount: 0,
        withdrawal_steps: None,
        min_withdrawal_amount: None,
        sponsor: None,
        requires_recipient_approval: false,
        priority: None,
        tags: None,
        metadata_uri: None,
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

/// Single pause/resume: end_time shifts by exactly the paused duration.
///
/// Stream: 1_000 tokens over 1_000 s → flow_rate = 1 token/s.
///   t=0    created  → end_time = 1_000
///   t=200  pause
///   t=350  resume   → paused_duration = 150 s → end_time must be exactly 1_150
#[test]
#[cfg(test)]
fn test_single_pause_resume_end_time_exact() {
    let t = setup();
    let c = client(&t);

    t.env.ledger().set_timestamp(0);
    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(0),
    );

    let initial_end = c.get_stream(&stream_id).end_time;
    assert_eq!(initial_end, 1_000);

    // Pause at t=200.
    t.env.ledger().set_timestamp(200);
    c.pause_stream(&stream_id, &t.sender, &None);

    // Resume at t=350 → paused for 150 s.
    t.env.ledger().set_timestamp(350);
    c.resume_stream(&stream_id, &t.sender);

    let stream = c.get_stream(&stream_id);
    assert_eq!(
        stream.end_time, 1_150,
        "end_time must shift by exactly the 150-second paused duration"
    );
    assert_eq!(
        stream.end_time, initial_end + 150,
        "end_time must be initial_end + paused_duration with no rounding"
    );
    // Sanity: status is Active again.
    assert_eq!(stream.status, StreamStatus::Active);
}

/// end_time is not off by one — verify the boundary at the precise second.
///
/// Pause for exactly 1 second: end_time must increase by exactly 1.
#[test]
#[cfg(test)]
fn test_pause_resume_one_second_not_off_by_one() {
    let t = setup();
    let c = client(&t);

    t.env.ledger().set_timestamp(0);
    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &10_000, &10_000, &false, // flow_rate = 1 token/s
        &params(1),
    );

    let initial_end = c.get_stream(&stream_id).end_time;

    // Pause at t=500, resume at t=501 → paused for exactly 1 second.
    t.env.ledger().set_timestamp(500);
    c.pause_stream(&stream_id, &t.sender, &None);

    t.env.ledger().set_timestamp(501);
    c.resume_stream(&stream_id, &t.sender);

    let stream = c.get_stream(&stream_id);
    assert_eq!(
        stream.end_time,
        initial_end + 1,
        "a 1-second pause must extend end_time by exactly 1, not 0 or 2"
    );
}

/// Three pause/resume cycles on the same stream: the cumulative shift to
/// end_time equals the sum of all three individual pause durations exactly.
///
/// Stream: 1_000 tokens over 1_000 s → flow_rate = 1 token/s.
///
/// Cycle 1:  pause at t=100, resume at t=200  → shift = 100 s
/// Cycle 2:  pause at t=300, resume at t=450  → shift =  150 s
/// Cycle 3:  pause at t=500, resume at t=600  → shift = 100 s
/// Total shift = 350 s → final end_time must be exactly 1_350.
#[test]
#[cfg(test)]
fn test_three_pause_resume_cycles_cumulative_exact() {
    let t = setup();
    let c = client(&t);

    t.env.ledger().set_timestamp(0);
    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(2),
    );

    assert_eq!(c.get_stream(&stream_id).end_time, 1_000);

    // ── Cycle 1: pause 100 s ─────────────────────────────────────────────────
    t.env.ledger().set_timestamp(100);
    c.pause_stream(&stream_id, &t.sender, &None);

    t.env.ledger().set_timestamp(200);
    c.resume_stream(&stream_id, &t.sender);

    assert_eq!(
        c.get_stream(&stream_id).end_time, 1_100,
        "after cycle 1 (pause 100 s) end_time must be 1_100"
    );

    // ── Cycle 2: pause 150 s ─────────────────────────────────────────────────
    t.env.ledger().set_timestamp(300);
    c.pause_stream(&stream_id, &t.sender, &None);

    t.env.ledger().set_timestamp(450);
    c.resume_stream(&stream_id, &t.sender);

    assert_eq!(
        c.get_stream(&stream_id).end_time, 1_250,
        "after cycle 2 (pause 150 s) end_time must be 1_250"
    );

    // ── Cycle 3: pause 100 s ─────────────────────────────────────────────────
    t.env.ledger().set_timestamp(500);
    c.pause_stream(&stream_id, &t.sender, &None);

    t.env.ledger().set_timestamp(600);
    c.resume_stream(&stream_id, &t.sender);

    let stream = c.get_stream(&stream_id);
    assert_eq!(
        stream.end_time, 1_350,
        "after three cycles (100+150+100=350 s total) end_time must be exactly 1_350"
    );
    assert_eq!(stream.status, StreamStatus::Active);
}

/// After multiple pause/resume cycles the recipient can still withdraw the
/// full promised deposit, confirming the adjusted end_time preserves the
/// total payment obligation exactly.
///
/// Stream: 1_000 tokens over 1_000 s.
/// Two pause cycles totalling 500 s → final end_time = 1_500.
/// Recipient withdraws at t=1_500 and must receive all 1_000 tokens.
#[test]
#[cfg(test)]
fn test_full_deposit_claimable_after_multiple_pause_resume_cycles() {
    let t = setup();
    let c = client(&t);

    t.env.ledger().set_timestamp(0);
    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(3),
    );

    // Cycle 1: pause 300 s (t=100..t=400).
    t.env.ledger().set_timestamp(100);
    c.pause_stream(&stream_id, &t.sender, &None);
    t.env.ledger().set_timestamp(400);
    c.resume_stream(&stream_id, &t.sender);

    // Cycle 2: pause 200 s (t=600..t=800).
    t.env.ledger().set_timestamp(600);
    c.pause_stream(&stream_id, &t.sender, &None);
    t.env.ledger().set_timestamp(800);
    c.resume_stream(&stream_id, &t.sender);

    // Total paused: 300 + 200 = 500 s → final end_time = 1_000 + 500 = 1_500.
    let stream = c.get_stream(&stream_id);
    assert_eq!(stream.end_time, 1_500,
        "end_time must be 1_500 after 500 s of total paused time");

    // Advance to end_time and withdraw.
    t.env.ledger().set_timestamp(1_500);
    let claimable = c.get_claimable(&stream_id);
    assert_eq!(
        claimable, 1_000,
        "full deposit must be claimable at adjusted end_time"
    );

    c.withdraw(&stream_id, &t.recipient);
    let balance = TokenClient::new(&t.env, &t.token_id).balance(&t.recipient);
    assert_eq!(
        balance, 1_000,
        "recipient must receive the full promised 1_000 tokens after all pause/resume cycles"
    );
}

/// Five pause/resume cycles with varying durations — verify every intermediate
/// end_time and the final total are individually exact (no truncation drift).
///
/// Each cycle uses a different pause duration to surface any rounding artifact:
///   pause1 = 1 s, pause2 = 7 s, pause3 = 13 s, pause4 = 99 s, pause5 = 1 s
///   total = 121 s → end_time must be 1_000 + 121 = 1_121.
#[test]
#[cfg(test)]
fn test_five_cycles_varying_durations_no_accumulation_error() {
    let t = setup();
    let c = client(&t);

    t.env.ledger().set_timestamp(0);
    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(4),
    );

    struct Cycle { pause_at: u64, resume_at: u64 }
    let cycles: &[Cycle] = &[
        Cycle { pause_at: 10,  resume_at: 11  }, // 1 s
        Cycle { pause_at: 50,  resume_at: 57  }, // 7 s
        Cycle { pause_at: 100, resume_at: 113 }, // 13 s
        Cycle { pause_at: 200, resume_at: 299 }, // 99 s
        Cycle { pause_at: 400, resume_at: 401 }, // 1 s
    ];
    let expected_shifts: &[u64] = &[1, 7, 13, 99, 1];
    let expected_end_times: &[u64] = &[1_001, 1_008, 1_021, 1_120, 1_121];

    for (i, (cycle, (shift, expected_end))) in cycles.iter()
        .zip(expected_shifts.iter().zip(expected_end_times.iter()))
        .enumerate()
    {
        t.env.ledger().set_timestamp(cycle.pause_at);
        c.pause_stream(&stream_id, &t.sender, &None);

        t.env.ledger().set_timestamp(cycle.resume_at);
        c.resume_stream(&stream_id, &t.sender);

        let actual_end = c.get_stream(&stream_id).end_time;
        assert_eq!(
            actual_end, *expected_end,
            "cycle {}: paused {}s → end_time must be {} (got {})",
            i + 1, shift, expected_end, actual_end
        );
    }

    // Final check: total shift = 121 s.
    assert_eq!(
        c.get_stream(&stream_id).end_time, 1_121,
        "final end_time must be exactly 1_121 after 121 s of total paused time"
    );
}

