# mangobar-rs

A status bar prototype for MangoWC, written in Rust with GTK4 and
gtk4-layer-shell. It displays tags, the current layout and window title, the
date and time, hidden windows, a system tray, network activity, CPU and RAM
usage, and volume.

This GTK4 build is heavier than the original MangoBar on the author's setup.
No comparative benchmark is available.

## Build and run

Install Rust and Cargo, GTK4, gtk4-layer-shell, and pkg-config. Run the bar
inside a MangoWC Wayland session with `mmsg` available on your PATH.

```sh
cargo build --release --locked
./target/release/mangobar-rs
```

The bar appears at the bottom of the screen as an overlay. It does not reserve
space for windows.

- The optional **APPS** button runs
  [fzf-ultra](https://github.com/rpaloha/fzf-ultra) from
  `~/.local/bin/fzf-ultra toggle`.
- Left-click a tag to switch to it. Right-click to toggle its visibility.
- Click the network indicator to switch between the network name and transfer
  rates. The network module uses `nmcli`.
- Click the volume indicator to mute or unmute. Scroll to adjust PipeWire volume
  by 2 percentage points. The bar displays 100% at 156% PipeWire volume.
  The module uses `wpctl` and `pactl subscribe`.
- The tray reads icons from an existing StatusNotifierWatcher and forwards
  Activate and ContextMenu requests. A built-in watcher and DBusMenu rendering
  are still pending.

Some icons require a font with Nerd Fonts glyphs.

## Calendar and timer

Click the date to open the month calendar. Choose **Cały rok** to browse the
year view. The calendar marks recurring public holidays in the Republic of
Ireland from 2023 onward.

Click **Timer** to set a countdown from 1 to 180 minutes. When it expires, the
bar shows **CZAS!**. For an audible alarm install PipeWire's `pw-play`. Desktop
notifications use `notify-send` and a running notification daemon.

## Day and night screen colors

The optional color button shows a sun or moon according to the active phase.
Click it to open Auto, Day, and Night controls. The standalone Rust helper uses
MangoWC's Wayland gamma-control protocol and also works without MangoBar.

Disable any existing night-light service before starting this one. Build and
install the helper and user service:

```sh
cargo build --manifest-path mango-kolory/Cargo.toml --release --locked
install -Dm755 mango-kolory/target/release/mango-kolory ~/.local/bin/mango-kolory
install -Dm644 scripts/mango-kolory.service ~/.config/systemd/user/mango-kolory.service
systemctl --user daemon-reload
systemctl --user enable --now mango-kolory.service
```

If upgrading from the shell version, run the same installation commands,
then run `systemctl --user restart mango-kolory.service` to replace the running
helper. The Rust version no longer requires `wlsunset`.

Restart MangoBar after a first installation so the sun button appears.

Auto uses 6500 K during the day and 4500 K at night. It defaults to Dublin and
applies to all outputs. To override the location or select a specific monitor,
create `~/.config/mango-kolory.conf` with your own coordinates and output name:

```ini
MANGO_KOLORY_LATITUDE=53.3
MANGO_KOLORY_LONGITUDE=-6.3
MANGO_KOLORY_OUTPUT=DP-3
MANGO_KOLORY_DAY_K=6500
MANGO_KOLORY_AUTO_NIGHT_K=4500
```

Both temperature settings accept 3500–6500 K. The day setting applies to Auto
and Day, and the automatic night setting applies to Auto only.

Apply changes with `systemctl --user restart mango-kolory.service`.
Use `~/.local/bin/mango-kolory auto`, `dzien` (day setting), `noc` (3500 K), or
`status` from the terminal.

## Contributing

Issues and pull requests are welcome. You can also fork the repository and
share your own version under the [MIT License](LICENSE).

## License

MIT. See [LICENSE](LICENSE).
