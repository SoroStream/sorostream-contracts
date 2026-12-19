//! Resource cost comparison for `roles::has_any_role`.
//!
//! Run with:
//! ```text
//! cargo test --package sorostream-stream -- role_cost_bench -- --nocapture
//! ```

use std::println;

use super::*;
use soroban_sdk::{testutils::Address as _, Address, Env};

#[contract]
struct RoleCheckBench;

#[contractimpl]
impl RoleCheckBench {
    pub fn has_any_role(env: Env, caller: Address, admin: Address) -> bool {
        super::roles::has_any_role(&env, &caller, &admin)
    }

    pub fn single_role(env: Env, caller: Address) -> bool {
        super::roles::get_fee_manager(&env).as_ref() == Some(&caller)
    }

    pub fn require_fee_manager(env: Env, caller: Address, admin: Address) -> bool {
        super::roles::require_fee_manager_or_admin(&env, &caller, &admin).is_ok()
    }

    pub fn require_emergency_pause(env: Env, caller: Address, admin: Address) -> bool {
        super::roles::require_emergency_pause_or_admin(&env, &caller, &admin).is_ok()
    }

    pub fn require_token_admin(env: Env, caller: Address, admin: Address) -> bool {
        super::roles::require_token_admin_or_admin(&env, &caller, &admin).is_ok()
    }

    pub fn require_analytics(env: Env, caller: Address, admin: Address) -> bool {
        super::roles::require_analytics_or_admin(&env, &caller, &admin).is_ok()
    }
}

#[derive(Clone, Copy)]
struct Cost {
    read_entries: u32,
    read_bytes: u32,
    instructions: i64,
    mem_bytes: i64,
}

fn measure_role_check(single_role: bool) -> Cost {
    let env = Env::default();
    let contract_id = env.register(RoleCheckBench, ());
    let client = RoleCheckBenchClient::new(&env, &contract_id);
    let caller = Address::generate(&env);
    let admin = Address::generate(&env);

    // Store populated, non-matching roles so the all-role check reads every
    // role slot. The top-level invocation below reports its resources alone.
    env.as_contract(&contract_id, || {
        super::roles::set_fee_manager(&env, &Address::generate(&env));
        super::roles::set_emergency_pause_role(&env, &Address::generate(&env));
        super::roles::set_token_admin(&env, &Address::generate(&env));
        super::roles::set_analytics_role(&env, &Address::generate(&env));
    });

    let result = if single_role {
        client.single_role(&caller)
    } else {
        client.has_any_role(&caller, &admin)
    };
    assert!(!result);
    let resources = env.cost_estimate().resources();

    Cost {
        read_entries: resources.read_entries,
        read_bytes: resources.read_bytes,
        instructions: resources.instructions,
        mem_bytes: resources.mem_bytes,
    }
}

/// Compares the full role scan with a hypothetical single fee-manager lookup.
#[test]
fn bench_has_any_role_vs_single_role_check() {
    let all_roles = measure_role_check(false);
    let single_role = measure_role_check(true);

    println!(
        "\n[role_cost_bench: has_any_role vs single-role check]\n\
         measurement                 read_entries  read_bytes  instructions  mem_bytes\n\
         has_any_role                {:>12}  {:>10}  {:>12}  {:>9}\n\
         hypothetical single-role   {:>12}  {:>10}  {:>12}  {:>9}\n\
         potential savings           {:>12}  {:>10}  {:>12}  {:>9}",
        all_roles.read_entries,
        all_roles.read_bytes,
        all_roles.instructions,
        all_roles.mem_bytes,
        single_role.read_entries,
        single_role.read_bytes,
        single_role.instructions,
        single_role.mem_bytes,
        all_roles
            .read_entries
            .saturating_sub(single_role.read_entries),
        all_roles.read_bytes.saturating_sub(single_role.read_bytes),
        all_roles
            .instructions
            .saturating_sub(single_role.instructions),
        all_roles.mem_bytes.saturating_sub(single_role.mem_bytes),
    );
}

