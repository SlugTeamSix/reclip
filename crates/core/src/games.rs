//! Local Windows game catalog. For selection criteria and sources, see docs/games.md.

/// Process image filenames sorted by ASCII case-insensitive name. `*` stands
/// for any text. A running game can have several images depending on the store
/// or graphics API.
pub const DEFAULT_GAMES: &[(&str, &str)] = &[
    ("7DaysToDie.exe", "7 Days to Die"),
    ("ACMirage.exe", "Assassin's Creed Mirage"),
    ("ACOdyssey.exe", "Assassin's Creed Odyssey"),
    ("ACOrigins.exe", "Assassin's Creed Origins"),
    ("ACShadows.exe", "Assassin's Creed Shadows"),
    ("ACValhalla.exe", "Assassin's Creed Valhalla"),
    ("Albion-Online.exe", "Albion Online"),
    ("Among Us.exe", "Among Us"),
    ("amtrucks.exe", "American Truck Simulator"),
    ("AoE2DE_s.exe", "Age of Empires II Definitive Edition"),
    ("AoE3DE_s.exe", "Age of Empires III Definitive Edition"),
    ("ArkAscended.exe", "ARK Survival Ascended"),
    ("arma3_x64.exe", "Arma 3"),
    ("ArmaReforgerSteam.exe", "Arma Reforger"),
    ("armoredcore6.exe", "Armored Core VI"),
    ("Astro-Win64-Shipping.exe", "Astroneer"),
    ("B1-Win64-Shipping.exe", "Black Myth Wukong"),
    ("Back4Blood.exe", "Back 4 Blood"),
    ("Balatro.exe", "Balatro"),
    ("Bannerlord.exe", "Mount & Blade II Bannerlord"),
    ("BattleBit.exe", "BattleBit Remastered"),
    ("BeamNG.drive.x64.exe", "BeamNG.drive"),
    ("bf1.exe", "Battlefield 1"),
    ("BF2042.exe", "Battlefield 2042"),
    ("bf3.exe", "Battlefield 3"),
    ("bf4.exe", "Battlefield 4"),
    ("bf6.exe", "Battlefield 6"),
    ("bfv.exe", "Battlefield V"),
    ("bg3.exe", "Baldur's Gate 3"),
    ("bg3_dx11.exe", "Baldur's Gate 3"),
    ("BlackDesert64.exe", "Black Desert"),
    ("BlackOps3.exe", "Black Ops III"),
    ("BlackOps4.exe", "Black Ops 4"),
    ("BlackOpsColdWar.exe", "Black Ops Cold War"),
    ("BlackOpsMP.exe", "Black Ops"),
    ("BloonsTD6.exe", "Bloons TD 6"),
    ("Borderlands2.exe", "Borderlands 2"),
    ("Borderlands3.exe", "Borderlands 3"),
    ("Borderlands4.exe", "Borderlands 4"),
    ("Brawlhalla.exe", "Brawlhalla"),
    ("BrawlhallaGame.exe", "Brawlhalla"),
    ("Celeste.exe", "Celeste"),
    ("Cities2.exe", "Cities Skylines II"),
    ("Civ7_win64_dx12_finalrelease.exe", "Civilization VII"),
    ("CivilizationVI.exe", "Civilization VI"),
    ("CivilizationVI_DX12.exe", "Civilization VI"),
    ("ck3.exe", "Crusader Kings III"),
    ("cod.exe", "Call of Duty"),
    ("Content Warning.exe", "Content Warning"),
    ("CoreKeeper.exe", "Core Keeper"),
    ("cs2.exe", "Counter-Strike 2"),
    ("csgo.exe", "Counter-Strike Global Offensive"),
    ("Cult Of The Lamb.exe", "Cult of the Lamb"),
    ("Cyberpunk2077.exe", "Cyberpunk 2077"),
    ("D2R.exe", "Diablo II Resurrected"),
    ("DarkSoulsII.exe", "Dark Souls II"),
    ("DarkSoulsIII.exe", "Dark Souls III"),
    ("DarkSoulsRemastered.exe", "Dark Souls Remastered"),
    ("Darktide.exe", "Warhammer 40,000 Darktide"),
    ("DayZ_x64.exe", "DayZ"),
    ("DeadByDaylight-EGS-Shipping.exe", "Dead by Daylight"),
    ("DeadByDaylight-Win64-Shipping.exe", "Dead by Daylight"),
    ("deadcells.exe", "Dead Cells"),
    ("deadlock.exe", "Deadlock"),
    ("DeltaForceClient-Win64-Shipping.exe", "Delta Force"),
    ("DELTARUNE.exe", "Deltarune"),
    ("Destiny2.exe", "Destiny 2"),
    ("Diablo III64.exe", "Diablo III"),
    ("Diablo IV.exe", "Diablo IV"),
    ("Discovery-d.exe", "THE FINALS"),
    ("Discovery-e.exe", "THE FINALS"),
    ("dontstarve_steam.exe", "Don't Starve"),
    ("DOOMEternalx64vk.exe", "DOOM Eternal"),
    ("DOOMx64.exe", "DOOM"),
    ("dota2.exe", "Dota 2"),
    ("DragonAgeInquisition.exe", "Dragon Age Inquisition"),
    ("Dungeons-Win64-Shipping.exe", "Minecraft Dungeons"),
    ("eFootball.exe", "eFootball"),
    ("eldenring.exe", "Elden Ring"),
    ("Enshrouded.exe", "Enshrouded"),
    ("EscapeFromTarkov.exe", "Escape from Tarkov"),
    ("EscapeFromTarkovArena.exe", "Escape from Tarkov Arena"),
    ("eso64.exe", "The Elder Scrolls Online"),
    ("eu4.exe", "Europa Universalis IV"),
    ("eurotrucks2.exe", "Euro Truck Simulator 2"),
    ("F1_24.exe", "F1 24"),
    ("F1_25.exe", "F1 25"),
    ("factorio.exe", "Factorio"),
    ("FactoryGame-Win64-Shipping.exe", "Satisfactory"),
    ("FactoryGameEGS-Win64-Shipping.exe", "Satisfactory"),
    ("FactoryGameSteam-Win64-Shipping.exe", "Satisfactory"),
    ("FallGuys_client_game.exe", "Fall Guys"),
    ("Fallout3.exe", "Fallout 3"),
    ("Fallout4.exe", "Fallout 4"),
    ("Fallout76.exe", "Fallout 76"),
    ("FalloutNV.exe", "Fallout New Vegas"),
    ("FarCry5.exe", "Far Cry 5"),
    ("FarCry6.exe", "Far Cry 6"),
    ("FarmingSimulator2025Game.exe", "Farming Simulator 25"),
    ("FC24.exe", "EA Sports FC 24"),
    ("FC25.exe", "EA Sports FC 25"),
    ("FC26.exe", "EA Sports FC 26"),
    ("ff7rebirth_.exe", "Final Fantasy VII Rebirth"),
    ("ff7remake_.exe", "Final Fantasy VII Remake"),
    ("ffxiv_dx11.exe", "Final Fantasy XIV"),
    // Its name includes the game build and a second client, such as
    // FiveM_b3258_GTAProcess.exe or FiveM_cl2_b3258_GTAProcess.exe.
    ("FiveM_*GTAProcess.exe", "FiveM"),
    ("FlightSimulator.exe", "Microsoft Flight Simulator"),
    ("FlightSimulator2024.exe", "Microsoft Flight Simulator 2024"),
    ("FortniteClient-Win64-Shipping.exe", "Fortnite"),
    ("ForzaHorizon4.exe", "Forza Horizon 4"),
    ("ForzaHorizon5.exe", "Forza Horizon 5"),
    ("ForzaHorizon6.exe", "Forza Horizon 6"),
    ("FSD-Win64-Shipping.exe", "Deep Rock Galactic"),
    ("Gang Beasts.exe", "Gang Beasts"),
    ("GenshinImpact.exe", "Genshin Impact"),
    ("GeometryDash.exe", "Geometry Dash"),
    ("GhostOfTsushima.exe", "Ghost of Tsushima"),
    ("gmod.exe", "Garry's Mod"),
    ("GoW.exe", "God of War"),
    ("GoWR.exe", "God of War Ragnarök"),
    ("GTA5.exe", "GTA V"),
    ("GTA5_Enhanced.exe", "GTA V Enhanced"),
    ("GTAIV.exe", "GTA IV"),
    ("Gw2-64.exe", "Guild Wars 2"),
    ("Hades.exe", "Hades"),
    ("Hades2.exe", "Hades II"),
    ("HaloInfinite.exe", "Halo Infinite"),
    ("Hearthstone.exe", "Hearthstone"),
    ("helldivers2.exe", "Helldivers 2"),
    ("HeroesOfTheStorm_x64.exe", "Heroes of the Storm"),
    ("HITMAN3.exe", "HITMAN World of Assassination"),
    ("HLL-Win64-Shipping.exe", "Hell Let Loose"),
    ("HogwartsLegacy.exe", "Hogwarts Legacy"),
    ("hoi4.exe", "Hearts of Iron IV"),
    ("Hollow Knight Silksong.exe", "Hollow Knight Silksong"),
    ("hollow_knight.exe", "Hollow Knight"),
    ("HorizonForbiddenWest.exe", "Horizon Forbidden West"),
    ("HorizonZeroDawn.exe", "Horizon Zero Dawn"),
    ("HuntGame.exe", "Hunt Showdown 1896"),
    (
        "InsurgencyClient-Win64-Shipping.exe",
        "Insurgency Sandstorm",
    ),
    ("iRacingSim64.exe", "iRacing"),
    ("iRacingSim64DX11.exe", "iRacing"),
    ("isaac-ng.exe", "The Binding of Isaac Rebirth"),
    ("ItTakesTwo.exe", "It Takes Two"),
    ("iw4mp.exe", "Modern Warfare 2"),
    ("iw5mp.exe", "Modern Warfare 3"),
    ("KFGame.exe", "Killing Floor 2"),
    ("KingdomCome.exe", "Kingdom Come Deliverance"),
    ("KSP_x64.exe", "Kerbal Space Program"),
    ("League of Legends.exe", "League of Legends"),
    ("left4dead.exe", "Left 4 Dead"),
    ("left4dead2.exe", "Left 4 Dead 2"),
    ("Lethal Company.exe", "Lethal Company"),
    ("LimbusCompany.exe", "Limbus Company"),
    ("LOP-Win64-Shipping.exe", "Lies of P"),
    ("LOSTARK.exe", "Lost Ark"),
    ("Maine-Win64-Shipping.exe", "Grounded"),
    ("MapleStory.exe", "MapleStory"),
    ("Marvel-Win64-Shipping.exe", "Marvel Rivals"),
    ("MasterDuel.exe", "Yu-Gi-Oh! Master Duel"),
    ("MCC-Win64-Shipping.exe", "Halo The Master Chief Collection"),
    ("mgsvtpp.exe", "Metal Gear Solid V"),
    ("MilesMorales.exe", "Spider-Man Miles Morales"),
    ("Minecraft.Windows.exe", "Minecraft"),
    ("MK12.exe", "Mortal Kombat 1"),
    ("ModernWarfare.exe", "Modern Warfare"),
    ("MonsterHunterRise.exe", "Monster Hunter Rise"),
    ("MonsterHunterWilds.exe", "Monster Hunter Wilds"),
    ("MonsterHunterWorld.exe", "Monster Hunter World"),
    ("NarakaBladepoint.exe", "Naraka Bladepoint"),
    ("NBA2K25.exe", "NBA 2K25"),
    ("NBA2K26.exe", "NBA 2K26"),
    ("NewWorld.exe", "New World"),
    ("NieRAutomata.exe", "NieR Automata"),
    ("nightreign.exe", "Elden Ring Nightreign"),
    ("NMS.exe", "No Man's Sky"),
    (
        "OblivionRemastered-Win64-Shipping.exe",
        "Oblivion Remastered",
    ),
    ("osu!.exe", "osu!"),
    ("OuterWilds.exe", "Outer Wilds"),
    ("Overwatch.exe", "Overwatch"),
    ("OxygenNotIncluded.exe", "Oxygen Not Included"),
    ("P5R.exe", "Persona 5 Royal"),
    ("Palworld-Win64-Shipping.exe", "Palworld"),
    ("Palworld-WinGDK-Shipping.exe", "Palworld"),
    ("PathOfExile.exe", "Path of Exile"),
    ("PathOfExile_x64.exe", "Path of Exile"),
    ("PathOfExile_x64Steam.exe", "Path of Exile"),
    ("PathOfExileEGS.exe", "Path of Exile"),
    ("PathOfExileSteam.exe", "Path of Exile"),
    ("payday2_win32_release.exe", "PAYDAY 2"),
    ("PAYDAY3Client-Win64-Shipping.exe", "PAYDAY 3"),
    ("Phasmophobia.exe", "Phasmophobia"),
    ("PioneerGame.exe", "ARC Raiders"),
    ("Polaris-Win64-Shipping.exe", "Tekken 8"),
    ("portal2.exe", "Portal 2"),
    ("ProjectZomboid64.exe", "Project Zomboid"),
    ("r5apex.exe", "Apex Legends"),
    ("r5apex_dx12.exe", "Apex Legends"),
    ("Raft.exe", "Raft"),
    ("RainbowSix.exe", "Rainbow Six Siege"),
    ("RainbowSix_Vulkan.exe", "Rainbow Six Siege"),
    ("RainbowSixGame.exe", "Rainbow Six Siege"),
    ("RDR2.exe", "Red Dead Redemption 2"),
    ("re2.exe", "Resident Evil 2"),
    ("re4.exe", "Resident Evil 4"),
    ("re7.exe", "Resident Evil 7"),
    ("re8.exe", "Resident Evil Village"),
    ("re9.exe", "Resident Evil Requiem"),
    ("ReadyOrNot-Win64-Shipping.exe", "Ready or Not"),
    ("ReadyOrNotSteam-Win64-Shipping.exe", "Ready or Not"),
    ("RedM_*GTAProcess.exe", "RedM"),
    ("RelicCardinal.exe", "Age of Empires IV"),
    ("RimWorldWin.exe", "RimWorld"),
    ("RimWorldWin64.exe", "RimWorld"),
    ("Risk of Rain 2.exe", "Risk of Rain 2"),
    ("RobloxPlayerBeta.exe", "Roblox"),
    ("RocketLeague.exe", "Rocket League"),
    ("RuneScape.exe", "RuneScape"),
    ("RustClient.exe", "Rust"),
    ("SandFall-Win64-Shipping.exe", "Clair Obscur Expedition 33"),
    ("SandFall-WinGDK-Shipping.exe", "Clair Obscur Expedition 33"),
    ("SC2_x64.exe", "StarCraft II"),
    ("Schedule I.exe", "Schedule I"),
    ("ScrapMechanic.exe", "Scrap Mechanic"),
    ("sekiro.exe", "Sekiro"),
    ("SkyrimSE.exe", "Skyrim Special Edition"),
    ("SkyrimVR.exe", "Skyrim VR"),
    ("SlayTheSpire.exe", "Slay the Spire"),
    ("SlayTheSpire2.exe", "Slay the Spire 2"),
    ("SlimeRancher2.exe", "Slime Rancher 2"),
    ("Smite.exe", "SMITE"),
    ("SonsOfTheForest.exe", "Sons of the Forest"),
    ("SoTGame.exe", "Sea of Thieves"),
    ("SpaceEngineers.exe", "Space Engineers"),
    ("Spider-Man.exe", "Spider-Man Remastered"),
    ("Spider-Man2.exe", "Spider-Man 2"),
    ("SquadGame.exe", "Squad"),
    ("Stalker2-Win64-Shipping.exe", "STALKER 2"),
    ("starbound.exe", "Starbound"),
    ("StarCitizen.exe", "Star Citizen"),
    ("Stardew Valley.exe", "Stardew Valley"),
    ("Starfield.exe", "Starfield"),
    ("StarRail.exe", "Honkai Star Rail"),
    ("starwarsbattlefrontii.exe", "Star Wars Battlefront II"),
    ("stellaris.exe", "Stellaris"),
    ("StreetFighter6.exe", "Street Fighter 6"),
    ("Subnautica.exe", "Subnautica"),
    ("SubnauticaZero.exe", "Subnautica Below Zero"),
    ("t6mp.exe", "Black Ops II"),
    ("t6zm.exe", "Black Ops II Zombies"),
    ("Teardown.exe", "Teardown"),
    ("Terraria.exe", "Terraria"),
    ("TESV.exe", "Skyrim"),
    ("tf_win64.exe", "Team Fortress 2"),
    ("TheDivision2.exe", "The Division 2"),
    ("TheForest.exe", "The Forest"),
    ("Titanfall2.exe", "Titanfall 2"),
    ("tlou-i.exe", "The Last of Us Part I"),
    ("tlou-ii.exe", "The Last of Us Part II"),
    ("Trackmania.exe", "Trackmania"),
    ("TS4_DX9_x64.exe", "The Sims 4"),
    ("TS4_x64.exe", "The Sims 4"),
    ("TslGame.exe", "PUBG"),
    ("UNDERTALE.exe", "Undertale"),
    ("Unturned.exe", "Unturned"),
    ("valheim.exe", "Valheim"),
    ("VALORANT-Win64-Shipping.exe", "VALORANT"),
    ("VampireSurvivors.exe", "Vampire Survivors"),
    ("VRChat.exe", "VRChat"),
    ("VRising.exe", "V Rising"),
    ("Warframe.x64.exe", "Warframe"),
    (
        "Warhammer 40000 Space Marine 2 - Retail.exe",
        "Space Marine 2",
    ),
    ("Warhammer3.exe", "Total War Warhammer III"),
    ("Witcher3.exe", "The Witcher 3"),
    ("WorldOfTanks.exe", "World of Tanks"),
    ("WorldOfWarships.exe", "World of Warships"),
    ("Wow.exe", "World of Warcraft"),
    ("WowClassic.exe", "World of Warcraft Classic"),
    ("ZenlessZoneZero.exe", "Zenless Zone Zero"),
];

