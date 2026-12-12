# kbsync

Mirrors your screen onto the per-key RGB of a **Cosmic Byte Phantom TKL** keyboard, from a
Windows tray icon — your keyboard becomes a tiny 16x6-pixel copy of your monitor. Written in
Rust against raw Win32 / DXGI / HID: no runtime, no framework, one ~360 KB exe, ~1 % of one
CPU core.

```
screen ──(GPU: shrink to ~60×33)──▶ CPU: 16×6 grid + colour touch-ups ──(USB)──▶ keyboard chip ──▶ LEDs
```

## Requirements

- Windows 10 or 11
- A Cosmic Byte **Phantom TKL** connected with its **USB cable** (Bluetooth can't control the
  lighting; the 2.4 GHz dongle isn't supported yet)
- [Git](https://git-scm.com/download/win) and the Rust toolchain (below)

## Build and install from source

**1. Install Rust** (once). Either toolchain works:

- *No Visual Studio needed* (GNU toolchain, ~300 MB): download `rustup-init.exe` from
  [rustup.rs](https://rustup.rs) and run
  ```powershell
  .\rustup-init.exe -y --default-host x86_64-pc-windows-gnu
  ```
- *Or* the default MSVC toolchain, if you already have the Visual Studio C++ Build Tools:
  ```powershell
  winget install Rustlang.Rustup
  ```

Open a new terminal afterwards so `cargo` is on your PATH.

**2. Get the code and build it**

```powershell
git clone https://github.com/wizardamxn/kbsync.git
cd kbsync
cargo build --release
```

The exe lands in `target\release\kbsync.exe`.

**3. Install and start it**

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

This copies the exe to `%LOCALAPPDATA%\Programs\kbsync` and starts it. Look for a small
rainbow keyboard icon in the tray (it may be under the **^** overflow arrow). Right-click it and
tick **Start with Windows** if you want it to launch at sign-in.

On its first run kbsync saves your keyboard's current lighting effect to
`profile-backup.bin` next to the exe, and puts it back whenever you pause or quit.

**Updating:** quit kbsync from its tray menu, `git pull`, `cargo build --release`, run
`install.ps1` again.

**Uninstalling:** right-click the tray icon, untick *Start with Windows*, choose *Quit* (this
restores your lighting effect), then delete `%LOCALAPPDATA%\Programs\kbsync`.

## Use

- Tray icon: rainbow keyboard = syncing, grey = paused / waiting for the cable.
  Right-click: Pause/Resume, Brightness, Start with Windows, Quit. Double-click: pause.
- Settings: `kbsync.ini` next to the exe (created when you change brightness), keys `fps`,
  `monitor`, `sat`, `gamma`, `smooth`, `bright`. `--key value` on the command line overrides
  them for one run, e.g. `kbsync.exe --monitor 1 --sat 1.8`.
- Quit, pause, logoff and shutdown all hand the keyboard its own lighting effect back.

## How it works

The heavy part (millions of pixels) runs on the GPU; the CPU only ever touches a few thousand.
About 30 times a second:

| step | where | what |
|---|---|---|
| 1. capture | Windows | hands over the newest screen frame — only if something changed |
| 2. shrink | GPU | averages the frame down to ~60x33 px; only those ~8 KB are read back |
| 3. map | CPU | splits that into the keyboard's 16x6 key grid and averages each cell |
| 4. touch up | CPU | saturation boost, gamma, smoothing between frames, brightness |
| 5. send | USB | one message with 126 key colours; re-sent every 100 ms on a still screen, because the keyboard forgets live colours after ~1 s |

```
src/
├── main.rs      tray icon, menu, Start with Windows, shutdown handling
├── sync.rs      the engine thread: pacing, colour touch-ups, keep-alive, reconnect, restore
├── capture.rs   steps 1–3 (DXGI Desktop Duplication + GPU mip downscale)
└── kb.rs        step 5 and the keyboard protocol (find, read/write config, live frames)
```

In more detail:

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
