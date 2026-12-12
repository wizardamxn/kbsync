# kbsync

Mirrors your screen onto the per-key RGB of a **Cosmic Byte Phantom TKL** keyboard, from a
Windows tray icon. Written in Rust against raw Win32 / DXGI / HID — no runtime, no framework,
one ~360 KB exe.

## Use

- Build: `cargo build --release` (GNU or MSVC toolchain), then run `install.ps1`.
  It installs to `%LOCALAPPDATA%\Programs\kbsync` and starts the app.
- Tray icon: rainbow keyboard = syncing, grey = paused / waiting for the cable.
  Right-click: Pause/Resume, Brightness, Start with Windows, Quit. Double-click: pause.
- Settings: `kbsync.ini` next to the exe — `fps`, `monitor`, `sat`, `gamma`, `smooth`, `bright`.
  `--key value` on the command line overrides them for one run.
- Quit, pause, logoff and shutdown all hand the keyboard its own lighting effect back.

Currently **USB cable only** (Bluetooth can't be configured at all; 2.4 GHz dongle: planned).

## How it works

```
 GPU                                    CPU                              keyboard
 desktop frame ─copy─▶ mip texture      read ~60x33 px (8 KB)            HID feature report 6
 (DXGI Desktop        GenerateMips  ─▶  average into 16x6 key grid  ─▶   opcode 0x08 live frame
  Duplication)        (box filter)      saturation, gamma, smoothing     every change, or every
                                                                          100 ms as keep-alive
```

1. **Capture** (`capture.rs`): DXGI Desktop Duplication hands over only frames where something
   changed. The full-size frame never leaves the GPU: it is copied into a mip-mapped texture,
   `GenerateMips` box-filters it down, and only one small mip level (~60x33 for 1080p) is read
   back. Survives UAC / lock screen / resolution changes by re-opening duplication.
2. **Map** : the keyboard's LED slots form a grid, `slot = column * 6 + row` (6 rows, 16 columns,
   row 0 = Esc/F-row), so the screen is simply split into 16x6 cells and averaged.
3. **Grade** (`sync.rs`): saturation boost (LEDs look washed-out otherwise), gamma (dark scenes
   stay dark), exponential smoothing between frames, brightness scale.
4. **Send** (`kb.rs`): one 520-byte HID feature report per frame on the vendor interface
   (usage page 0xFF00, report id 6).

### Keyboard protocol (wired, `258A:010C`)

Reverse-engineered from Cosmic Byte's browser configurator (Orbit, WebHID) and verified on the
hardware. Every command is a 519-byte payload after report id 6:

| opcode | payload | what it does |
|---|---|---|
| `0x08` | `8,0,0,1,0,122,1, (R,G,B) x 126` interleaved | **live frame** — shown at once, not stored, no blink, expires after <1 s without a new one |
| `0x06` | `6,0,0,1,0,122,1, R[126], G[126], B[126]` planar | stored custom colours — **written to flash on every call**, LEDs blink, ~16 ms. Never stream this. |
| `0x84` | `132,0,0,1,0,128` then GetFeature | read the 512-byte config table |
| `0x04` | `4,0,0,1,0,128,0, table[512]` | write the config table; lighting mode = bytes 9..10 big-endian (Custom = 277) |

The app touches flash only twice per session: switching into Custom mode at start (it also
blanks the stored colours once, so an abrupt exit leaves the keys dark rather than stale), and
restoring the saved effect at exit.

## Performance (measured, 12-core laptop, 1080p, 30 fps target)

| | |
|---|---|
| CPU | ~1.1 % of one core = ~0.09 % of the whole CPU |
| capture + GPU downscale + colour math | ~1–2 ms per frame |
| screen frames processed | ~30/s (only when the screen changed) |
| frames sent to the keyboard | 10–26/s (10/s minimum keep-alive) |
| one live frame over USB | ~12 ms, 0 failures in 700+ sends |
| memory | ~35–39 MB (mostly the graphics driver) |
| exe | ~360 KB |