/// Issue #1083: worst-case role-check cost when one address holds every
/// defined role simultaneously (super-admin plus all four stored role slots:
/// fee manager, emergency pause, token admin, analytics) — the maximum
/// representable number of distinct roles for a single address.
///
/// Each `require_*_or_admin` helper and `has_any_role` is measured for that
/// all-roles holder, and `has_any_role` is also measured for the scan
/// extreme that bounds it: a holder of only the last-checked role
/// (analytics, full scan with a hit). Together with the non-holder full
/// scan above, these establish the upper bound on role-check cost rather
/// than only the common single-or-no-role cases.
#[test]
fn bench_role_checks_when_address_holds_every_role() {
    // One fresh environment per measurement so `cost_estimate` reports only
    // the measured invocation. `assign` populates the stored role slots;
    // the measured call is selected by `check`.
    fn measure(
        assign: fn(&Env, &Address),
        check: fn(&RoleCheckBenchClient, &Address, &Address) -> bool,
    ) -> Cost {
        let env = Env::default();
        let contract_id = env.register(RoleCheckBench, ());
        let client = RoleCheckBenchClient::new(&env, &contract_id);
        let holder = Address::generate(&env);
        // Distinct from `holder`: passing the holder as `admin` would
        // short-circuit every helper before any storage read.
        let admin = Address::generate(&env);
        env.as_contract(&contract_id, || assign(&env, &holder));
        assert!(check(&client, &holder, &admin));
        let resources = env.cost_estimate().resources();
        Cost {
            read_entries: resources.read_entries,
            read_bytes: resources.read_bytes,
            instructions: resources.instructions,
            mem_bytes: resources.mem_bytes,
        }
    }

    fn assign_every_role(env: &Env, holder: &Address) {
        super::roles::set_fee_manager(env, holder);
        super::roles::set_emergency_pause_role(env, holder);
        super::roles::set_token_admin(env, holder);
        super::roles::set_analytics_role(env, holder);
    }

    let rows: [(&str, Cost); 6] = [
        (
            "has_any_role (all roles)",
            measure(assign_every_role, |c, h, a| c.has_any_role(h, a)),
        ),
        (
            "require_fee_manager_or_admin (all roles)",
            measure(assign_every_role, |c, h, a| c.require_fee_manager(h, a)),
        ),
        (
            "require_emergency_pause_or_admin (all roles)",
            measure(assign_every_role, |c, h, a| {
                c.require_emergency_pause(h, a)
            }),
        ),
        (
            "require_token_admin_or_admin (all roles)",
            measure(assign_every_role, |c, h, a| c.require_token_admin(h, a)),
        ),
        (
            "require_analytics_or_admin (all roles)",
            measure(assign_every_role, |c, h, a| c.require_analytics(h, a)),
        ),
        (
            "has_any_role (analytics only, last checked)",
            measure(
                |env, holder| super::roles::set_analytics_role(env, holder),
                |c, h, a| c.has_any_role(h, a),
            ),
        ),
    ];

    println!(
        "\n[role_cost_bench: address holding every role]\n\
         measurement                                      read_entries  read_bytes  instructions  mem_bytes"
    );
    for (name, cost) in rows {
        println!(
            "{name:<48} {:>12}  {:>10}  {:>12}  {:>9}",
            cost.read_entries, cost.read_bytes, cost.instructions, cost.mem_bytes,
        );
    }

    // Upper bound: no all-roles check may read more entries than the
    // full-scan extreme (analytics-only hit), which reads every stored
    // role slot. Holding more roles can only short-circuit earlier,
    // never add reads.
    let full_scan = rows[5].1.read_entries;
    for (name, cost) in &rows[..5] {
        assert!(
            cost.read_entries <= full_scan,
            "{name} read {} entries, above the full-scan bound {full_scan}",
            cost.read_entries,
        );
    }
}
