//! Build the searchable fields once during the directory scan. Filtering only
//! changes a vector of indices. The media cache and editor still use Clip IDs.
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};
use reclip_core::{
    icons::{self, GameIcon},
    known_label,
    library::{
        self, Clip,
        catalog::{Catalog, Store, Usage},
    },
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    io,
    ops::Index,
    path::Path,
    sync::Arc,
};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Date {
    #[default]
    All,
    Today,
    Yesterday,
    Week,
    Month,
    On(NaiveDate),
}

impl Date {
    pub fn label(self) -> String {
        match self {
            Self::All => "Any date".into(),
            Self::Today => "Today".into(),
            Self::Yesterday => "Yesterday".into(),
            Self::Week => "Last 7 days".into(),
            Self::Month => "Last 30 days".into(),
            Self::On(day) => day.format("%b %-d, %Y").to_string(),
        }
    }

    fn includes(self, date: NaiveDate, today: NaiveDate) -> bool {
        let days = (today - date).num_days();
        match self {
            Self::All => true,
            Self::Today => days == 0,
            Self::Yesterday => days == 1,
            Self::Week => (0..7).contains(&days),
            Self::Month => (0..30).contains(&days),
            Self::On(day) => day == date,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Filter {
    pub query: String,
    pub game: Option<String>,
    pub date: Date,
    pub favorites: bool,
}

impl Filter {
    pub fn count(&self) -> usize {
        usize::from(self.game.is_some()) + usize::from(self.date != Date::All)
    }

    pub fn active(&self) -> bool {
        self.favorites || !self.query.trim().is_empty() || self.count() != 0
    }
}

struct Fields {
    file: usize,
    time: NaiveDateTime,
    game: Option<Arc<str>>,
    search: Box<str>,
    favorite: Option<bool>,
}

#[derive(Default)]
pub(super) struct Collection {
    // Keep scan order for storage planning. Only the gallery uses recording
    // times, so an export from an old replay stays with the original.
    pub files: Vec<Clip>,
    pub catalog: Catalog,
    pub usage: Usage,
    pub games: Vec<(String, usize)>,
    pub dates: Vec<(NaiveDate, usize)>,
    pub warning: Option<String>,
    /// Read with the clips, then handed to the window.
    pub icons: Vec<(String, GameIcon)>,
    fields: Vec<Fields>,
    // Positions in `fields`, which stay sorted by recording time.
    visible: Vec<usize>,
}

// Enforce the recorder's exact ASCII shape before interpreting an arbitrary
// imported filename. Chrono validates leap years and the clock ranges.
fn timestamp(value: &str) -> Option<NaiveDateTime> {
    let b: &[u8; 19] = value.as_bytes().try_into().ok()?;
    if [b[4], b[7], b[10], b[13], b[16]] != *b"-- --" {
        return None;
    }
    let pair =
        |i: usize| Some(10 * char::from(b[i]).to_digit(10)? + char::from(b[i + 1]).to_digit(10)?);
    let year = (100 * pair(0)? + pair(2)?) as i32;
    NaiveDate::from_ymd_opt(year, pair(5)?, pair(8)?)?.and_hms_opt(pair(11)?, pair(14)?, pair(17)?)
}

fn from_filename(name: &str) -> Option<(NaiveDateTime, &str)> {
    let (prefix, rest) = name.split_at_checked(19)?;
    let rest = rest.strip_prefix(' ')?;
    (!rest.is_empty()).then_some((timestamp(prefix)?, rest))
}

/// Clips saved before a game was in the list use its raw executable name. Show
/// the title they would get today and leave the file alone.
fn todays_title(label: &str) -> Cow<'_, str> {
    if let Some(raw) = game_label(label)
        && let Some(title) = known_label(raw)
    {
        return format!("{title}{}", &label[raw.len()..]).into();
    }
    label.into()
}

pub(super) fn caption<'a>(catalog: &Catalog, clip: &'a Clip) -> (Cow<'a, str>, Option<String>) {
    let (label, time) = if let Some(time) = catalog.recording_time(clip) {
        (clip.name.as_str().into(), timestamp(time))
    } else if let Some((dt, name)) = from_filename(&clip.name) {
        (todays_title(name), Some(dt))
    } else {
        (clip.name.as_str().into(), None)
    };
    let date = time.map(|dt| dt.format("%b %-d").to_string());
    (label, date)
}

// The recorder tries 1..=999 on a naming collision. The exporter can add
// another numbered suffix at each trim/export. Keep titles like DOOM (2016).
fn game_label(mut label: &str) -> Option<&str> {
    loop {
        let numbered = label
            .strip_suffix(')')
            .and_then(|s| s.rsplit_once(" ("))
            .filter(|(_, n)| {
                !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
            });
        let plain = numbered.map_or(label, |(base, _)| base);
        if let Some(base) = plain
            .strip_suffix(" - Export")
            .or_else(|| plain.strip_suffix(" - Trim"))
        {
            label = base;
            continue;
        }
        if let Some((base, n)) = numbered
            && n.len() <= 3
        {
            label = base;
        }
        return (!label.is_empty() && label != "Recording check").then_some(label);
    }
}

pub(super) fn game_name<'a>(catalog: &'a Catalog, clip: &'a Clip) -> Option<&'a str> {
    let name = if let Some(game) = catalog.game(clip) {
        game
    } else if catalog.recording_time(clip).is_some() {
        return None;
    } else {
        game_label(from_filename(&clip.name)?.1)?
    };
    Some(known_label(name).unwrap_or(name))
}

fn fields<'a>(
    file: usize,
    clip: &'a Clip,
    catalog: &'a Catalog,
    games: &mut BTreeMap<&'a str, Arc<str>>,
    has_favorites: bool,
) -> Fields {
    let saved_time = catalog.recording_time(clip);
    let prefix = if saved_time.is_none() {
        from_filename(&clip.name)
    } else {
        None
    };
    let time = saved_time
        .and_then(timestamp)
        .or_else(|| prefix.map(|(t, _)| t))
        .unwrap_or_else(|| DateTime::<Local>::from(clip.modified).naive_local());
    let game = catalog
        .game(clip)
        .or_else(|| game_label(prefix?.1))
        .map(|raw| {
            games
                .entry(raw)
                .or_insert_with(|| Arc::from(known_label(raw).unwrap_or(raw)))
                .clone()
        });
    let mut search = clip
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if let Some(game) = &game
        && !clip.name.contains(&**game)
    {
        search.push(' ');
        search.push_str(&game.to_lowercase());
    }
    if let Some(time) = saved_time {
        search.push(' ');
        search.push_str(time);
    }
    Fields {
        file,
        time,
        game,
        search: search.into_boxed_str(),
        favorite: Some(has_favorites && catalog.favorite(clip)),
    }
}

