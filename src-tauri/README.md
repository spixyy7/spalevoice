# SpaleVoice — the Tauri shell

The Rust/Tauri host that replaces the Electron main process. It serves the **same
renderer** (`../src/renderer`, unchanged) and answers the same bridge:
`window.spaleVoice` is installed as a `Proxy` that forwards every call to one
`invoke('bridge')`.

Nothing on the renderer side knows which host it is running under, and that is
the point — the parity this port is measured against is the renderer being
unable to tell.

## Building

The renderer is built straight into `src-tauri/dist`:

```sh
npm run build:renderer     # -> src-tauri/dist
cd src-tauri && cargo build --release
```

`npm run build` does both and then makes the installer. The frontend assets are embedded at compile time,
so **changing `dist/` does nothing until you rebuild** — and the running binary
holds a lock on its own file, so the app has to be closed first.

`npm run dev` is the loop: it starts Vite on the first free port from 5190 and
runs `cargo tauri dev` with that port merged in as `build.devUrl`. `dev.bat` at
the repo root is the same thing by double-click.

**The dev binary is `spalevoice-shell.exe` on purpose** (the Cargo package name).
The probes kill processes by image name, and a dev binary called
`SpaleVoice.exe` would let those commands reach an installed copy. Only the
bundler renames it.

## Data

The same `%APPDATA%\spalevoice` the Electron build uses — **lowercase**, because
Electron names that folder after `package.json`'s `name`, not after
electron-builder's `productName`. Tauri's own `app_data_dir()` would have
returned `%APPDATA%\com.spalestudio.spalevoice`: an empty directory beside the
real one, with the app apparently having forgotten every setting, its history,
and the `.env` holding the API key. `core.rs` hardcodes the Electron path and
there is a test pinning it.

Both builds read each other's state, which is what makes this port testable
against the real thing — and what makes a divergence in either direction a real
bug rather than a fresh profile hiding one.

## The three things WebView2 does not do for free

Measured on this machine, not assumed. All three are documented at the top of the
file that solves them.

1. **The microphone** (`mic.rs`). wry grants `CLIPBOARD_READ` and nothing else
   (`wry/src/webview2/mod.rs:500`), so a `getUserMedia` falls through to
   WebView2's own prompt — which the hidden engine window cannot show. The host
   adds its own `PermissionRequested` handler, **on every window**: Settings
   calls `getUserMedia` too, for the device names in the microphone picker, and
   with the handler on the engine alone it got a permission prompt over the
   settings page on every launch.
2. **The non-activating bubble** (`bubble.rs`). `focusable(false)` really is
   `WS_EX_NOACTIVATE`; a synthetic click confirmed the page still receives
   `pointerdown`/`pointerup`/`click` while `GetForegroundWindow` does not change.
   `Menu::popup` cannot be used — muda calls `SetForegroundWindow` first — so the
   context menu is hand-rolled, and the drag is `GetCursorPos` + `SetWindowPos`
   rather than `start_dragging()`.
3. **Dragging a frameless panel** (the shim in `bridge.rs`). The renderer drags
   its own headers with `-webkit-app-region: drag`, which Tauri does not act on.
   WebView2 *does* keep the property, so the shim finds the handles by computed
   style at the moment of the press and the renderer ships unchanged.

## The installer

`cargo tauri build` produces
`target/release/bundle/nsis/SpaleVoice_<version>_x64-setup.exe` from
**`nsis/installer.nsi`**, which is tauri-bundler's own template with the edits
marked `SPALEVOICE` — and every one of them is there so the installer behaves
like the electron-builder installer it replaces:

- the uninstall key is electron-builder's
  (`1711343b-d26c-5eee-98f2-9389163e3bb8`, the uuid-v5 of the appId), so there is
  one Add/Remove entry;
- `DisplayName` carries the version (`SpaleVoice 1.14.1`), and
  `UninstallString` / `DisplayIcon` are where the install folder is recovered
  from — electron-builder writes no `InstallLocation` for a per-user install;
- the folder is `%LOCALAPPDATA%\Programs\SpaleVoice` — Tauri's per-user default
  omits the `Programs` level;
- `nsis/hooks.nsh` runs the Electron uninstaller quietly, in place, before the
  first file is written, and aborts with the old install whole if it fails;
- **app data is never offered for deletion**, matching
  `deleteAppDataOnUninstall: false`. Tauri's template offers it, and accepting
  would take `config.json` and the `.env` with the API key;
- no desktop shortcut on a silent install; the finish page offers one, unticked;
  a hand-run installer deletes itself afterwards.

## Releasing

A release is the installer from `npm run build`, attached to a GitHub release
of this repository. **Nothing in this app updates itself**: a new version is
installed by running its installer over the old one.