/// Keep this list fixed. An older installation stored the entire watch list
/// even if the user had never edited it.
const PREVIEW_6: &[&str] = &[
    "bg3.exe",
    "bg3_dx11.exe",
    "BlackOps3.exe",
    "BlackOpsColdWar.exe",
    "cod.exe",
    "cs2.exe",
    "Cyberpunk2077.exe",
    "DeadByDaylight-Win64-Shipping.exe",
    "Destiny2.exe",
    "dota2.exe",
    "eldenring.exe",
    "EscapeFromTarkov.exe",
    "FortniteClient-Win64-Shipping.exe",
    "GTA5.exe",
    "GTA5_Enhanced.exe",
    "helldivers2.exe",
    "League of Legends.exe",
    "Marvel-Win64-Shipping.exe",
    "Minecraft.Windows.exe",
    "Overwatch.exe",
    "r5apex.exe",
    "r5apex_dx12.exe",
    "RainbowSix.exe",
    "RDR2.exe",
    "RobloxPlayerBeta.exe",
    "RocketLeague.exe",
    "RustClient.exe",
    "SoTGame.exe",
    "Stardew Valley.exe",
    "Terraria.exe",
    "TslGame.exe",
    "VALORANT-Win64-Shipping.exe",
    "Warframe.x64.exe",
    "Wow.exe",
];

