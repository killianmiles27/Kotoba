# Contributing to Kotoba

Thanks for helping improve Kotoba! Bug reports, documentation, and code contributions are welcome.

## Development setup

1. Install Node.js 22 or newer (CI uses Node 24), Rust (stable), and the [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform.
2. Clone the repository and run `npm ci` in its root.
3. Run `npm run tauri dev` to start the desktop app.

## Checks

CI (`.github/workflows/verify.yml`) runs on every pull request. Run the same checks locally before opening a PR:

```sh
npm run typecheck
node scripts/test-frontend-props.mjs
node scripts/sign-update-assets.mjs --self-test
npm run build
cargo test --locked --manifest-path src-tauri/Cargo.toml --all-targets --features cli
```

On Linux and macOS, CI additionally compile-checks the Rust backend without running the full test suite:

```sh
cargo check --locked --manifest-path src-tauri/Cargo.toml --all-targets --features cli
```

If a check fails on your machine but passes in CI (or vice versa), say so in the PR rather than silently working around it.

## Pull request checklist

- Explain the change and the problem it solves.
- Keep changes focused and add or update tests where useful.
- Run the checks above and report their results, including any failures.
- Update documentation for changes to setup or user-facing behavior, and add a line to the `Unreleased` section of [CHANGELOG.md](CHANGELOG.md) for user-visible changes.
- If you add or update a dependency, review its license first (see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)) and update that file in the same change.
- Include screenshots or recordings for visible interface changes when helpful.

## Reporting bugs and vulnerabilities

For ordinary bugs, open an issue with your Kotoba version, platform, steps to reproduce, and expected vs. actual behavior.

**Do not open a public issue for a security vulnerability.** Follow the private reporting process in [SECURITY.md](SECURITY.md) instead.
