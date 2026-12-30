# Known games

Reclip includes [279 Windows executable names](../crates/core/src/games.rs) with 259 distinct display labels. Reclip keeps this list locally. It does not send your running processes or window titles to a game database.

If your old list contains exactly the 34 original entries, the upgrade expands it. An edited or empty list stays as you left it. **Settings → Known games → Add missing games** adds absent defaults, including any you previously removed, and keeps your custom entries.

Both `ReadyOrNot-Win64-Shipping.exe` and `ReadyOrNotSteam-Win64-Shipping.exe` now map to **Ready or Not**. If you already saved a Preview 7 or 8 list, use **Add missing games** to include the Steam variant or add its executable on its own. Saved lists and existing recordings stay unchanged.

## When a game is missing

1. Start the game and get past its launcher. In **Settings → Open windows**, find the window that shows gameplay.
2. Use **Record** for this session. Press **F8** after a few seconds and check the saved clip.
3. If its executable name belongs to that game alone, use **+** to remember it. You can also choose **Add .exe** under **Known games**.

The recorder compares the entire filename, ignoring ASCII capitalization and folder location. Any window using the same executable name can match. For games running through a shared runtime such as `javaw.exe`, use **Record** each time. Adding that runtime would make unrelated Java apps eligible for automatic recording. Disable automatic detection or remove an entry in **Known games** if it captures the wrong window.

Some games put a build number in the filename. One `*` in an entry stands for any text there, so `FiveM_*GTAProcess.exe` covers `FiveM_b3258_GTAProcess.exe` and every later build. Use it with **Add .exe** too. An entry needs at least five other letters or numbers besides `.exe`.

Different editions can share one label. For instance, the Steam versions of [Path of Exile](https://steamdb.info/app/238960/config/) and [Path of Exile 2](https://steamdb.info/app/2694490/config/) both list `PathOfExileSteam.exe`. Reclip uses the series name for that file. A game can also have several entries, as with the [two graphics modes of Civilization VI](https://steamdb.info/app/289070/config/).

## Maintaining the list

When suggesting a game, include its title, storefront and gameplay executable. Omit personal folder paths and window titles. Confirm the selection on a Windows PC when possible. Launch metadata and community lists can include wrappers, editors, test builds and anti-cheat helpers.

The catalog is a hand-selected list of filenames and short labels. [GameProcessesDB](https://github.com/nino-exe/GameProcessesDB) provided a community reference for checking names. We also checked Windows process metadata from [Discord’s detectable applications](https://discord.com/api/v10/applications/detectable), as illustrated by [Vencord’s detection project](https://github.com/Vencord/GameDetection), and launch settings from the [SteamCMD app info service](https://github.com/steamcmd/api). These are research references. Reclip bundles no third-party executable database or detection code and makes no requests to those services.

Examples of verifiable mappings include [Team Fortress 2](https://steamdb.info/app/440/config/) with `tf_win64.exe`, [ARC Raiders](https://steamdb.info/app/1808500/config/) with `PioneerGame.exe` and [iRacing](https://support.iracing.com/support/solutions/articles/31000178953-iracingsim64dx11-exe-application-error-0xc0000005-) with `iRacingSim64DX11.exe`. Metadata checks cannot establish that every storefront or graphics mode works on a physical PC.

Add entries to `DEFAULT_GAMES` in case-insensitive filename order. Use short labels suitable for MP4 filenames. Keep `PREVIEW_6` unchanged for migration. Run `cargo test --locked -p reclip-core games::` to check sorting, duplicate names, unsafe characters, some common shared processes and upgrades from older settings.
