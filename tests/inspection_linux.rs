#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

#[test]
#[ignore = "requires a -g build of tests/fixtures/inspection.lo"]
fn prints_live_typed_values_in_batch_mode() {
    let script = concat!(
        "break inspection.lo:33\n",
        "break inspect\n",
        "run\n",
        "info locals\n",
        "print child.peer.score\n",
        "print *(int*)((char*)child + 16)\n",
        "print out\n",
        "continue\n",
        "info locals\n",
        "print extra\n",
        "print this.score\n",
        "continue\n",
    );
    assert_eq!(
        common::transcript("LIVEOAK_INSPECTION_BINARY", "inspection.lo", script),
        concat!(
            "Breakpoint 1 at inspection.lo:33 (main)\n",
            "Breakpoint 2 at inspection.lo:15 (inspect)\n",
            "Hit breakpoint 1: inspection.lo:33\n",
            "base = Base@<heap> (score = 2)\n",
            "child = Child@<heap> (score = -7, ready = true, peer = Base@<heap>)\n",
            "message = \"hello\"\n",
            "flag = true\n",
            "amount = -7\n",
            "missing = null\n",
            "child.peer.score = 2\n",
            "*(int*)((char*)child + 16) = -7\n",
            "out = Output@<heap> ()\n",
            "Hit breakpoint 2: inspection.lo:15\n",
            "No locals.\n",
            "extra = 9\n",
            "this.score = -7\n",
            "Debuggee exited with code 2\n",
        )
    );
}

#[test]
#[ignore = "requires a -g build of tests/fixtures/inspection.lo"]
fn assigns_live_values_and_changes_execution() {
    let script = concat!(
        "break inspection.lo:33\n",
        "break inspect\n",
        "run\n",
        "set var amount = -2147483648\n",
        "set var flag = false\n",
        "set var child.ready = false\n",
        "set var child.peer.score = -3\n",
        "set var *(int*)((char*)child + 16) = 4\n",
        "print amount\n",
        "print flag\n",
        "print child\n",
        "print child.peer.score\n",
        "continue\n",
        "set var extra = 5\n",
        "set var this.score = 6\n",
        "set var $rax = -1\n",
        "print $rax\n",
        "print extra\n",
        "print this.score\n",
        "continue\n",
    );
    assert_eq!(
        common::transcript("LIVEOAK_INSPECTION_BINARY", "inspection.lo", script),
        concat!(
            "Breakpoint 1 at inspection.lo:33 (main)\n",
            "Breakpoint 2 at inspection.lo:15 (inspect)\n",
            "Hit breakpoint 1: inspection.lo:33\n",
            "amount = -2147483648\n",
            "flag = false\n",
            "child = Child@<heap> (score = 4, ready = false, peer = Base@<heap>)\n",
            "child.peer.score = -3\n",
            "Hit breakpoint 2: inspection.lo:15\n",
            "$rax = -1\n",
            "extra = 5\n",
            "this.score = 6\n",
            "Debuggee exited with code 11\n",
        )
    );
}
