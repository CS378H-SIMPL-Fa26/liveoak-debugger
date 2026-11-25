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
