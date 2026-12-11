# Windows app

`crates/desktop` builds `kjko-workspace-app.exe`: one window (WebView2) that shows the server's
pages, plus a background check that fetches a newer version of the program from the same server.
The pages themselves always come from the server, so a change of the web UI or the server shows
up in the app after a refresh; only a change of the program itself (the window, the updater)
needs a new app release.

## Build and hand out

```bash
scripts/build-windows-app.sh                    # build only
scripts/build-windows-app.sh --publish "notes"  # build, then put it into <data dir>/app
```

1. Raise `version` in `crates/desktop/Cargo.toml` (the app takes a release only when its version is higher than its own).
2. Run the script with `--publish`. The server does not need a restart.
3. Running apps notice within six hours (or 8 seconds after their next start), fetch the file, check it, swap themselves and ask whether to restart now.

The build runs on Linux with the llvm-mingw cross compiler in `~/.local/kjko-toolchain/llvm-mingw`
and the Rust target `x86_64-pc-windows-gnullvm`. Build-time values: `KJKO_APP_PUBKEY` (from
`kjko-workspace app key`; without it the app never updates itself), `KJKO_APP_SERVER` (address
opened when none was chosen; without it the app asks at its first start; `scripts/local.env`, which is
not in the repository, may set it), `KJKO_WINDRES` (icon).

## On the Windows PC

- First install: download `http://<server>/app/kjko-workspace-app.exe`, put it in a folder the user may write to (the program replaces its own file), and run it. There is no installer.
- Needs the WebView2 runtime (part of Windows 11 and of current Windows 10).
- Settings: `%APPDATA%\kjko-workspace\app.json` (`{"server": "http://host:port"}`). When the server does not answer at the start, the window shows a form for the address.
- Login and other browser data, `WebView2Loader.dll` (unpacked from the program) and `app.log`: `%LOCALAPPDATA%\kjko-workspace`.
- Links to other sites open in the default browser.
- F11 switches between a full screen and a normal window.

## Limits

- The program file is not code-signed for Windows: SmartScreen warns at the first run.
- With an `http://` address updates travel in plain text like everything else; the Ed25519 signature is what keeps a changed file from being run. Whoever holds `app-signing.key` can update every installed app.
- `https://` addresses are checked against the public certificate authorities bundled with the app: a server with a self-signed or private certificate is not reachable from it.
- A release built with another signing key is refused: after losing the key, the app has to be downloaded by hand once.
