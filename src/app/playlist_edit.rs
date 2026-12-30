//! Changes of the user's own playlists: adding songs, removing them, and taking that back.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{self, Id, Ui};

use super::{ellipsize, order_of, toast_life, App, Dialog, Loc, OpenPlaylist, PlAction, NAME_FIELD};
use crate::model::{Entry, ItemId, Playlist, PutBack, RemovedSong, Song, Track};
use crate::net::Cmd;
use crate::ui::icons;

/// Each costs a request.
const MOST_RUNS: usize = 50;
const BUSY: &str = "Too much is going on, try again in a moment";

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Into {
    /// With this name.
    New(String),
    Existing { uuid: String, title: String },
}

pub(super) enum Songs {
    These(Vec<Song>),
    /// The selection ends when they are added.
    Selected(Vec<Song>),
    /// Loaded once the new playlist has its name.
    Of(Playlist),
}

/// What was clicked in the menu "Add to playlist".
pub(super) enum Chosen {
    New,
    Existing { uuid: String, title: String },
}

/// What the button of a message takes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Undo {
    Queue(u64),
    Playlist(u64),
}

pub(super) struct PlaylistStep {
    /// Of the command.
    pub number: u64,
    pub uuid: String,
    pub title: String,
    pub change: Change,
}

pub(super) enum Change {
    /// The songs of all `runs`, in their order. These name the songs behind them as they are after the removal.
    Removed { songs: Vec<Track>, runs: Vec<PutBack> },
    /// The way back.
    Moved { entry: Entry, before: Option<Entry> },
}

/// What the menu "Add to playlist" shows. `without`: a playlist that is not offered.
pub(super) fn add_to_playlist_menu(ui: &mut Ui, playlists: &[Playlist], without: Option<&str>) -> Option<Chosen> {
    ui.set_min_width(200.0);
    let mut chosen = ui.button(format!("{}  New playlist…", icons::PLUS)).clicked().then_some(Chosen::New);
    let mut own = playlists.iter().filter(|playlist| without != Some(playlist.uuid.as_str())).peekable();
    if own.peek().is_some() {
        ui.separator();
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for playlist in own {
                // a click does not go over to the one that takes this place
                if ui.push_id(&playlist.uuid, |ui| ui.button(ellipsize(&playlist.title, 32))).inner.clicked() {
                    chosen = Some(Chosen::Existing { uuid: playlist.uuid.clone(), title: playlist.title.clone() });
                }
            }
        });
    }
    if chosen.is_some() {
        ui.close_menu();
    }
    chosen
}

impl App {
    /// Whether playlists can be changed now. If not, it says why.
    pub(super) fn can_change_playlists(&mut self) -> bool {
        if self.offline {
            self.toast("You're offline: playlists can't be changed now".into());
        }
        !self.offline
    }

    /// Asks for the name of a new playlist with these songs. `text` is what the field has at first, to be typed over.
    pub(super) fn ask_for_new_playlist(&mut self, text: String, songs: Songs) {
        if !self.can_change_playlists() {
            return;
        }
        if let Some(ctx) = &self.egui_ctx {
            let mut state = TextEditState::default();
            state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
            state.store(ctx, Id::new(NAME_FIELD));
        }
        self.dialog = Some(Dialog::NewWith { text, songs });
    }

    pub(super) fn create_with(&mut self, title: String, songs: Songs) {
        match songs {
            Songs::These(songs) => {
                self.add_songs(songs, Into::New(title));
            }
            Songs::Selected(songs) => {
                if self.add_songs(songs, Into::New(title)) {
                    self.end_selection();
                }
            }
            Songs::Of(list) => self.apply_pl_action(list, PlAction::AddTo(Into::New(title))),
        }
    }

    /// The answer is whether they are on their way.
    pub(super) fn add_songs(&mut self, mut songs: Vec<Song>, into: Into) -> bool {
        // each once: TIDAL skips the second, and the message counts what is sent
        let mut seen = HashSet::new();
        songs.retain(|song| seen.insert(*song));
        if songs.is_empty() || !self.can_change_playlists() {
            return false;
        }
        let is_new = matches!(into, Into::New(_));
        let is_sent = self.send_change(match into {
            Into::New(title) => Cmd::ImportCreate { title, songs },
            Into::Existing { uuid, title } => Cmd::AddToPlaylist { uuid, title, songs },
        });
        if !is_sent {
            self.toast(BUSY.into());
        } else if is_new {
            self.toast("Creating playlist…".into());
        }
        is_sent
    }

    /// Takes the songs at these places out of the open playlist, one of the user's own: here at once, then on TIDAL.
    /// The answer is whether they go.
    pub(super) fn remove_from_playlist(&mut self, places: &[usize]) -> bool {
        if !self.can_change_playlists() {
            return false;
        }
        let Some(open) = &self.open_playlist else { return false };
        let mut goes = vec![false; open.tracks.len()];
        for place in places {
            if let Some(goes) = goes.get_mut(*place) {
                *goes = true;
            }
        }
        let (mut left, mut songs, mut runs) = (Vec::with_capacity(goes.len()), Vec::new(), Vec::new());
        let mut run = Vec::new();
        for (song, goes) in open.tracks.iter().zip(goes) {
            if goes {
                run.push(RemovedSong::from(song));
                songs.push(song.clone());
                continue;
            }
            if !run.is_empty() {
                runs.push(PutBack { before: Some(song.into()), songs: std::mem::take(&mut run) });
            }
            left.push(song.clone());
        }
        if !run.is_empty() {
            runs.push(PutBack { before: None, songs: run });
        }
        if songs.is_empty() {
            return false;
        }
        let (uuid, title, order) = (open.uuid.clone(), open.title.clone(), order_of(&open.tracks));
        let entries = songs.iter().map(Entry::from).collect();
        if !self.send_change(Cmd::RemoveFromPlaylist { uuid: uuid.clone(), title: title.clone(), entries, order }) {
            self.toast(BUSY.into());
            return false;
        }
        if let Some(open) = &mut self.open_playlist {
            open.tracks = Arc::new(left);
        }
        self.selection_follows();
        if runs.len() <= MOST_RUNS {
            self.keep_step(uuid, title, Change::Removed { songs, runs });
        }
        true
    }

