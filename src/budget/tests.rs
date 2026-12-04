use super::*;

fn sample() -> MemoryState {
    MemoryState {
        current: 400 * MIB,
        peak: 500 * MIB,
        available_physical: 500 * MIB,
        available_system_commit: 2_000 * MIB,
        available_process_commit: 1_000 * MIB,
        page_size: 4096,
    }
}

#[test]
fn physical_growth_is_added_to_current_commit_once() {
    let state = sample();
    let hard_limit = state.desired_limit(1_000 * MIB);
    assert_eq!(hard_limit, 800 * MIB);
    assert_eq!(state.available_growth(hard_limit), 384 * MIB);
}

#[test]
fn startup_ceiling_remains_absolute() {
    let state = sample();
    let hard_limit = state.desired_limit(600 * MIB);
    assert_eq!(hard_limit, 600 * MIB);
    assert_eq!(state.available_growth(hard_limit), 184 * MIB);
}

#[test]
fn windows_commit_pressure_can_bind_before_physical_memory() {
    let mut state = sample();
    state.available_system_commit = 100 * MIB;
    let hard_limit = state.desired_limit(1_000 * MIB);
    assert_eq!(hard_limit, 436 * MIB);
    assert_eq!(state.available_growth(hard_limit), 20 * MIB);
}

#[test]
fn a_more_restrictive_parent_job_limits_new_allocations() {
    let mut state = sample();
    state.available_process_commit = 32 * MIB;
    let hard_limit = state.desired_limit(1_000 * MIB);
    assert_eq!(state.available_growth(hard_limit), 16 * MIB);
}

#[test]
fn low_memory_leaves_existing_commit_and_error_reporting_room() {
    let mut state = sample();
    state.available_physical = 16 * MIB;
    let hard_limit = state.desired_limit(1_000 * MIB);
    assert_eq!(hard_limit, 416 * MIB);
    assert_eq!(state.available_growth(hard_limit), 0);
    assert_eq!(
        check_growth(1, 0).unwrap_err().kind(),
        io::ErrorKind::OutOfMemory
    );
}

#[test]
fn small_allocations_consume_a_bounded_allowance() {
    let now = Instant::now();
    let mut growth = BufferGrowth::after_check(now, 100 * MIB, MIB).unwrap();
    for _ in 0..32 {
        assert!(growth.charge(MIB / 4, now));
    }
    assert!(!growth.charge(1, now));
}

#[test]
fn low_headroom_and_large_allocations_require_a_fresh_check() {
    let now = Instant::now();
    assert!(BufferGrowth::after_check(now, 17 * MIB, MIB).is_none());
    let mut growth = BufferGrowth::after_check(now, 18 * MIB, MIB).unwrap();
    assert!(!growth.charge(MIB + 1, now));
    assert!(growth.charge(MIB, now));

    let mut growth = BufferGrowth::after_check(now, 100 * MIB, MIB).unwrap();
    assert!(!growth.charge(2 * MIB, now));
}

#[test]
fn the_allowance_expires_even_when_it_is_unused() {
    let now = Instant::now();
    let mut growth = BufferGrowth::after_check(now, 100 * MIB, MIB).unwrap();
    assert!(!growth.charge(1, now + Duration::from_millis(100)));
}
