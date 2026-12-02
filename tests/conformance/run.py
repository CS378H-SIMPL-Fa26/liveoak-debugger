#!/usr/bin/env python3
"""Compile and compare the Project 4 conformance triples."""

import argparse
import difflib
from pathlib import Path
import platform
import subprocess
import sys


SUITE = Path(__file__).resolve().parent
TIMEOUT = 60


def require_transcript(expected: bytes, actual: bytes, mode: str) -> None:
    if actual != expected:
        diff = difflib.unified_diff(
            expected.decode(errors="replace").splitlines(keepends=True),
            actual.decode(errors="replace").splitlines(keepends=True),
            fromfile="expected",
            tofile=mode,
        )
        raise ValueError(f"{mode} transcript differs\n{''.join(diff)}")


def run_case(case: str, args: argparse.Namespace) -> None:
    binary = args.build_dir.resolve() / case
    script_path = binary.with_suffix(".commands")
    runtime = args.runtime_lib.resolve()
    if args.asm_dir is not None:
        build_command = [
            "cc", "-no-pie", args.asm_dir.resolve() / f"{case}.s", runtime,
            "-pthread", "-ldl", "-lm", "-o", binary,
        ]
    else:
        build_command = [
            args.compiler.resolve(),
            "native-compile",
            "-g",
            SUITE / f"{case}.lo",
            "-runtime-lib",
            runtime,
            "-o",
            binary,
        ]
    subprocess.run(build_command, check=True, timeout=TIMEOUT)

    commands = (SUITE / f"{case}.commands").read_text()
    script_path.write_text(commands)
    expected = (SUITE / f"{case}.expected").read_bytes()

    debugger = args.debugger.resolve()
    batch = subprocess.run(
        [debugger, binary, "--batch", script_path],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=TIMEOUT,
    )
    if case == "invalid_command":
        if batch.returncode <= 0 or not batch.stderr.strip():
            raise ValueError(f"expected a batch command error, got status {batch.returncode}: {batch.stderr!r}")
        require_transcript(expected, batch.stdout, "batch")
        interactive_commands = commands.replace(
            "bogus_command\n", "bogus_command\nprint n\n"
        )
        repl = subprocess.run(
            [debugger, binary],
            input=interactive_commands.encode(),
            capture_output=True,
            timeout=TIMEOUT,
        )
        if repl.returncode != 0 or not repl.stderr.strip():
            raise ValueError(f"expected REPL recovery, got status {repl.returncode}: {repl.stderr!r}")
        exit_message = b"Debuggee exited with code 7"
        before_exit, exit_seen, _ = repl.stdout.partition(exit_message)
        if not exit_seen or before_exit.count(b"n = 7\n") != 2:
            raise ValueError(f"expected two reads of n before the debuggee exited: {repl.stdout!r}")
    else:
        if batch.returncode != 0:
            raise ValueError(f"debugger exited with status {batch.returncode}: {batch.stderr!r}")
        require_transcript(expected, batch.stdout, "batch")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--compiler", type=Path)
    inputs.add_argument("--asm-dir", type=Path, help="directory of pre-generated <case>.s files")
    parser.add_argument("--runtime-lib", type=Path, required=True)
    parser.add_argument("--debugger", type=Path, required=True)
    parser.add_argument("--build-dir", type=Path, required=True)
    parser.add_argument("cases", nargs="*", help="fixture names without .lo (default: all)")
    args = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        parser.error("run the live suite inside x86-64 Linux")

    available = {source.stem for source in SUITE.glob("*.lo")}
    cases = args.cases or sorted(available)
    if unknown := set(cases) - available:
        parser.error(f"unknown fixture(s): {', '.join(sorted(unknown))}")
    args.build_dir.mkdir(parents=True, exist_ok=True)

    failed = 0
    for case in cases:
        try:
            run_case(case, args)
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            print(f"FAIL {case}\n{error}", file=sys.stderr, flush=True)
            failed += 1
        else:
            print(f"PASS {case}", flush=True)
    print(f"{len(cases) - failed}/{len(cases)} passed")
    return int(failed > 0)


if __name__ == "__main__":
    sys.exit(main())