    /// The song at place `from` of the open playlist, one of the user's own, goes to place `to`: here at once, then on
    /// TIDAL.
    pub(super) fn move_in_playlist(&mut self, from: usize, to: usize) {
        if !self.can_change_playlists() {
            return;
        }
        let Some(open) = self.open_playlist.as_ref().filter(|open| from != to && from.max(to) < open.tracks.len()) else { return };
        let mut tracks = open.tracks.to_vec();
        let way_back = tracks.get(from + 1).map(Entry::from);
        let song = tracks.remove(from);
        let (entry, before) = (Entry::from(&song), tracks.get(to).map(Entry::from));
        tracks.insert(to, song);
        // without an id, TIDAL could take another copy of the song
        let is_known = |entry: &Entry| entry.item_id.is_some();
        if !is_known(&entry) || !before.as_ref().is_none_or(is_known) {
            return;
        }
        let (uuid, title, order) = (open.uuid.clone(), open.title.clone(), order_of(&open.tracks));
        if !self.send_change(Cmd::MoveInPlaylist { uuid: uuid.clone(), title: title.clone(), entries: vec![entry.clone()], before, order }) {
            self.toast(BUSY.into());
            return;
        }
        if let Some(open) = &mut self.open_playlist {
            open.tracks = Arc::new(tracks);
        }
        if way_back.as_ref().is_none_or(is_known) {
            self.keep_step(uuid, title, Change::Moved { entry, before: way_back });
        }
    }

    /// Right after the command that makes the change was sent.
    fn keep_step(&mut self, uuid: String, title: String, change: Change) {
        self.playlist_step = Some(PlaylistStep { number: self.net.sent(), uuid, title, change });
    }

    /// TIDAL has made the change with this number.
    pub(super) fn toast_change(&mut self, message: String, number: u64) {
        self.toast(message);
        self.toast_undoes = self.playlist_step.as_ref().filter(|step| step.number == number).map(|step| Undo::Playlist(step.number));
    }

    /// Takes back what the button of the message says, or what Ctrl+Z means.
    pub(super) fn undo(&mut self) {
        if !self.undo_playlist() {
            self.undo_queue();
        }
    }

    /// Takes back the change of a playlist that a message offers to. The answer is whether there is such a message.
    pub(super) fn undo_playlist(&mut self) -> bool {
        // no frame has taken an old message away while the window was hidden
        let is_shown = self.toast.as_ref().is_some_and(|(text, at)| at.elapsed().as_secs_f32() <= toast_life(text, true));
        let offered = self.toast_undoes.filter(|_| is_shown);
        let Some(step) = self.playlist_step.take_if(|step| offered == Some(Undo::Playlist(step.number))) else { return false };
        if !self.can_change_playlists() {
            (self.playlist_step, self.toast_undoes) = (Some(step), offered);
            return true;
        }
        let page = self.open_playlist.as_ref().filter(|open| open.uuid == step.uuid).map(|open| open.tracks.clone());
        let order = page.as_ref().map(|page| order_of(page)).unwrap_or_default();
        let (uuid, title) = (step.uuid.clone(), step.title.clone());
        let is_sent = self.send_change(match &step.change {
            Change::Removed { runs, .. } => Cmd::PutBack { uuid, title, runs: runs.clone(), order },
            Change::Moved { entry, before } => Cmd::MoveInPlaylist { uuid, title, entries: vec![entry.clone()], before: before.clone(), order },
        });
        if !is_sent {
            self.toast(BUSY.into());
            (self.playlist_step, self.toast_undoes) = (Some(step), offered);
            return true;
        }
        (self.toast, self.toast_undoes) = (None, None);
        if let (Some(page), Some(open)) = (page, &mut self.open_playlist) {
            // songs that are still to come come with what goes back
            if !open.loading || !page.is_empty() {
                // rows that make room for one song need no new place, and that song would take the page along
                let is_move = matches!(step.change, Change::Moved { .. });
                open.tracks = Arc::new(step.change.undone(&page));
                if !is_move {
                    self.keep_place(&page);
                }
            }
        }
        true
    }

    /// Songs that were put back have new ids now, by the old ones.
    pub(super) fn ids_changed(&mut self, uuid: &str, ids: &HashMap<ItemId, ItemId>) {
        let change = |id: &mut Option<ItemId>| {
            if let Some(new) = id.as_ref().and_then(|id| ids.get(id)) {
                *id = Some(new.clone());
            }
        };
        let change_page = |open: &mut OpenPlaylist| {
            let is_old = |song: &Track| song.item_id.as_ref().is_some_and(|id| ids.contains_key(id));
            if open.uuid == uuid && open.tracks.iter().any(is_old) {
                Arc::make_mut(&mut open.tracks).iter_mut().for_each(|song| change(&mut song.item_id));
            }
        };
        self.open_playlist.iter_mut().for_each(change_page);
        self.selection.iter_mut().for_each(|selection| selection.rename(uuid, ids));
        let of_jam = self.jam.iter_mut().flat_map(|jam| jam.saved.songs_mut());
        let songs = self.current.iter_mut().chain(&mut self.queue).chain(self.queue_steps.songs_mut()).chain(of_jam);
        songs.for_each(|song| change(&mut song.item_id));
        self.sought.iter_mut().for_each(|sought| change(&mut sought.entry.item_id));
        for loc in self.history.iter_mut().chain(&mut self.forward_history) {
            if let Loc::Playlist(open) = loc {
                change_page(open);
            }
        }
        match self.playlist_step.as_mut().filter(|step| step.uuid == uuid).map(|step| &mut step.change) {
            Some(Change::Removed { songs, runs }) => {
                songs.iter_mut().for_each(|song| change(&mut song.item_id));
                for run in runs {
                    let songs = run.songs.iter_mut().map(|song| &mut song.entry);
                    songs.chain(&mut run.before).for_each(|entry| change(&mut entry.item_id));
                }
            }
            Some(Change::Moved { entry, before }) => {
                change(&mut entry.item_id);
                before.iter_mut().for_each(|entry| change(&mut entry.item_id));
            }
            None => {}
        }
    }
}