impl Collection {
    pub fn load(folder: &Path) -> io::Result<Self> {
        let files = library::scan(folder)?;
        let (catalog, warning) = match Store::for_folder(folder).and_then(|s| s.load()) {
            Ok(c) => (c, None),
            Err(e) => (
                Catalog::default(),
                Some(format!("Can't read favorites or storage settings. {e}")),
            ),
        };
        let mut data = Self::new(files, catalog);
        data.warning = warning;
        if let Some(folder) = icons::folder() {
            data.icons = data
                .games
                .iter()
                .filter_map(|(game, _)| Some((game.clone(), GameIcon::load(&folder, game)?)))
                .collect();
        }
        Ok(data)
    }

    fn new(files: Vec<Clip>, catalog: Catalog) -> Self {
        let usage = catalog.usage(&files);
        let mut games = BTreeMap::new();
        let fields = files
            .iter()
            .enumerate()
            .map(|(i, clip)| fields(i, clip, &catalog, &mut games, usage.favorites != 0))
            .collect();
        let mut data = Self {
            fields,
            files,
            catalog,
            usage,
            ..Default::default()
        };
        data.summarize();
        data.visible = (0..data.fields.len()).collect();
        data
    }

    fn summarize(&mut self) {
        self.fields
            .sort_unstable_by(|a, b| b.time.cmp(&a.time).then(a.file.cmp(&b.file)));
        let mut games = BTreeMap::<&str, usize>::new();
        let mut dates = BTreeMap::new();
        for row in &self.fields {
            *dates.entry(row.time.date()).or_default() += 1;
            if let Some(name) = row.game.as_deref() {
                *games.entry(name).or_default() += 1;
            }
        }
        self.games = games
            .into_iter()
            .map(|(name, n)| (name.to_owned(), n))
            .collect();
        self.games
            .sort_by_cached_key(|(name, _)| name.to_lowercase());
        self.dates = dates.into_iter().rev().collect();
    }

