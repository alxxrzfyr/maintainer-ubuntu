//! Measure process exit latency independently of concurrent core test fixtures.

use std::time::{Duration, Instant};

use maintainer_core::command::{CommandRunner, CommandSpec, SystemCommandRunner};
use maintainer_core::jobs::CancellationToken;

#[test]
fn fast_subprocess_exit_has_no_multi_millisecond_stall() {
    let runner = SystemCommandRunner;
    let spec = CommandSpec::new("/usr/bin/true", Vec::<String>::new()).unwrap();
    let token = CancellationToken::new();
    // Warm up once, then measure 10 consecutive invocations.
    assert!(runner.run(&spec, &token).unwrap().success());
    let started = Instant::now();
    for _ in 0..10 {
        assert!(runner.run(&spec, &token).unwrap().success());
    }
    // Previously 10 runs had a 50ms minimum floor from sleep(5ms) on top of fork/exec.
    assert!(
        started.elapsed() < Duration::from_millis(80),
        "10 fast exits took {:?}, expected < 80ms",
        started.elapsed()
    );
}
