#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs;
use std::process::{Command, Stdio};

#[test]
#[ignore = "requires a -g build of tests/fixtures/inspection.lo"]
fn prints_live_typed_values_in_batch_mode() {
    let binary = std::env::var_os("LIVEOAK_INSPECTION_BINARY")
        .expect("set LIVEOAK_INSPECTION_BINARY to a -g build of tests/fixtures/inspection.lo");
    let path = std::env::temp_dir().join(format!("liveoak-inspection-{}.txt", std::process::id()));
    let script = concat!(
        "break inspection.lo:33\n",
        "break inspect\n",
        "run\n",
        "info locals\n",
        "print child.peer.score\n",
        "print *(int*)((char*)child + 16)\n",
        "continue\n",
        "info locals\n",
        "print extra\n",
        "print this.score\n",
        "continue\n",
    );
    fs::write(&path, script).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_liveoak_debugger"))
        .args([binary.as_os_str(), "--batch".as_ref(), path.as_os_str()])
        .stdin(Stdio::null())
        .output();
    fs::remove_file(path).unwrap();
    let output = output.unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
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
            "Hit breakpoint 2: inspection.lo:15\n",
            "No locals.\n",
            "extra = 9\n",
            "this.score = -7\n",
            "Debuggee exited with code 2\n",
        )
    );
}