    pub fn filter(&mut self, f: &Filter, oldest: bool) {
        self.visible.clear();
        if f.favorites && self.usage.favorites == 0 {
            return;
        }
        let today = Local::now().date_naive();
        let query = f.query.to_lowercase();
        let mut words: Vec<_> = query.split_whitespace().collect();
        // Longest terms usually eliminate rows first. Don't scan every clip
        // thousands of times when someone pastes a repeated word.
        words.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        words.dedup();
        self.visible
            .extend(self.fields.iter_mut().enumerate().filter_map(|(i, row)| {
                if !f.date.includes(row.time.date(), today)
                    || (f.game.is_some() && f.game.as_deref() != row.game.as_deref())
                    || !words.iter().all(|word| row.search.contains(word))
                {
                    return None;
                }
                if f.favorites
                    && !*row
                        .favorite
                        .get_or_insert_with(|| self.catalog.favorite(&self.files[row.file]))
                {
                    return None;
                }
                Some(i)
            }));
        if oldest {
            self.reverse();
        }
    }

    pub fn set_catalog(&mut self, catalog: Catalog) {
        self.usage = catalog.usage(&self.files);
        // Refresh favorite flags only for rows that make it through the
        // other filters. Starring a clip shouldn't require two full scans.
        for row in &mut self.fields {
            row.favorite = None;
        }
        self.catalog = catalog;
        self.warning = None;
    }

    pub fn len(&self) -> usize {
        self.visible.len()
    }
    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }
    pub fn reverse(&mut self) {
        self.visible.reverse();
    }
    pub fn get(&self, index: usize) -> Option<&Clip> {
        let row = self.fields.get(*self.visible.get(index)?)?;
        self.files.get(row.file)
    }
    pub fn day(&self, index: usize) -> NaiveDate {
        self.fields[self.visible[index]].time.date()
    }
    pub fn game(&self, index: usize) -> Option<&str> {
        self.fields.get(*self.visible.get(index)?)?.game.as_deref()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Clip> + Clone {
        self.visible
            .iter()
            .map(|&i| &self.files[self.fields[i].file])
    }
    pub fn contains(&self, clip: &Clip) -> bool {
        self.files.contains(clip)
    }
    /// Take out deleted clips. The next scan reads the folder again anyway.
    pub fn remove(&mut self, gone: &[Clip], filter: &Filter, oldest: bool) {
        if let [clip] = gone {
            return self.replace(clip, None, filter, oldest);
        }
        let paths: HashMap<_, _> = gone.iter().map(|clip| (&clip.path, clip)).collect();
        let mut files = std::mem::take(&mut self.files);
        files.retain(|clip| paths.get(&clip.path) != Some(&clip));
        let warning = self.warning.take();
        *self = Self::new(files, std::mem::take(&mut self.catalog));
        self.warning = warning;
        self.filter(filter, oldest);
    }
    /// Whether every one of these files is still here and unchanged.
    pub fn contains_all(&self, clips: &[Clip]) -> bool {
        let files: HashMap<_, _> = self.files.iter().map(|clip| (&clip.path, clip)).collect();
        clips
            .iter()
            .all(|clip| files.get(&clip.path) == Some(&clip))
    }
    pub fn replace(&mut self, old: &Clip, new: Option<Clip>, filter: &Filter, oldest: bool) {
        let Some(index) = self.files.iter().position(|c| c == old) else {
            return;
        };
        let pos = self
            .fields
            .iter()
            .position(|row| row.file == index)
            .unwrap();
        let removed = self.catalog.usage(std::slice::from_ref(old));
        let added = self.catalog.usage(new.as_slice());
        match new {
            Some(clip) => {
                self.fields[pos] = fields(index, &clip, &self.catalog, &mut BTreeMap::new(), true);
                self.files[index] = clip;
            }
            None => {
                self.files.remove(index);
                self.fields.remove(pos);
                for row in &mut self.fields {
                    if row.file > index {
                        row.file -= 1;
                    }
                }
            }
        }
        // New catalog entries may already have moved to the renamed file.
        // Use that same snapshot for both contributions. Saturated byte
        // counts are the only case where subtraction can't recover a total.
        if self.usage.total == u64::MAX {
            self.usage = self.catalog.usage(&self.files);
        } else {
            self.usage.total = (self.usage.total - removed.total).saturating_add(added.total);
            self.usage.replay_bytes =
                (self.usage.replay_bytes - removed.replay_bytes).saturating_add(added.replay_bytes);
            self.usage.replays = self.usage.replays - removed.replays + added.replays;
            self.usage.favorites = self.usage.favorites - removed.favorites + added.favorites;
        }
        self.summarize();
        self.filter(filter, oldest);
    }
}