/// Called only when upgrading an older preferences file. Preserve any
/// additions, removals or intentionally empty watch list exactly as supplied.
pub fn upgrade_default_games(games: &mut Vec<String>) -> bool {
    if games.len() != PREVIEW_6.len()
        || !PREVIEW_6
            .iter()
            .all(|old| games.iter().any(|game| game.eq_ignore_ascii_case(old)))
    {
        return false;
    }
    *games = DEFAULT_GAMES
        .iter()
        .map(|(file, _)| (*file).to_owned())
        .collect();
    true
}

// Compare the original bytes without allocating lowercase strings.
fn compare(left: &str, right: &str) -> std::cmp::Ordering {
    fn folded(s: &str) -> impl Iterator<Item = u8> + '_ {
        s.bytes().map(|c| c.to_ascii_lowercase())
    }
    folded(left).cmp(folded(right))
}

/// Older lists have only the plain name. Keep the user's choice to include or
/// remove FiveM, but let the entry cover every build.
pub fn replace_fivem_entry(games: &mut Vec<String>) {
    const PATTERN: &str = "FiveM_*GTAProcess.exe";
    let listed = games.iter().any(|game| game == PATTERN);
    let old = |game: &String| game.eq_ignore_ascii_case("FiveM_GTAProcess.exe");
    if let Some(at) = games.iter().position(old) {
        if listed {
            games.remove(at);
        } else {
            games[at] = PATTERN.into();
        }
    }
}

