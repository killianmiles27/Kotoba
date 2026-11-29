# Contributing to Kotoba

Thanks for helping improve Kotoba! Bug reports, documentation, and code contributions are welcome.

## Development setup

1. Install Node.js, Rust, and the [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform.
2. Clone the repository and run `npm ci` in its root.
3. Run `npm run tauri dev` to start the desktop app.

Before opening a pull request, run:

```sh
npm run build
cargo test --manifest-path src-tauri/Cargo.toml --lib
```

## Pull request checklist

- Explain the change and the problem it solves.
- Keep changes focused and add or update tests where useful.
- Run the checks above and report their results, including any failures.
- Update documentation for changes to setup or user-facing behavior.
- Include screenshots or recordings for visible interface changes when helpful.