impl Index<usize> for Collection {
    type Output = Clip;
    fn index(&self, i: usize) -> &Clip {
        &self.files[self.fields[self.visible[i]].file]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Days, TimeZone};
    use serde_json::json;
    use std::time::SystemTime;

    fn clip(name: &str) -> Clip {
        Clip {
            path: format!("{name}.mp4").into(),
            name: name.into(),
            bytes: 25,
            modified: SystemTime::UNIX_EPOCH,
            identity: Some(
                serde_json::from_value(json!({
                    "created": 1, "device": 2, "inode": 3
                }))
                .unwrap(),
            ),
        }
    }

    // Exercise real catalog lookups without writing to the user's app data.
    fn catalog(entries: &[(&Clip, &str, &str, bool)]) -> Catalog {
        let mut files = json!({});
        for &(clip, game, recorded, favorite) in entries {
            files[clip.path.file_name().unwrap().to_str().unwrap()] = json!({
                "identity": clip.identity, "modified": clip.modified, "bytes": clip.bytes,
                "game": game, "recording_time": recorded, "favorite": favorite
            });
        }
        serde_json::from_value(json!({"version":1, "folder":"", "files":files})).unwrap()
    }

    #[test]
    fn captions_recognize_recordings_and_keep_imported_names() {
        let catalog = Catalog::default();
        assert_eq!(
            caption(&catalog, &clip("2026-12-29 19-08-33 Rocket League (1)")),
            ("Rocket League (1)".into(), Some("Dec 29".into()))
        );
        for name in [
            "🎮🎲漢字☀️遊戲.mp4",
            "Any old game name with spaces",
            "2026-13-07 12-34-56 invalid date",
            "2026-06-00 12-00-00 imported name",
            "2026-06-14 25-34-56 imported name",
            "2026-02-29 12-00-00 invalid leap day",
            "2026-01-18 13-37-60 invalid seconds",
            "2026-01-18 13-37-59 ",
            "test",
        ] {
            let file = clip(name);
            assert_eq!(caption(&catalog, &file), (name.into(), None));
            assert_eq!(game_name(&catalog, &file), None);
        }
    }

    #[test]
    fn older_recordings_join_the_game_under_its_current_title() {
        let raw = "ReadyOrNotSteam-Win64-Shipping";
        let files = [
            format!("2026-12-29 23-13-53 {raw}"),
            format!("2026-12-29 23-14-04 {raw} (2) - Trim"),
            "2026-12-30 01-02-03 Ready or Not".into(),
            "2026-12-28 21-34-42 Discord".into(),
        ]
        .map(|name| clip(&name));
        let mut data = Collection::new(files.into(), Catalog::default());
        assert_eq!(
            data.games,
            [("Discord".to_owned(), 1), ("Ready or Not".to_owned(), 3)]
        );
        let titles = data.iter().map(|c| caption(&data.catalog, c).0);
        assert_eq!(
            titles.collect::<Vec<_>>(),
            [
                "Ready or Not",
                "Ready or Not (2) - Trim",
                "Ready or Not",
                "Discord"
            ]
        );
        assert_eq!(game_name(&data.catalog, &data[1]), Some("Ready or Not"));
        // Both names find it, and the file keeps its own.
        for query in ["ready or not", "readyornotsteam"] {
            let query = query.to_owned();
            data.filter(
                &Filter {
                    query,
                    ..Default::default()
                },
                true,
            );
            assert_eq!(data.game(0), Some("Ready or Not"));
            assert!(data[0].name.ends_with(raw));
        }
        assert_eq!(data.day(0), NaiveDate::from_ymd_opt(2026, 12, 29).unwrap());
    }

