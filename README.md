# Runesmith

Runesmith is a Rust desktop runepage editor for League of Legends. It uses a native egui interface and communicates only with the local League Client Update (LCU) API.

The Purpose of this App is to have a simple offline Runeeditor that automatically applies your own Runepages to your League client, based on Champion and Role Selection.
Popular Runeeditors are (atleast in my opinion) bloated with META Builds and Proplay examples. With Runesmith you can create your own Runepages fitting your own playstyle without having to endure extensive Ads!

This App will always be Ad free!

## Features

- Create, edit, and delete named runepages associated with champions.
- Select primary and secondary rune trees, six runes, and three stat shards.
- During Champselect the most recently saved matching runepage will be applied.
- A Runepage will be applied if the following criteria are met:
    - A Runepage exists that has the Champion assigned that was Locked in
    - The Champion is played in any of the selected Roles for the Runepage (If no Roles are selected the Runepage will be applied regardless of currently assigned Role)
    - If multiply Runepages exist that fulfill the above criteria the most recent will bne applied
- Optionally register a background helper to start at user sign-in on Windows, macOS, or Linux. The helper waits for League and does not need a separate manual launch.

## Build and run

Install the Rust stable toolchain, then run:

```text
cargo run
```

Run League at least once with the LCU available to populate the local cache. Runesmith uses cached content while League is closed or unavailable. If there is no usable cache and Runesmith cannot connect to League, it displays a notice and closes when acknowledged; start League and reopen Runesmith to perform the first sync. On Windows, the application and its background helper run without opening a terminal window.

Open **Options** from the gear button in the lower-left corner to manage the background helper and application updates. Runesmith checks for a newer Windows release at startup; when one is available, an upward arrow appears on the Options button. Choose **Update** in Options to download and install it. The background helper starts at sign-in and waits for League; disable its option to remove the startup entry.

## Local data

Application data is stored in the platform's standard per-user data directory under `Runesmith`. It includes `runepages.json`, `game-data.json`, and an `assets` directory. The background helper reads saved runepages from the same directory and sends rune selections to the local LCU over its authenticated localhost API.