impl Change {
    /// The songs of the page without this change. As at TIDAL, what has lost the song behind it goes to the end.
    fn undone(self, page: &[Track]) -> Vec<Track> {
        let (back, runs): (Vec<Track>, Vec<(Option<Entry>, usize)>) = match self {
            Self::Removed { songs, runs } => (songs, runs.into_iter().map(|run| (run.before, run.songs.len())).collect()),
            Self::Moved { entry, before } => {
                let song = page.iter().find(|song| Entry::from(*song) == entry).cloned();
                (song.into_iter().collect(), vec![(before, 1)])
            }
        };
        let goes: HashSet<Entry> = back.iter().map(Entry::from).collect();
        let mut back = back.into_iter();
        let mut runs: Vec<_> = runs.into_iter().map(|(before, count)| (before, back.by_ref().take(count).collect::<Vec<_>>())).collect();
        let places: HashMap<Entry, usize> = runs.iter().enumerate().filter_map(|(n, (before, _))| Some((before.clone()?, n))).collect();
        let mut songs = Vec::with_capacity(page.len() + goes.len());
        for song in page {
            let entry = Entry::from(song);
            // a page from before the change still has it
            if goes.contains(&entry) {
                continue;
            }
            if let Some(run) = places.get(&entry) {
                songs.append(&mut runs[*run].1);
            }
            songs.push(song.clone());
        }
        songs.extend(runs.into_iter().flat_map(|(_, back)| back));
        songs
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{vec2, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};

    use crate::app::pieces::tests::{flood, only, WINDOW};
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::View;
    use crate::download::store::Collection;
    use crate::model::{ArtistPage, Playlist, Track};
    use crate::net::{Cmd, Ev};
    use crate::ui::icons;

    const OFFLINE: &str = "You're offline: playlists can't be changed now";
    const NEW: &str = "New playlist…";

    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..8 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// Clicks the topmost text with `label` in it.
    #[track_caller]
    fn choose(test: &mut TestApp, label: &str) -> Drawn {
        let place = settled(test).containing(label).last().unwrap_or_else(|| panic!("there is no \"{label}\"")).center();
        test.click(place);
        settled(test)
    }

    /// Opens "Add to playlist" in the menu of the last thing with this name.
    #[track_caller]
    fn opens_menu_of(test: &mut TestApp, name: &str) -> Drawn {
        let place = settled(test).texts(name).last().unwrap_or_else(|| panic!("there is no \"{name}\"")).center();
        test.press(place, PointerButton::Secondary);
        point_at(test, "Add to playlist")
    }

    /// Opens a menu in a menu.
    #[track_caller]
    fn point_at(test: &mut TestApp, label: &str) -> Drawn {
        let place = settled(test).containing(label).last().unwrap_or_else(|| panic!("there is no \"{label}\"")).center();
        test.frame(vec![Event::PointerMoved(place)]);
        settled(test)
    }

    fn types(test: &mut TestApp, name: &str) {
        test.frame(vec![Event::Text(name.into())]);
        settled(test);
    }

    fn key(test: &mut TestApp, key: Key) {
        test.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        settled(test);
    }

    /// Where songs were sent to, and which. A new playlist has no id.
    fn sent(test: &mut TestApp) -> Vec<(Option<String>, String, Vec<u64>)> {
        let ids = |songs: Vec<crate::model::Song>| songs.iter().map(|song| song.id).collect();
        let sent = std::iter::from_fn(|| test.commands.try_recv().ok());
        sent.filter_map(|cmd| match cmd {
            Cmd::ImportCreate { title, songs } => Some((None, title, ids(songs))),
            Cmd::AddToPlaylist { uuid, title, songs } => Some((Some(uuid), title, ids(songs))),
            _ => None,
        })
        .collect()
    }

    fn created(name: &str, ids: &[u64]) -> Vec<(Option<String>, String, Vec<u64>)> {
        vec![(None, name.into(), ids.to_vec())]
    }

    fn added(name: &str, ids: &[u64]) -> Vec<(Option<String>, String, Vec<u64>)> {
        vec![(Some(name.into()), name.into(), ids.to_vec())]
    }

    fn message(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    /// The page of an artist with the albums of the songs 1 to 3.
    fn albums() -> TestApp {
        let mut test = TestApp::new(WINDOW);
        let albums = (1..=3).filter_map(|id| crate::app::album_of(&song(id))).collect();
        test.app.view = View::Artist;
        test.app.current_artist = Some(7);
        test.app.artist_pages.insert(7, ArtistPage { albums, done: true, ..Default::default() }, 1);
        test
    }

    /// The songs of "Album 2".
    fn arrive(test: &mut TestApp, tracks: Vec<Track>) {
        test.events.send(Ev::PlaylistTracks { uuid: "album:22".into(), tracks, stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX }).unwrap();
        settled(test);
    }

    #[test]
    fn a_new_playlist_starts_with_the_song() {
        let mut row = TestApp::new(WINDOW);
        row.open_songs(5);
        opens_menu_of(&mut row, "Song 4");
        let mut queue = TestApp::new(WINDOW);
        queue.app.queue_open = true;
        opens_menu_of(&mut queue, "Song 4");
        let mut player = TestApp::new(vec2(300.0, 500.0));
        player.app.now_open = true;
        choose(&mut player, icons::DOTS_THREE);
        point_at(&mut player, "  Song");
        point_at(&mut player, "Add to playlist");
        for (place, mut test, id) in [("row", row, 4), ("queue", queue, 4), ("player", player, 2)] {
            choose(&mut test, NEW);
            assert!(settled(&mut test).contains("Playlist name"), "{place}: nothing is typed yet");
            types(&mut test, "  Mine ");
            assert_eq!(sent(&mut test), [], "{place}: not before it has a name");
            choose(&mut test, "Create");
            assert_eq!(sent(&mut test), created("Mine", &[id]), "{place}");
            assert_eq!(message(&test), "Creating playlist…", "{place}");
            assert!(test.app.dialog.is_none());
        }
    }

    #[test]
    fn a_song_goes_into_a_playlist_that_is_there() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(5);
        test.songs()[3].is_video = true;
        opens_menu_of(&mut test, "Song 4");
        choose(&mut test, "Evening");
        let cmd = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| if let Cmd::AddToPlaylist { uuid, songs, .. } = cmd { Some((uuid, songs)) } else { None });
        assert_eq!(cmd, Some(("Evening".into(), vec![crate::model::Song { id: 4, is_video: true }])));
        assert!(!settled(&mut test).contains(NEW), "the menu is closed");
    }

