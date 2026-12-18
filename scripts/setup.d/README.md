# Setup modules

`scripts/setup.sh` runs every `.sh` and `.py` file in this directory in lexical
order (numeric prefixes like `10-`, `20-` make the order explicit). The same
runner is invoked automatically at the end of `scripts/install.sh`.

Rules for modules:

- Run with no arguments and exit non-zero on a real failure.
- Be idempotent: rerunning setup must leave already-correct files and state
  untouched and must not duplicate or overwrite unrelated user files.
- Skip gracefully (exit 0 with a clear message) when an optional host tool or
  configuration is absent, so installation works on machines that do not use
  that integration.
- Keep machine-local output under user directories such as `~/.local/bin` and
  `~/.local/share`; never store credentials in this repository.
- Never copy credential stores, authentication configuration, or paths excluded
  by `HOME_CREDENTIAL_PATHS` into sandbox-readable locations, and do not replace
  authenticated host tools such as `gh` or `git` with wrappers that reopen
  access to host credentials.
- Do not require `--force` for normal reruns. Use marker comments or strict
  validation before replacing files owned by another tool.