    #[test]
    fn removing_many_clips_matches_removing_them_one_by_one() {
        let files: Vec<_> = (10..30)
            .map(|day| clip(&format!("2026-11-{day} 10-00-00 Game {}", day % 3)))
            .collect();
        let starred = catalog(&[(&files[4], "Game 2", "2026-11-14 10-00-00", true)]);
        let mut data = Collection::new(files.clone(), starred);
        let filter = Filter {
            query: "game".into(),
            ..Default::default()
        };
        let gone = [files[2].clone(), files[4].clone(), files[17].clone()];
        assert!(data.contains_all(&gone));
        data.remove(&gone, &filter, true);
        assert!(!data.contains_all(&gone[..1]) && data.contains_all(&files[5..9]));
        assert_eq!((data.len(), data.files.len()), (17, 17));
        assert_eq!((data.usage.total, data.usage.favorites), (17 * 25, 0));
        assert_eq!(data.games.iter().map(|(_, n)| n).sum::<usize>(), 17);
        assert_eq!(data[0], files[0]);
        // Another file at the same path stays.
        let mut other = files[0].clone();
        other.bytes += 1;
        data.remove(&[other, files[1].clone()], &filter, true);
        assert_eq!((data.len(), &data[0]), (16, &files[0]));
    }

    #[test]
    fn nested_exports_and_collisions_share_the_original_game() {
        let files = [
            "Rocket League (1) - Trim (2) - Export (3)",
            "Rocket League - Export",
            "Rocket League (999)",
            "DOOM (2016) - Trim",
            "Recording check (2) - Trim (3)",
        ]
        .map(|title| clip(&format!("2024-02-29 18-01-02 {title}")));
        let data = Collection::new(files.into(), Catalog::default());
        assert_eq!(
            data.games,
            [
                ("DOOM (2016)".to_owned(), 1),
                ("Rocket League".to_owned(), 3)
            ]
        );
        assert_eq!(
            data.dates,
            [(NaiveDate::from_ymd_opt(2024, 2, 29).unwrap(), 5)]
        );
        assert_eq!(
            caption(&data.catalog, &data[0]).0,
            "Rocket League (1) - Trim (2) - Export (3)"
        );
        assert_eq!(game_name(&data.catalog, &data[0]), Some("Rocket League"));
        assert_eq!(game_name(&data.catalog, &data[4]), None);
    }

    #[test]
    fn order_uses_recording_clock_and_local_modified_time_for_imports() {
        let older = clip("2025-04-17 08-17-31 Tarkov - Export (2)");
        let newer = clip("2025-04-17 08-17-32 Tarkov");
        let mut import = clip("My video");
        import.modified = Local
            .with_ymd_and_hms(2025, 4, 16, 12, 34, 56)
            .unwrap()
            .into();
        let files = vec![import.clone(), older.clone(), newer.clone()];
        let mut data = Collection::new(files.clone(), Catalog::default());
        assert_eq!(data.files, files);
        assert!(data.iter().eq([&newer, &older, &import]));
        assert_eq!(
            data.dates,
            [
                (NaiveDate::from_ymd_opt(2025, 4, 17).unwrap(), 2),
                (NaiveDate::from_ymd_opt(2025, 4, 16).unwrap(), 1)
            ]
        );
        data.filter(&Filter::default(), true);
        assert!(data.iter().eq([&import, &older, &newer]));
        data.replace(&older, None, &Filter::default(), true);
        assert!(data.iter().eq([&import, &newer]));
        assert_eq!(data.games, [("Tarkov".into(), 1)]);
        assert_eq!(data.dates[0].1, 1);
        assert_eq!(data.get(2), None);
    }