    #[test]
    fn a_whole_album_goes_into_a_playlist() {
        let songs = || [5, 6, 5, 7].map(song).to_vec();
        for is_known in [true, false] {
            for is_new in [false, true] {
                let case = format!("known: {is_known}, new: {is_new}");
                let mut test = albums();
                if is_known {
                    test.app.downloads.sign_in(1);
                    test.app.downloads.keep(Collection { kind: "album".into(), id: "album:22".into(), title: "Album 2".into(), cover: None, tracks: songs() });
                }
                opens_menu_of(&mut test, "Album 2");
                choose(&mut test, if is_new { NEW } else { "Evening" });
                if is_new {
                    assert_eq!(sent(&mut test), [], "{case}");
                    choose(&mut test, "Create");
                }
                if !is_known {
                    let asked = std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::LoadPlaylist { uuid } if uuid == "album:22"));
                    assert_eq!(asked.count(), 1, "{case}");
                    arrive(&mut test, songs());
                }
                let wanted = if is_new { created("Album 2", &[5, 6, 7]) } else { added("Evening", &[5, 6, 7]) };
                assert_eq!(sent(&mut test), wanted, "{case}");
                arrive(&mut test, songs());
                assert_eq!(sent(&mut test), [], "{case}: only once");
            }
        }
    }

    #[test]
    fn a_list_that_is_still_loaded_is_told() {
        for into in ["Evening", NEW] {
            let mut test = albums();
            opens_menu_of(&mut test, "Album 2");
            choose(&mut test, into);
            if into == NEW {
                assert_eq!(message(&test), "");
                choose(&mut test, "Create");
            }
            assert_eq!(message(&test), "Loading “Album 2”…", "{into}");
            arrive(&mut test, vec![song(5)]);
            assert_eq!(message(&test), if into == NEW { "Creating playlist…" } else { "Loading “Album 2”…" });
        }
    }

    #[test]
    fn a_deleted_playlist_gets_no_songs_that_were_on_their_way() {
        let mut test = albums();
        for into in ["Evening", "Morning"] {
            opens_menu_of(&mut test, "Album 2");
            choose(&mut test, into);
        }
        test.app.delete_playlist("Evening".into());
        arrive(&mut test, vec![song(5)]);
        assert_eq!(sent(&mut test), added("Morning", &[5]));
    }

    #[test]
    fn typing_replaces_the_name_of_the_list() {
        let mut test = albums();
        test.app.downloads.sign_in(1);
        test.app.downloads.keep(Collection { kind: "album".into(), id: "album:22".into(), title: "Album 2".into(), cover: None, tracks: vec![song(5)] });
        for name in ["Mine", "Ours"] {
            opens_menu_of(&mut test, "Album 2");
            choose(&mut test, NEW);
            types(&mut test, &name[..1]);
            types(&mut test, &name[1..]);
            key(&mut test, Key::Enter);
            assert_eq!(sent(&mut test), created(name, &[5]));
        }
    }

    #[test]
    fn a_playlist_is_not_offered_itself() {
        let names = |drawn: &Drawn| ["Morning", "Evening"].map(|name| drawn.texts(name).len());
        let mut list = flood(WINDOW);
        let [morning, evening] = names(&settled(&mut list));
        assert_eq!(names(&opens_menu_of(&mut list, "Evening")), [morning + 1, evening]);
        let mut row = flood(WINDOW);
        row.open_songs(5);
        let [morning, evening] = names(&settled(&mut row));
        assert_eq!(names(&opens_menu_of(&mut row, "Song 4")), [morning, evening + 1]);
    }

    #[test]
    fn an_artist_is_not_added() {
        let mut test = TestApp::new(WINDOW);
        let artist = |id| Playlist { uuid: format!("artist:{id}"), title: format!("Band {id}"), ..Default::default() };
        test.app.home = vec![("Artists".into(), vec![artist(1)])];
        let place = settled(&mut test).texts("Band 1")[0].center();
        test.press(place, PointerButton::Secondary);
        let drawn = settled(&mut test);
        assert!(drawn.contains("Add to queue") && !drawn.contains("Add to playlist"));
    }

    #[test]
    fn without_own_playlists_there_is_still_a_new_one() {
        let mut test = albums();
        test.app.playlists.clear();
        opens_menu_of(&mut test, "Album 2");
        choose(&mut test, NEW);
        assert!(test.app.dialog.is_some());
    }

    #[test]
    fn a_name_is_needed() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(5);
        opens_menu_of(&mut test, "Song 4");
        choose(&mut test, NEW);
        types(&mut test, "   ");
        choose(&mut test, "Create");
        key(&mut test, Key::Enter);
        assert_eq!(sent(&mut test), []);
        assert!(test.app.dialog.is_some());
    }

    #[test]
    fn escape_creates_nothing() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(5);
        opens_menu_of(&mut test, "Song 4");
        choose(&mut test, NEW);
        types(&mut test, "Mine");
        assert!(test.app.dialog.is_some());
        key(&mut test, Key::Escape);
        assert!(test.app.dialog.is_none());
        assert_eq!(sent(&mut test), []);
        assert!(test.app.open_playlist.is_some(), "the page stays");
    }

    #[test]
    fn offline_nothing_is_sent() {
        let row = || {
            let mut test = TestApp::new(WINDOW);
            test.open_songs(5);
            test
        };
        for (mut test, of, into) in [(row(), "Song 4", "Evening"), (row(), "Song 4", NEW), (albums(), "Album 2", "Evening"), (albums(), "Album 2", NEW)] {
            test.app.offline = true;
            while test.commands.try_recv().is_ok() {}
            opens_menu_of(&mut test, of);
            choose(&mut test, into);
            assert_eq!(message(&test), OFFLINE, "{of} into {into}");
            assert!(test.app.dialog.is_none() && test.app.pending.is_empty(), "{of} into {into}");
            assert_eq!(sent(&mut test), []);
        }
        // the connection goes while the name is typed
        for (mut test, of) in [(row(), "Song 4"), (albums(), "Album 2")] {
            opens_menu_of(&mut test, of);
            choose(&mut test, NEW);
            types(&mut test, "Mine");
            test.app.offline = true;
            choose(&mut test, "Create");
            assert_eq!(message(&test), OFFLINE, "{of}");
            assert!(test.app.pending.is_empty());
            assert_eq!(sent(&mut test), []);
        }
    }

    #[test]
    fn a_click_does_not_go_over_to_another_playlist() {
        let mut test = TestApp::new(WINDOW);
        test.app.queue_open = true;
        let drawn = opens_menu_of(&mut test, "Song 4");
        let pos = drawn.texts("Evening").last().unwrap().center();
        let press = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(pos)]);
        test.frame(vec![press(true)]);
        test.app.playlists.insert(0, Playlist { uuid: "New".into(), title: "New".into(), ..Default::default() });
        test.frame(vec![press(false)]);
        settled(&mut test);
        assert_eq!(sent(&mut test), []);
    }

    /// Also with more playlists than a small window has room for, and with the last of them in view.
    #[test]
    fn the_menu_stays_in_the_window() {
        for window in [WINDOW, vec2(480.0, 300.0)] {
            for mut test in [TestApp::new(window), flood(window)] {
                test.app.playlists = (0..60).map(|n| Playlist { uuid: format!("list {n}"), title: format!("List {n}"), ..Default::default() }).collect();
                test.open_songs(30);
                settled(&mut test);
                let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -500.0), modifiers: Modifiers::NONE };
                test.frame(vec![Event::PointerMoved(window.to_pos2() / 2.0), wheel]);
                let drawn = settled(&mut test);
                let row = (3..=30).rev().map(|n| format!("Song {n}")).find(|name| !drawn.texts(name).is_empty()).expect("a row in view");
                let drawn = opens_menu_of(&mut test, &row);
                let is_seen = |drawn: &Drawn, text: &str| drawn.containing(text).last().is_some_and(|place| Rect::from_min_size(Pos2::ZERO, window).contains_rect(*place));
                let at = drawn.containing(NEW).last().expect("the new one").center();
                assert!(is_seen(&drawn, NEW) && is_seen(&drawn, "List 0"), "{window:?}");
                for _ in 0..60 {
                    let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -100.0), modifiers: Modifiers::NONE };
                    test.frame(vec![Event::PointerMoved(at + vec2(0.0, 50.0)), wheel]);
                }
                let drawn = settled(&mut test);
                assert!(is_seen(&drawn, NEW) && is_seen(&drawn, "List 59"), "{window:?}: {:?}", drawn.containing("List 59"));
            }
        }
    }

    #[test]
    fn the_page_says_how_long_it_lasts() {
        let mut test = TestApp::new(WINDOW);
        test.open_songs(30);
        only(&settled(&mut test), "30 tracks · 1 h 40 min");
        test.app.list_filter = "song 2".into();
        only(&settled(&mut test), "12 of 30 tracks · 40 min");
        test.app.list_filter = "nothing".into();
        only(&settled(&mut test), "0 of 30 tracks");
        test.app.list_filter.clear();
        test.open_songs(0);
        only(&settled(&mut test), "0 tracks");
        test.app.open_playlist.as_mut().unwrap().loading = true;
        only(&settled(&mut test), "0 tracks");
    }
}

