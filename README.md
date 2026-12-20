# Runesmith

Runesmith is a Rust desktop runepage editor for League of Legends. It uses a native egui interface and communicates only with the local League Client Update (LCU) API.

## Features

- Create, edit, and delete named runepages associated with champions.
- Select primary and secondary rune trees, six runes, and three stat shards.
- Store runepages, game data, and downloaded LCU assets locally for offline use.
- Refresh champion, rune, and item data and cache their icons whenever the LCU is available.
- Search champions by name while creating or editing a runepage.
- Monitor champion select and apply the most recently saved matching runepage.
- Optionally register a background helper to start at user sign-in on Windows, macOS, or Linux. The helper waits for League and does not need a separate manual launch.
- Use a dark navy interface accented with the blue and orange from the application icon.

## Build and run

Install the Rust stable toolchain, then run:

```text
cargo run
```

Run League at least once with the LCU available to populate the local cache. Runesmith uses cached content while League is closed or unavailable. If there is no usable cache and Runesmith cannot connect to League, it displays a notice and closes when acknowledged; start League and reopen Runesmith to perform the first sync. On Windows, the application and its background helper run without opening a terminal window.

Enable **Start background helper at login** in the top bar to have Runesmith monitor the LCU in the background. The helper starts at sign-in and waits for League; disable the option in the desktop app to remove the startup entry.

## Local data

Application data is stored in the platform's standard per-user data directory under `Runesmith`. It includes `runepages.json`, `game-data.json`, and an `assets` directory. The background helper reads saved runepages from the same directory and sends rune selections to the local LCU over its authenticated localhost API.

