## What changes

<!-- One or two sentences on what a person will notice. -->

## Checks

- [ ] `cargo test --manifest-path client/Cargo.toml` passes
- [ ] `go test ./...` passes in each bridge I changed
- [ ] `scripts/verify-*-build.sh` passes for each bridge I changed
- [ ] Tested with `--demo` or a fake bridge, not a real account
- [ ] If this changes what is stored or sent, `SECURITY.md` says so
- [ ] Screen text is short and plain, and follows the case rule (see `docs/BRAND.md`)