    #[test]
    fn rename_keeps_original_date_game_and_favorite_but_shows_the_whole_new_name() {
        let old = clip("2025-05-15 15-14-13 Risk of Rain 2 (1)");
        let renamed = clip("2023-02-14 02-14-00 ÉCLAIR 東京 🎯");
        let game = "Risk of Rain 2";
        let time = "2025-05-15 15-14-13";
        let mut data = Collection::new(vec![old.clone()], Catalog::default());
        data.set_catalog(catalog(&[(&renamed, game, time, true)]));
        let filter = Filter {
            query: "東京\t RAIN\u{2003}éclair 2025-05 🎯".into(),
            game: Some(game.into()),
            date: Date::On(NaiveDate::from_ymd_opt(2025, 5, 15).unwrap()),
            favorites: true,
        };
        data.replace(&old, Some(renamed.clone()), &filter, false);
        assert_eq!(data.get(0), Some(&renamed));
        assert_eq!(data.usage.favorites, 1);
        assert_eq!(
            caption(&data.catalog, &data[0]),
            (renamed.name.as_str().into(), Some("May 15".into()))
        );
        assert_eq!(game_name(&data.catalog, &data[0]), Some(game));
        assert_eq!(data.games, [(game.to_owned(), 1)]);
        assert_eq!(
            data.dates[0].0,
            NaiveDate::from_ymd_opt(2025, 5, 15).unwrap()
        );
        data.set_catalog(catalog(&[(&renamed, game, time, false)]));
        data.filter(&filter, false);
        assert!(data.is_empty());
        assert_eq!(data.usage.favorites, 0);
        assert!(data.contains(&renamed));
        assert!(!data.contains(&old));
        data.set_catalog(catalog(&[(&renamed, game, time, true)]));
        data.filter(&filter, false);
        assert_eq!(data.get(0), Some(&renamed));
        data.replace(&renamed, None, &filter, false);
        assert!(data.is_empty());
        assert_eq!(data.usage, Usage::default());
    }

    #[test]
    fn removal_and_replacement_keep_totals_and_drop_stale_metadata() {
        let old = clip("Named highlight");
        let mut large = clip("Large import");
        large.bytes = u64::MAX;
        let catalog = catalog(&[(&old, "Tarkov", "2025-01-15 15-00-00", true)]);
        let mut data = Collection::new(vec![large.clone(), old.clone()], catalog);
        assert_eq!(data.usage.total, u64::MAX);
        let filter = Filter::default();
        data.replace(&large, None, &filter, false);
        assert_eq!(data.usage, data.catalog.usage(&data.files));
        assert_eq!(data.usage.total, old.bytes);
        let mut other = old.clone();
        other.bytes += 1;
        data.replace(&old, Some(other), &filter, false);
        assert_eq!(data.usage, data.catalog.usage(&data.files));
        assert_eq!(data.usage.favorites, 0);
        assert!(data.games.is_empty());
        assert_eq!(
            caption(&data.catalog, &data[0]),
            ("Named highlight".into(), None)
        );
    }

    #[test]
    fn every_search_term_and_each_filter_must_match_the_same_file() {
        let a = clip("Galaxy Éclair 東京");
        let b = clip("Galaxy Éclair 東京 2");
        let c = clip("Galaxy Éclair 東京 3");
        let d = clip("Galaxy Éclair 東京 4");
        let e = clip("Galaxy Éclair 大阪");
        let game = "Rocket League";
        let time = "2025-12-31 23-59-59";
        let catalog = catalog(&[
            (&a, game, time, true),
            (&b, game, time, false),
            (&c, game, "2026-01-01 00-00-00", true),
            (&d, "Tarkov", time, true),
            (&e, game, time, true),
        ]);
        let mut data = Collection::new(vec![a.clone(), b, c, d, e], catalog);
        let mut filter = Filter {
            query: " 東京\téClAiR GALAXY  ".into(),
            game: Some(game.into()),
            date: Date::On(NaiveDate::from_ymd_opt(2025, 12, 31).unwrap()),
            favorites: true,
        };
        assert_eq!(filter.count(), 2);
        assert!(filter.active());
        data.filter(&filter, false);
        assert!(data.iter().eq([&a]));
        filter.query = " MP4 ".repeat(800);
        data.filter(&filter, false);
        assert_eq!(data.len(), 2);
        filter.query = "東京".repeat(600);
        data.filter(&filter, false);
        assert!(data.is_empty());
        data.filter(&Filter::default(), false);
        assert_eq!(data.len(), 5);
    }

    #[test]
    fn relative_dates_cover_exact_calendar_days_including_today() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 1).unwrap();
        let yesterday = today - Days::new(1);
        assert!(Date::Today.includes(today, today));
        assert!(!Date::Today.includes(yesterday, today));
        assert!(Date::Yesterday.includes(yesterday, today));
        assert!(!Date::Yesterday.includes(today, today));
        for (date, n) in [(Date::Week, 7), (Date::Month, 30)] {
            assert!(date.includes(today, today));
            assert!(date.includes(today - Days::new(n - 1), today));
            assert!(!date.includes(today - Days::new(n), today));
            assert!(!date.includes(today + Days::new(1), today));
        }
    }
}
