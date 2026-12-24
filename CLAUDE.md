# Working on this repo

Controls a Creative SoundBlaster X G6 over USB (HID + USB Audio Control). It is a Rust workspace in `rust/` (the
original Python version was removed on 2026-12-07 and lives in the git history). Layout: `rust/README.md`; plans:
`doc/rust-port.md`, `doc/gui-plan.md`; Linux: `doc/linux.md`; changes: the latest
`doc/releases/v<version>.md` (what comes after it goes into a new `doc/releases/unreleased.md`). Release packages and update manifests: `doc/update.md`.

## Commands (run in `rust/`)

- Checks, no hardware, what CI runs: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`
- CLI: `cargo run -p g6-cli -- --help`; GUI: `cargo run --release -p g6-gui`
- Windows release zip (from the repo root): `powershell -File tools/release.ps1`

## Hardware safety (a real G6 may be plugged into this machine)

- Reading is always fine: `g6 --status`.
- Anything that writes to the device needs `--dry-run` unless the user asked for that exact change.
- Tests never open a device (recording and transcript transports only). Keep it that way.

## Conventions

- Packet builders in `g6-proto` stay pure (bytes in, bytes out) and get unit tests.
- `tests/vectors/writes.json` is generated from the code: after an intended change to what a command sends, run
  `UPDATE_VECTORS=1 cargo test -p g6-cli --test cli every_write_vector` and review the diff. Back every changed
  byte with a g6-proto unit test using bytes from an SBC capture (`payloads/raw/g6-sbc-mit-*`). Other
  `tests/vectors/*.json` files are edited by hand.
- New readback: add the query and parser in `g6-proto::status`, plus a test using the captured response bytes.
- Every GUI control maps to one CLI flag (`g6-gui/src/intent.rs`); tests check each flag appears once.
- Version lives only in `[package] version` of the crates' `Cargo.toml` (`g6 --version` is `g6-cli`'s).

## Open items

Full feature checklist: doc/parity.md. There is no capture reader any more (the Python `g6-probe` is in the history);
never add guessed command bytes.

- Speaker layout (stereo/5.1/7.1): a Windows setting (speaker setup of the playback endpoint), nothing on the G6.
- Decoder mode and DAC filter: an older note said they read back as 0 while Direct mode is on, but
  `tests/vectors/status_live.json` contradicts it. Unconfirmed; capture to check.
- SBX, voice clarity, volume and mixer values: no readback yet.
- The Linux build has been run on the owner's G6 (0.7.0). Windows and macOS changes since 0.6.0, and everything new in
  0.8.0, are tested with fakes and CI only, except muting while the output switches: the owner tried that on Windows
  with a test build (`9b9083c` or earlier, before the last switch fixes). 0.8.1: the owner tried the
  scrollbar and the Recording page in Direct Mode on Windows with a test build (`fc1662d`); the rest is tested with
  fakes and CI only. Linux work starts from `doc/linux.md`.
- Direct mode and the inputs: the External Mic and What U Hear go silent (owner's G6). Not tried: Line In and SPDIF In
  (mdmix switches them off too, as they share the recording stream) and monitoring (left usable).
- Design items deferred: none.

## Using the shared toolkit (`Kaan88/markdown-shared-rs`)

This app is built on the owner's toolkit, pinned by commit in `rust/g6-gui/Cargo.toml`. Its widgets are pieces
that have to be wired together, and an audit of every app on it (2026-11-27) found each one had
wired some of them halfway: a text field with a caret but no drag, no triple click or no
right-click menu; a menu in English in a Turkish app; drags that stayed held after Alt+Tab.

1. **Look before writing.** Before writing input, menu, caret blink, timer, drag, scroll or
   dialog code, read the toolkit's `docs/CATALOGUE.md` at the pinned commit (its "I want to ..."
   index first). Use what is there. If it almost fits, change it in the toolkit, additively as
   its `AGENTS.md` says, rather than copy it here.
2. **Wire a text field whole.** Use `textfield::FieldInput`, or at a pin older than it
   `textfield::Pointer` with `TextField::context_menu`: every press, move and release, the right
   press, the keys, its deadline, and its menu drawn last. Never `TextField::press` alone: it
   places a caret and nothing else (the toolkit deprecates it from `FieldInput` on). The
   toolkit's settings forms, and at a pin that has them its palette and plan screen, have
   `pointer_press` routes that give their fields the same; use those.
3. **Every held press can be lost.** On Windows winit sends no button release when the window
   loses the mouse in the middle of a drag. On `Focus(false)` (or the host's `Event::PressLost`,
   at a pin that has it) call `cancel` (or `let_go`) on every widget that can hold a press. Do
   not fake it with a release far off screen: a release acts on what is under the pointer.
4. **The edit menu speaks the app's language.** Give it the app's words (`EditLabels`,
   `TextField::context_menu_labelled`, `set_edit_labels`).
5. **Move the pin on purpose.** When it moves, read the toolkit's commits since the old pin for
   deprecations and new opt-ins, act on each warning (do not allow them wholesale), run this
   repository's checks, and send the toolkit a pull request for the sibling revision table in its
   `docs/CATALOGUE.md`.
6. **A widget that is hard to wire right is the toolkit's bug.** Fix it there, or add a roadmap
   row there (`docs/ROADMAP.md`), and say so in this app's pull request.