/// `*` matches any run of characters, including none. Ignore ASCII case, like
/// the exact names.
fn matches(pattern: &str, exe: &str) -> bool {
    let (pattern, exe) = (pattern.as_bytes(), exe.as_bytes());
    let (mut p, mut e) = (0, 0);
    let mut retry = None;
    while e < exe.len() {
        if pattern.get(p) == Some(&b'*') {
            retry = Some((p + 1, e));
            p += 1;
        } else if pattern
            .get(p)
            .is_some_and(|c| c.eq_ignore_ascii_case(&exe[e]))
        {
            p += 1;
            e += 1;
        } else if let Some((after, start)) = retry {
            // Let the last star take one more character and try again.
            retry = Some((after, start + 1));
            (p, e) = (after, start + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

/// Most lists are already in catalog order. Check once per desktop scan
/// so manually ordered preferences still match without sorting on every poll.
pub fn game_lookup(games: &[String]) -> impl Fn(&str) -> bool + '_ {
    let sorted = games.is_sorted_by(|a, b| compare(a, b).is_le());
    let patterns: Vec<_> = games.iter().filter(|game| game.contains('*')).collect();
    move |exe| {
        let listed = match games {
            [only] => only.eq_ignore_ascii_case(exe),
            _ if sorted => games.binary_search_by(|file| compare(file, exe)).is_ok(),
            _ => games.iter().any(|game| game.eq_ignore_ascii_case(exe)),
        };
        listed || patterns.iter().any(|pattern| matches(pattern, exe))
    }
}

/// Show the same title in game detection, live status and clip filenames.
pub fn game_label(exe: &str) -> &str {
    if let Some(label) = catalog_label(exe) {
        return label;
    }
    match exe.rsplit_once('.') {
        Some((name, extension)) if extension.eq_ignore_ascii_case("exe") => name,
        _ => exe,
    }
}

fn catalog_label(exe: &str) -> Option<&'static str> {
    if let Ok(index) = DEFAULT_GAMES.binary_search_by(|(file, _)| compare(file, exe)) {
        return Some(DEFAULT_GAMES[index].1);
    }
    DEFAULT_GAMES
        .iter()
        .find(|(file, _)| file.contains('*') && matches(file, exe))
        .map(|(_, label)| *label)
}

/// Clips saved before a game joined the catalog carry its executable name
/// without the extension. Find the title it would have today.
pub fn known_label(name: &str) -> Option<&'static str> {
    catalog_label(&format!("{name}.exe")).filter(|label| *label != name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_sorted_unique_and_safe_for_clip_names() {
        let mut previous = String::new();
        for &(exe, label) in DEFAULT_GAMES {
            let folded = exe.to_ascii_lowercase();
            assert!(folded > previous, "duplicate or unsorted image {exe}");
            assert!(folded.ends_with(".exe") && folded.len() > 4);
            assert!(exe.is_ascii() && exe.len() <= 255);
            assert!(!label.is_empty() && label.chars().count() <= 64);
            for value in [exe, label] {
                assert_eq!(value.trim_matches([' ', '.']), value);
                // Only a filename can be a pattern. Labels name clips.
                assert!(
                    !value
                        .replace('*', if value == exe { "" } else { "*" })
                        .chars()
                        .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
                );
            }
            assert_eq!(game_label(&exe.to_ascii_uppercase()), label);
            previous = folded;
        }
        for previous in PREVIEW_6 {
            assert!(DEFAULT_GAMES.iter().any(|(exe, _)| exe == previous));
        }
    }

    #[test]
    fn desktop_matching_works_for_pinned_sorted_and_custom_lists() {
        let mut games = crate::Settings::default().games;
        assert!(!game_lookup(&[])("cs2.exe"));
        assert!(game_lookup(&games[..1])(&games[0].to_ascii_uppercase()));
        assert!(!game_lookup(&games[..1])(&games[1]));
        for _ in 0..2 {
            for &(image, _) in DEFAULT_GAMES {
                assert!(game_lookup(&games)(&image.to_ascii_uppercase()));
            }
            assert!(!game_lookup(&games)("cs2.exe.bak"));
            assert!(!game_lookup(&games)("game.exe"));
            games.reverse();
        }
    }

    #[test]
    fn patterns_match_every_build_of_a_game() {
        for (pattern, exe, expected) in [
            ("Game_*.exe", "game_DX12.EXE", true),
            ("Game_*.exe", "Game_.exe", true),
            ("Game_*.exe", "Game.exe", false),
            ("Game_*.exe", "MyGame_1.exe", false),
            ("Game_*.exe", "Game_1.exe.bak", false),
            ("*-Win64-*.exe", "Pal-Win64-Win64-Shipping.exe", true),
            ("a*b*c.exe", "abbbcbc.exe", true),
            ("a*b*c.exe", "acb.exe", false),
        ] {
            assert_eq!(matches(pattern, exe), expected, "{pattern} {exe}");
        }
        let mut games = crate::Settings::default().games;
        let builds = [
            "FiveM_GTAProcess.exe",
            "FiveM_b3258_GTAProcess.exe",
            "fivem_B3889_gtaprocess.EXE",
            "FiveM_cl2_b3258_GTAProcess.exe",
        ];
        let others = [
            "FiveM.exe",
            "FiveM_b3258_DumpServer.exe",
            "FiveM_ChromeBrowser.exe",
        ];
        for _ in 0..2 {
            for exe in builds {
                assert!(game_lookup(&games)(exe), "{exe}");
                assert_eq!(game_label(exe), "FiveM");
            }
            for exe in ["RedM_GTAProcess.exe", "RedM_b1491_GTAProcess.exe"] {
                assert!(game_lookup(&games)(exe), "{exe}");
                assert_eq!(game_label(exe), "RedM");
            }
            for exe in others {
                assert!(!game_lookup(&games)(exe), "{exe}");
                assert_eq!(catalog_label(exe), None);
            }
            games.reverse();
        }
        // The upgrade keeps an opt-out, other entries and their order.
        let mut old = vec![
            "b.exe".into(),
            "fivem_gtaprocess.exe".into(),
            "a.exe".into(),
        ];
        for _ in 0..2 {
            replace_fivem_entry(&mut old);
            assert_eq!(old, ["b.exe", "FiveM_*GTAProcess.exe", "a.exe"]);
        }
        assert!(game_lookup(&old)(builds[1]));
        old.remove(1);
        replace_fivem_entry(&mut old);
        assert_eq!(old, ["b.exe", "a.exe"]);
    }

    #[test]
    fn older_clips_get_todays_title() {
        assert_eq!(
            known_label("ReadyOrNotSteam-Win64-Shipping"),
            Some("Ready or Not")
        );
        assert_eq!(known_label("FiveM_b3258_GTAProcess"), Some("FiveM"));
        for name in ["Discord", "Ready or Not", "Terraria", ""] {
            assert_eq!(known_label(name), None, "{name}");
        }
    }

    #[test]
    fn only_game_images_get_default_labels() {
        assert_eq!(game_label("TF_WIN64.Exe"), "Team Fortress 2");
        assert_eq!(
            game_label("ReadyOrNotSteam-Win64-Shipping.exe"),
            "Ready or Not"
        );
        assert_eq!(game_label("Palworld-WinGDK-Shipping.exe"), "Palworld");
        assert_eq!(
            game_label("NotPalworld-WinGDK-Shipping.exe"),
            "NotPalworld-WinGDK-Shipping"
        );
        assert_eq!(game_label("Custom.Build.EXE"), "Custom.Build");
        assert_eq!(game_label("Custom.Build"), "Custom.Build");
        for &(exe, _) in DEFAULT_GAMES {
            let name = exe.to_ascii_lowercase();
            assert!(
                ![
                    "client.exe",
                    "game.exe",
                    "java.exe",
                    "javaw.exe",
                    "dotnet.exe",
                    "hl2.exe",
                    "tf.exe",
                    "launcher.exe",
                    "chrome.exe",
                    "msedge.exe",
                    "steam.exe",
                    "discord.exe",
                    "python.exe",
                    "electron.exe",
                    "dosbox.exe",
                    "start_protected_game.exe",
                    "client-win64-shipping.exe",
                    "shootergame.exe"
                ]
                .contains(&name.as_str()),
                "shared executable {exe}"
            );
            for part in [
                "launcher",
                "anticheat",
                "_be.exe",
                "_eac.exe",
                "server.exe",
                "editor.exe",
            ] {
                assert!(!name.contains(part), "helper process {exe}");
            }
        }
    }

    #[test]
    fn migrate_only_an_unmodified_legacy_catalog() {
        let old: Vec<_> = PREVIEW_6
            .iter()
            .rev()
            .map(|s| s.to_ascii_uppercase())
            .collect();
        let mut migrated = old.clone();
        assert!(upgrade_default_games(&mut migrated));
        assert!(
            migrated
                .iter()
                .map(String::as_str)
                .eq(DEFAULT_GAMES.iter().map(|e| e.0))
        );
        assert!(!upgrade_default_games(&mut migrated));

        let mut added = old.clone();
        added.push("Custom.exe".into());
        let mut swapped = old.clone();
        swapped[0] = "Custom.exe".into();
        let mut duplicate = old.clone();
        duplicate[1] = duplicate[0].clone();
        for mut custom in [Vec::new(), old[1..].to_vec(), added, swapped, duplicate] {
            let before = custom.clone();
            assert!(!upgrade_default_games(&mut custom));
            assert_eq!(custom, before);
        }
    }
}
