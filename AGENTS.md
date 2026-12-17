# openbench-cli

Implement the requested behavior and preserve everything callers rely on outside
that change. Choose implementation details independently using local conventions.

## Establish the contract

- Trace the affected command from argument parsing to output and side effects.
  Check callers of shared code, nearby tests, help text, and documented examples.
- Identify what should change and one adjacent behavior that must stay the same.
  For a bug, reproduce it before editing when feasible.
- Resolve ambiguity from project evidence. Ask only when a consequential choice
  remains, such as whether to break an existing script or overwrite user data.

## Keep changes focused

- Fix the cause where the relevant rule belongs. Reuse existing parsing,
  validation, and error handling. Avoid parallel implementations, speculative
  abstractions, unrelated refactors, and new dependencies without a concrete need.
- Preserve flags, defaults, configuration precedence, exit codes, output
  formats, and API request payloads unless the task changes them. Keep diagnostics
  out of machine-readable stdout. Update help and examples for interface changes.
- Check external data against documented formats or representative fixtures.
  Keep invalid input, missing data, and service failures distinguishable.
  Never expose credentials in diagnostics, test data, or logs.
- Use fixtures or a local fake for tests that would modify a live OpenBench
  instance. Avoid retrying a write unless duplicate effects are ruled out.

## Verify the result

- For a bug fix, add a regression case that fails on the original behavior and
  passes with the fix. Cover the adjacent behavior identified above. For example,
  when adding a JSON flag, check that omitting it preserves the default output.
- Exercise CLI changes through the command entry point. Check stdout, stderr,
  exit status, and relevant side effects on success and failure.
- Find check commands in project docs, manifests, or CI. Run focused tests first,
  then affected suites and configured static checks. For shared code, run the
  full suite when feasible. If no harness exists, use a reproducible smoke test.
- Investigate failures. Review changed expectations individually and keep
  assertions that protect existing behavior. Prefer an automated check for a
  recurring failure over another instruction here.
- Review the final changes for unintended behavior and unrelated edits. Preserve
  user work. Report what changed, what you actually verified, and any remaining
  uncertainty or checks you could not run.
