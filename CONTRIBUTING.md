# Contributing to yap

Thanks for wanting to help.

- **Small fixes:** open a pull request.
- **Features, new agents or speech services, and UI changes:** open an issue first, so we can agree on the direction before you spend time on it.
- **Security problems:** [report them privately](https://github.com/neethanwu/yap/security/advisories/new), not in an issue.

## Build and test

You need a Mac with macOS 14.4 or later, Xcode's command line tools (`xcode-select --install`) and [rustup](https://rustup.rs). The right Rust version installs itself. You don't need an Apple certificate or a speech service key.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
scripts/build.sh    # target/release/yap.app
```

On a Mac without our certificate, `scripts/build.sh` signs the app ad hoc. It runs on your Mac, but macOS sees each build as a new app, so it may ask again for keychain access or permissions.

### Keep your own yap out of it

If you use yap, give your build its own settings, port, agents and keys:

```sh
export YAP_HOME=/tmp/yap-dev          # settings, cache and log
export YAP_PORT=7999                  # the installed yap uses 7927
export YAP_AGENT_HOME=/tmp/yap-agents # where agent configs are read and written
export YAP_KEYCHAIN=file              # keys in $YAP_HOME/keys.toml, not your keychain

target/release/yap.app/Contents/MacOS/yap app
```

With `YAP_KEYCHAIN=file`, a key you add is stored as plain text. Delete `/tmp/yap-dev` when you're done.

Run your build from `target/`, not from Applications. A copy in Applications updates itself, so our next release would replace it.

## What yap promises

Changes need to keep these true:

- yap never stores or logs what an agent said.
- The server listens on 127.0.0.1 only and rejects requests from other origins.
- Text goes only to the speech service the user chose. There are no accounts and no analytics.
- Keys stay in the keychain.
- Disconnecting an agent removes only what yap added.

## Pull requests

- Keep each one to a single change, and add a test when you fix a bug or add behavior.
- Include a screenshot for anything visible, in light and dark.
- Write code, comments and commit messages in English.
- Coding agents are welcome. Read and test what they wrote before you send it.

Checks run on every pull request; your first one waits for a maintainer to start them. A maintainer reviews and merges. Your contribution is released under the [MIT License](LICENSE).

## Releasing your own version

The MIT License lets you publish your own version. Our certificate and release key aren't in this repository, so sign with your own, and change these first:

| What | Where |
|---|---|
| Where updates come from, and the Apple team they must be signed by | `RELEASES` and `TEAM` in `crates/yap-core/src/update.rs` |
| The public half of your release key | `resources/release-key.pub` |
| The bundle identifier, `com.hallidai.yap` | `scripts/sign.sh` and `scripts/bundle.sh` |
| The download address and Apple team | `install.sh` |
| The download address | `scripts/release.sh` and `scripts/publish.sh` |

If you leave the update settings alone, your app replaces itself with our next release.

With an Apple Developer ID, set `YAP_SIGN_IDENTITY` to it and run `scripts/release.sh`. The comments at the top of that script list what it needs in your keychain. Please give your version its own name and icon, so people can tell the two apart.