#[cfg(test)]
pub(super) mod undo_tests {
    use std::time::Duration;

    use eframe::egui::{vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2};

    use super::*;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{ListSort, Loc};
    use crate::net::change_tests::net_at;
    use crate::net::Ev;
    use crate::tidal::test_server::serve_playlist;

    const WINDOW: Vec2 = vec2(1440.0, 900.0);
    const GONE: &str = "Removed from “Morning”";

    /// The playlist "Morning" as TIDAL has it, each entry with its song and its id.
    #[derive(Default)]
    pub struct There {
        pub list: Vec<(u64, String)>,
        made: usize,
        new_ids: HashMap<String, String>,
    }

    impl There {
        pub fn with(ids: &[u64]) -> Self {
            Self { list: ids.iter().enumerate().map(|(n, id)| (*id, format!("entry {n}"))).collect(), ..Default::default() }
        }

        fn place(&self, entry: &Entry) -> Option<usize> {
            let mut id = entry.item_id.as_deref().expect("changes name entries");
            while let Some(new) = self.new_ids.get(id) {
                id = new;
            }
            self.list.iter().position(|(track_id, there)| *track_id == entry.track_id && there == id)
        }

        fn make(&mut self, cmd: Cmd, number: u64) -> Ev {
            match cmd {
                Cmd::RemoveFromPlaylist { uuid, title, entries, .. } => {
                    for entry in &entries {
                        if let Some(place) = self.place(entry) {
                            self.list.remove(place);
                        }
                    }
                    Ev::Removed { uuid, title, entries, number }
                }
                Cmd::PutBack { uuid, runs, .. } => {
                    let (mut ids, mut end) = (Vec::new(), None::<String>);
                    for run in runs.iter().rev() {
                        let follows = run.before.as_ref().and_then(|entry| self.place(entry));
                        let first_at_end = || self.list.iter().position(|(_, id)| Some(id) == end.as_ref()).unwrap_or(self.list.len());
                        let at = follows.unwrap_or_else(first_at_end);
                        for (n, song) in run.songs.iter().enumerate() {
                            self.made += 1;
                            let (old, new) = (song.entry.item_id.clone().unwrap(), format!("new {}", self.made));
                            self.list.insert(at + n, (song.entry.track_id, new.clone()));
                            self.new_ids.insert(old.to_string(), new.clone());
                            ids.push((old, ItemId::from(new)));
                        }
                        if follows.is_none() {
                            end = self.list.get(at).map(|(_, id)| id.clone());
                        }
                    }
                    Ev::PutBack { uuid, ids }
                }
                Cmd::MoveInPlaylist { title, entries, before, .. } => {
                    for entry in &entries {
                        let song = self.list.remove(self.place(entry).unwrap());
                        let at = before.as_ref().and_then(|entry| self.place(entry)).unwrap_or(self.list.len());
                        self.list.insert(at, song);
                    }
                    Ev::Moved { title, number }
                }
                _ => panic!("another command"),
            }
        }

        fn ids(&self) -> Vec<u64> {
            self.list.iter().map(|(id, _)| *id).collect()
        }

        pub fn tracks(&self) -> Vec<Track> {
            self.list.iter().map(|(id, item)| Track { item_id: Some(item.as_str().into()), ..song(*id) }).collect()
        }
    }

    /// The page of "Morning" with these songs, and what TIDAL has.
    fn with(ids: &[u64]) -> (TestApp, There) {
        let mut test = TestApp::new(WINDOW);
        let there = There::with(ids);
        test.open_songs(0);
        *test.songs() = there.tracks();
        (test, there)
    }

