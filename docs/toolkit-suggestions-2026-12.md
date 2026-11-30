# Toolkit suggestions, 2026-12

New pieces merged in markdown-shared-rs (main 79e7fb9): `propgrid` (#135), `controls::number::NumberField` (#136), `datepicker` (#137), the `taskbar` count badge and `mdshared_ui::Image` (#134). `combo` (#139) is not merged yet and is left out. Read `docs/features/*.md` and the CATALOGUE row in the toolkit before adopting. Each item below needs a toolkit pin at or after 79e7fb9.

| Where | Piece | What it replaces or fills | Effort |
|---|---|---|---|
| `rust/g6-gui/src/app.rs:76-80`, ranges in `rust/g6-gui/src/intent.rs:252-259` | `NumberField` | EQ preamp and bands (0.5 dB steps), effect levels and noise reduction are set with a slider only; a NumberField beside (or under) the slider lets an exact value be typed and stepped with the keyboard, with the same least, greatest and step. | M |