    pub fn changes(test: &mut TestApp) -> Vec<Cmd> {
        std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| cmd.changed_playlist().is_some()).collect()
    }

    /// TIDAL makes the change that was sent last and answers.
    #[track_caller]
    pub fn answer(test: &mut TestApp, there: &mut There) {
        let mut sent = changes(test);
        assert_eq!(sent.len(), 1, "one change");
        let event = there.make(sent.remove(0), test.app.net.sent());
        tell(test, event);
    }

    pub fn tell(test: &mut TestApp, event: Ev) {
        test.events.send(event).unwrap();
        test.app.handle_net_events();
    }

    fn remove(test: &mut TestApp, there: &mut There, places: &[usize]) {
        test.app.remove_from_playlist(places);
        answer(test, there);
    }

    pub fn page(test: &TestApp) -> Vec<(u64, String)> {
        let open = test.app.open_playlist.as_ref().unwrap();
        open.tracks.iter().map(|song| (song.id, song.item_id.as_ref().map(ToString::to_string).unwrap_or_default())).collect()
    }

    pub fn page_ids(test: &TestApp) -> Vec<u64> {
        page(test).into_iter().map(|(id, _)| id).collect()
    }

    pub fn message(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    fn ages(test: &mut TestApp, seconds: f32) -> Drawn {
        let at = &mut test.app.toast.as_mut().expect("a message").1;
        *at = at.checked_sub(Duration::from_secs_f32(seconds)).unwrap();
        test.frame(vec![]);
        test.frame(vec![])
    }

    fn button(test: &mut TestApp) -> Option<Rect> {
        ages(test, 0.5).texts("Undo").first().copied()
    }

    pub fn presses_undo(test: &mut TestApp) {
        for pressed in [true, false] {
            test.frame(vec![Event::Key { key: Key::Z, physical_key: None, pressed, repeat: false, modifiers: Modifiers::COMMAND }]);
        }
    }

    #[track_caller]
    fn choose(test: &mut TestApp, label: &str, button: PointerButton) {
        (0..8).for_each(|_| drop(test.frame(vec![])));
        let place = test.frame(vec![]).containing(label).last().unwrap_or_else(|| panic!("there is no \"{label}\"")).center();
        test.press(place, button);
    }

    #[test]
    fn a_removal_right_before_the_end_reaches_tidal() {
        let is_old = std::sync::atomic::AtomicBool::new(true);
        // the sign-in runs out with it
        let (address, _, held) = serve_playlist(&[1, 2, 3], move |line, _| (line.starts_with("DELETE") && is_old.swap(false, std::sync::atomic::Ordering::Relaxed)).then_some(401));
        let (mut test, _) = with(&[1, 2, 3]);
        let open = test.app.open_playlist.as_mut().unwrap();
        open.uuid = "p".into();
        for (n, song) in Arc::make_mut(&mut open.tracks).iter_mut().enumerate() {
            song.item_id = Some(format!("e{}", n + 1).as_str().into());
        }
        test.app.net = net_at(&address);
        assert!(test.app.remove_from_playlist(&[1]));
        test.app.finish();
        assert_eq!(held.lock().unwrap().tracks(), [1, 3]);
        assert_eq!(test.app.cfg.access_token, "new");
    }

    #[test]
    fn a_playlist_deleted_right_before_the_end_leaves_nothing() {
        let (address, _, _) = serve_playlist(&[1], |line, _| line.starts_with("DELETE").then_some(200));
        let (mut test, _) = with(&[1]);
        test.app.downloads.keep(crate::download::store::Collection { kind: "playlist".into(), id: "p".into(), title: "P".into(), cover: None, tracks: vec![song(1)] });
        test.app.set_mixes("p", true);
        test.app.net = net_at(&address);
        test.app.delete_playlist("p".into());
        test.app.finish();
        assert!(test.app.cfg.mix_lists.is_empty());
        assert!(test.app.downloads.collection("playlist", "p").is_none());
    }

    #[test]
    fn the_app_starts_again_only_after_the_last_change() {
        let (address, _, held) = serve_playlist(&[1, 2], |line, _| {
            if line.starts_with("DELETE") {
                std::thread::sleep(Duration::from_millis(300));
            }
            None
        });
        let (mut test, _) = with(&[1, 2]);
        test.app.net = net_at(&address);
        assert!(test.app.net.send(Cmd::RemoveFromPlaylist { uuid: "p".into(), title: "P".into(), entries: vec![Entry { track_id: 1, item_id: Some("e1".into()) }], order: Default::default() }));
        let (starts, started) = std::sync::mpsc::channel();
        test.app.successor = Some(Box::new(move || starts.send(held.lock().unwrap().tracks()).unwrap()));
        test.app.finish();
        test.app.finish();
        assert_eq!(started.try_iter().collect::<Vec<_>>(), [[2]]);
    }

    #[test]
    fn restart_after_an_update_waits_for_the_end() {
        let mut test = TestApp::new(WINDOW);
        test.app.update.available = Some(crate::update::Release { version: "9.9.9".into(), notes: String::new(), page: String::new(), asset: None });
        test.app.update.status = crate::app::UpdateStatus::Installed;
        (test.app.settings_open, test.app.settings_tab) = (true, crate::app::SettingsTab::System);
        test.frame(vec![]);
        let wheel = Event::MouseWheel { unit: eframe::egui::MouseWheelUnit::Point, delta: vec2(0.0, -5000.0), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(Pos2::new(900.0, 450.0)), wheel]);
        for _ in 0..40 {
            test.frame(vec![]);
        }
        let button = test.frame(vec![]).texts("Restart now")[0].center();
        test.click(button);
        assert!(test.app.quitting() && test.app.successor.is_some());
    }

    #[test]
    fn a_removed_song_comes_back() {
        for by_key in [false, true] {
            for window in [WINDOW, vec2(480.0, 300.0)] {
                let (mut test, mut there) = with(&[1, 2, 3, 4]);
                test.window = window;
                if window == WINDOW {
                    test.app.playlists[0].creator = None;
                    choose(&mut test, "Song 3", PointerButton::Secondary);
                    choose(&mut test, "Remove from this playlist", PointerButton::Primary);
                } else {
                    test.app.remove_from_playlist(&[2]);
                }
                assert_eq!(page_ids(&test), [1, 2, 4]);
                answer(&mut test, &mut there);
                assert_eq!((there.ids(), message(&test)), (vec![1, 2, 4], GONE));
                let place = button(&mut test).expect("a button");
                assert!(Rect::from_min_size(Pos2::ZERO, window).contains_rect(place), "{window:?}: {place:?}");
                if by_key {
                    presses_undo(&mut test);
                } else {
                    test.click(place.center());
                }
                assert_eq!((page_ids(&test), message(&test)), (vec![1, 2, 3, 4], ""), "at once");
                let sent = changes(&mut test);
                let [Cmd::PutBack { uuid, title, runs, order }] = &sent[..] else { panic!("{} changes", sent.len()) };
                assert_eq!((uuid.as_str(), title.as_str()), ("Morning", "Morning"));
                assert_eq!(order.concat(), "entry 0entry 1entry 3", "the page before the songs are back");
                let entry = |id, item: &str| Entry { track_id: id, item_id: Some(item.into()) };
                assert_eq!((runs.len(), &runs[0].before, &runs[0].songs[0].entry), (1, &Some(entry(4, "entry 3")), &entry(3, "entry 2")));
                let number = test.app.net.sent();
                let event = there.make(sent.into_iter().next().unwrap(), number);
                tell(&mut test, event);
                assert_eq!(page(&test), there.list, "with the new ids");
                presses_undo(&mut test);
                assert!(changes(&mut test).is_empty(), "once");
            }
        }
    }

    #[test]
    fn each_place_is_found_again() {
        let cases: [(&str, &[usize]); 10] = [
            ("the first", &[0]),
            ("one", &[2]),
            ("neighbours", &[1, 2, 3]),
            ("scattered ones", &[0, 2, 3, 5]),
            ("in any order, one named twice", &[5, 0, 2, 0]),
            ("the last one", &[6]),
            ("the last ones and one", &[1, 5, 6]),
            ("the second copy", &[4]),
            ("both copies", &[1, 4]),
            ("all", &[0, 1, 2, 3, 4, 5, 6]),
        ];
        for (what, places) in cases {
            let (mut test, mut there) = with(&[1, 2, 3, 4, 2, 5, 6]);
            let before = there.list.clone();
            remove(&mut test, &mut there, places);
            let left: Vec<_> = before.iter().enumerate().filter(|(place, _)| !places.contains(place)).map(|(_, song)| song.clone()).collect();
            assert_eq!((&there.list, page(&test)), (&left, left.clone()), "{what}");
            assert!(test.app.undo_playlist(), "{what}");
            assert_eq!(page(&test), before, "{what}: at once, under the old ids");
            answer(&mut test, &mut there);
            assert_eq!(there.ids(), [1, 2, 3, 4, 2, 5, 6], "{what}");
            assert_eq!(page(&test), there.list, "{what}");
        }
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, count: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as usize % count
        }
    }

    /// In half of the runs another device changes the list meanwhile, which the page may know or not.
    #[test]
    fn random_removals_are_undone() {
        for seed in 0..300 {
            let mut random = Random(seed);
            let ids: Vec<u64> = (0..1 + random.below(30)).map(|_| 1 + random.below(12) as u64).collect();
            let (mut test, mut there) = with(&ids);
            for round in 0..3 {
                let before = there.ids();
                let places: Vec<usize> = (0..1 + random.below(8)).map(|_| random.below(before.len())).collect();
                remove(&mut test, &mut there, &places);
                if round == 2 && seed % 2 == 0 {
                    for _ in 0..random.below(6) {
                        there.made += 1;
                        let (at, new) = (random.below(there.list.len() + 1), format!("other {}", there.made));
                        match random.below(3) {
                            0 => there.list.insert(at, (20, new)),
                            _ if at < there.list.len() => drop(there.list.remove(at)),
                            _ => {}
                        }
                    }
                    let left = there.ids();
                    let is_known = random.below(2) == 0;
                    if is_known {
                        tell(&mut test, Ev::PlaylistTracks { uuid: "Morning".into(), tracks: there.tracks(), stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX });
                        changes(&mut test);
                    }
                    assert!(test.app.undo_playlist(), "seed {seed}");
                    answer(&mut test, &mut there);
                    let back = places.iter().collect::<HashSet<_>>().len();
                    assert_eq!(there.list.len(), left.len() + back, "seed {seed}");
                    if is_known {
                        assert_eq!(page(&test), there.list, "seed {seed}");
                    }
                } else {
                    assert!(test.app.undo_playlist(), "seed {seed}");
                    answer(&mut test, &mut there);
                    assert_eq!((there.ids(), page(&test)), (before, there.list.clone()), "seed {seed}, round {round}");
                }
            }
        }
    }

    #[test]
    fn the_button_waits_for_tidal() {
        let (mut test, mut there) = with(&[1, 2, 3]);
        test.app.toast("Playing next".into());
        test.app.remove_from_playlist(&[1]);
        assert!(button(&mut test).is_none() && !test.app.undo_playlist());
        answer(&mut test, &mut there);
        assert!(button(&mut test).is_some());
        assert!(ages(&mut test, 6.5).contains("Undo"), "it is there for eight seconds");
        assert!(!ages(&mut test, 1.5).contains("Undo") && !test.app.undo_playlist());
    }

    #[test]
    fn a_refusal_offers_nothing() {
        for why in ["HTTP 403 Forbidden", "Removed only 50 of 120 tracks from “Morning”: HTTP 429"] {
            let (mut test, _) = with(&[1, 2, 3]);
            test.app.remove_from_playlist(&[1]);
            changes(&mut test);
            tell(&mut test, Ev::Error(why.into()));
            assert!(message(&test).contains(why), "{}", message(&test));
            assert!(button(&mut test).is_none() && !test.app.undo_playlist(), "{why}");
        }
    }

    #[test]
    fn another_change_takes_the_button_away() {
        let rename = || Cmd::EditPlaylist { uuid: "Evening".into(), title: "Dusk".into(), description: String::new(), cover: None, remove_cover: false };
        for cmd in [rename(), Cmd::CreatePlaylist { title: "New".into() }, Cmd::AddToPlaylist { uuid: "Evening".into(), title: "Evening".into(), songs: vec![Song::from(&song(1))] }] {
            let (mut test, mut there) = with(&[1, 2, 3]);
            remove(&mut test, &mut there, &[1]);
            assert!(button(&mut test).is_some());
            test.app.send_change(cmd);
            assert_eq!(message(&test), GONE);
            assert!(button(&mut test).is_none() && !test.app.undo_playlist());
        }
        // a heart is none
        let (mut test, mut there) = with(&[1, 2, 3]);
        remove(&mut test, &mut there, &[1]);
        test.app.set_liked(3, true);
        assert!(button(&mut test).is_some());

        // the answer to the first of two removals offers nothing, that to the second the second
        let (mut test, mut there) = with(&[1, 2, 3, 4]);
        test.app.remove_from_playlist(&[1]);
        let (first, number) = (changes(&mut test).remove(0), test.app.net.sent());
        test.app.remove_from_playlist(&[1]);
        let (second, second_number) = (changes(&mut test).remove(0), test.app.net.sent());
        let event = there.make(first, number);
        tell(&mut test, event);
        assert!(message(&test) == GONE && button(&mut test).is_none());
        let event = there.make(second, second_number);
        tell(&mut test, event);
        assert!(test.app.undo_playlist());
        answer(&mut test, &mut there);
        assert_eq!((there.ids(), page_ids(&test)), (vec![1, 3, 4], vec![1, 3, 4]));
    }

    #[test]
    fn without_the_message_ctrl_z_belongs_to_the_queue() {
        let removed = || {
            let (mut test, mut there) = with(&[1, 2, 3]);
            test.app.queue_insert(song(9), false);
            remove(&mut test, &mut there, &[1]);
            test
        };
        let state = |test: &mut TestApp| {
            presses_undo(test);
            (test.app.queue.len(), page_ids(test).len())
        };
        let mut test = removed();
        assert_eq!(state(&mut test), (5, 3), "with it, to the playlist");
        assert_eq!(state(&mut test), (4, 3), "then to the queue");
        let mut test = removed();
        test.app.toast("Playing next".into());
        assert_eq!(state(&mut test), (4, 2), "another message");
        // the window was hidden, so nothing has taken the message away
        let mut test = removed();
        test.app.toast.as_mut().unwrap().1 -= Duration::from_secs(9);
        assert_eq!(state(&mut test), (4, 2), "an old message");
        let mut test = removed();
        test.app.queue_remove(0);
        assert_eq!(state(&mut test), (5, 2), "the message of the queue");
    }

    #[test]
    fn the_page_may_be_another_one() {
        let (mut test, mut there) = with(&[1, 2, 3]);
        remove(&mut test, &mut there, &[1]);
        test.open_songs(5);
        test.app.open_playlist.as_mut().unwrap().uuid = "album:22".into();
        assert!(test.app.undo_playlist());
        assert_eq!(page_ids(&test), [1, 2, 3, 4, 5]);
        let sent = changes(&mut test);
        assert!(matches!(&sent[..], [Cmd::PutBack { uuid, order, .. }] if uuid == "Morning" && order.is_empty()));
        let event = there.make(sent.into_iter().next().unwrap(), test.app.net.sent());
        tell(&mut test, event);
        assert_eq!((there.ids(), page_ids(&test)), (vec![1, 2, 3], vec![1, 2, 3, 4, 5]));
    }

    /// From before the removal, as going back shows it until the songs are loaded again.
    #[test]
    fn a_page_that_still_has_the_song_gets_no_second_one() {
        let (mut test, mut there) = with(&[1, 2, 3]);
        let old = test.app.open_playlist.clone();
        remove(&mut test, &mut there, &[1]);
        test.app.open_playlist = old;
        assert!(test.app.undo_playlist());
        assert_eq!(page_ids(&test), [1, 2, 3]);
    }

    #[test]
    fn more_than_fifty_places_have_no_button() {
        for (count, is_offered) in [(50, true), (51, false)] {
            let (mut test, mut there) = with(&(1..=110).collect::<Vec<_>>());
            let places: Vec<usize> = (0..count).map(|n| n * 2).collect();
            remove(&mut test, &mut there, &places);
            assert_eq!(message(&test), format!("Removed {count} tracks from “Morning”"));
            assert_eq!((button(&mut test).is_some(), test.app.undo_playlist()), (is_offered, is_offered), "{count}");
        }
        let (mut test, mut there) = with(&(1..=110).collect::<Vec<_>>());
        remove(&mut test, &mut there, &(0..100).collect::<Vec<_>>());
        assert!(button(&mut test).is_some(), "one place, however many songs");
    }

    #[test]
    fn signing_out_forgets_it() {
        let (mut test, mut there) = with(&[1, 2, 3]);
        remove(&mut test, &mut there, &[1]);
        test.app.logout();
        assert!(test.app.playlist_step.is_none() && !test.app.undo_playlist());
        assert!(changes(&mut test).is_empty() && button(&mut test).is_none());
    }

    #[test]
    fn offline_the_button_says_why_and_stays() {
        let (mut test, mut there) = with(&[1, 2, 3]);
        remove(&mut test, &mut there, &[1]);
        test.app.offline = true;
        let place = button(&mut test).unwrap();
        test.click(place.center());
        assert_eq!((message(&test), page_ids(&test)), ("You're offline: playlists can't be changed now", vec![1, 3]));
        assert!(changes(&mut test).is_empty() && button(&mut test).is_some());
        test.app.offline = false;
        presses_undo(&mut test);
        assert_eq!(page_ids(&test), [1, 2, 3]);
    }

    #[test]
    fn what_cannot_be_sent_is_not_shown_as_done() {
        let full = |test: &mut TestApp| while test.app.net.send(Cmd::CheckPlaylists) {};
        let (mut test, mut there) = with(&[1, 2, 3]);
        full(&mut test);
        test.app.remove_from_playlist(&[1]);
        assert_eq!((message(&test), page_ids(&test)), (BUSY, vec![1, 2, 3]));
        changes(&mut test);
        remove(&mut test, &mut there, &[1]);
        full(&mut test);
        assert!(test.app.undo_playlist());
        assert_eq!((message(&test), page_ids(&test)), (BUSY, vec![1, 3]));
        changes(&mut test);
        assert!(test.app.undo_playlist(), "it can be tried again");
        assert_eq!(page_ids(&test), [1, 2, 3]);
    }

    #[test]
    fn songs_that_cannot_be_sent_are_not_promised() {
        for into in [Into::New("Mine".into()), Into::Existing { uuid: "Evening".into(), title: "Evening".into() }] {
            let (mut test, _) = with(&[1, 2, 3]);
            while test.app.net.send(Cmd::CheckPlaylists) {}
            test.app.add_songs(vec![Song::from(&song(1))], into);
            assert_eq!(message(&test), BUSY);
        }
    }

    #[test]
    fn a_page_to_go_back_to_gets_the_new_ids_too() {
        for by_back in [true, false] {
            let (mut test, mut there) = with(&[1, 2, 3, 4]);
            remove(&mut test, &mut there, &[1, 2]);
            assert!(test.app.undo_playlist());
            if by_back {
                test.app.go_home();
            } else {
                test.app.history.push(Loc::Home);
                test.app.go_back();
            }
            assert!(test.app.open_playlist.is_none());
            answer(&mut test, &mut there);
            if by_back { test.app.go_back() } else { test.app.go_forward() }
            assert_eq!(page(&test), there.list, "back: {by_back}");
        }
    }

    #[test]
    fn a_removal_from_a_filtered_or_sorted_page_is_undone() {
        for (filter, sort, wanted) in [("song 1", ListSort::Original, 11), ("", ListSort::Title, 10), ("song 1", ListSort::Title, 10)] {
            let (mut test, mut there) = with(&(1..=12).collect::<Vec<_>>());
            let before = there.list.clone();
            (test.app.list_filter, test.app.list_order) = (filter.into(), sort.into());
            choose(&mut test, &format!("Song {wanted}"), PointerButton::Secondary);
            choose(&mut test, "Remove from this playlist", PointerButton::Primary);
            answer(&mut test, &mut there);
            let left: Vec<u64> = (1..=12).filter(|id| *id != wanted).collect();
            assert_eq!((there.ids(), page_ids(&test)), (left.clone(), left), "{filter:?}, {sort:?}");
            presses_undo(&mut test);
            assert_eq!(page(&test), before, "{filter:?}, {sort:?}");
            answer(&mut test, &mut there);
            assert_eq!((there.ids(), page(&test)), ((1..=12).collect(), there.list.clone()), "{filter:?}, {sort:?}");
        }
    }

    /// The songs of the first undo have new ids when the second one names them.
    #[test]
    fn a_removal_before_the_answer_to_an_undo_is_undone_too() {
        let (mut test, mut there) = with(&[1, 2, 3, 4]);
        remove(&mut test, &mut there, &[1, 2]);
        assert!(test.app.undo_playlist());
        let (undo, number) = (changes(&mut test).remove(0), test.app.net.sent());
        test.app.remove_from_playlist(&[0, 1]);
        let event = there.make(undo, number);
        tell(&mut test, event);
        answer(&mut test, &mut there);
        assert_eq!((there.ids(), page(&test)), (vec![3, 4], there.list.clone()));
        assert!(test.app.undo_playlist());
        assert_eq!(page_ids(&test), [1, 2, 3, 4]);
        answer(&mut test, &mut there);
        assert_eq!((there.ids(), page(&test)), (vec![1, 2, 3, 4], there.list.clone()));
    }

    #[test]
    fn a_move_is_undone() {
        for (from, to) in [(0, 4), (4, 0), (1, 3), (3, 2)] {
            let (mut test, mut there) = with(&[1, 2, 3, 2, 4]);
            let before = there.list.clone();
            let mut moved = there.tracks();
            let entry = Entry::from(&moved[from]);
            let way_back = moved.get(from + 1).map(Entry::from);
            let song = moved.remove(from);
            moved.insert(to, song);
            there.list = moved.iter().map(|song| (song.id, song.item_id.as_ref().unwrap().to_string())).collect();
            *test.songs() = moved;
            let number = test.app.net.sent();
            let change = Change::Moved { entry, before: way_back };
            test.app.playlist_step = Some(PlaylistStep { number, uuid: "Morning".into(), title: "Morning".into(), change });
            tell(&mut test, Ev::Moved { title: "Morning".into(), number });
            assert_eq!(message(&test), "Moved in “Morning”");
            let place = button(&mut test).expect("a button");
            test.click(place.center());
            assert_eq!(page(&test), before, "{from} to {to}");
            answer(&mut test, &mut there);
            assert_eq!(there.list, before, "{from} to {to}");
            assert!(button(&mut test).is_none(), "an undo is not undone");
        }
    }

    #[test]
    fn five_thousand_songs_come_back() {
        let (mut test, mut there) = with(&(1..=5000).collect::<Vec<_>>());
        remove(&mut test, &mut there, &(0..5000).collect::<Vec<_>>());
        let start = std::time::Instant::now();
        assert!(test.app.undo_playlist());
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(page(&test).len(), 5000);
    }
}
