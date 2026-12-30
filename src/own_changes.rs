//! What the app knows of the playlists it has changed. TIDAL's lists can show a playlist as it was before a
//! change, for a long time or now and then, and nothing in them says so. Such a list is told by its content.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::model::{ItemId, Track};

/// Old lists were still seen 75 seconds after a change, and no end of it. After this time a list counts as it is
/// again: a playlist can also be put back by hand to what it was.
const LASTS: Duration = Duration::from_secs(600);

pub struct OwnChanges {
    lasts: Duration,
    playlists: Mutex<HashMap<String, Known>>,
}

impl Default for OwnChanges {
    fn default() -> Self {
        Self::lasting(LASTS)
    }
}

/// One playlist after the changes made here.
#[derive(Default)]
pub struct Known {
    /// Up to here, old lists are looked out for.
    until: Option<Instant>,
    /// All of its songs, if they are known.
    order: Option<Vec<ItemId>>,
    /// A change has failed since: the page may show it all the same.
    is_page_wrong: bool,
    /// In the order they were added.
    added: Vec<ItemId>,
    /// The prints of the orders before the changes.
    past: HashSet<u64>,
    /// The print of the last list that was none of those.
    last_new: Option<u64>,
    /// For good: a song that is put back has a new id.
    removed: HashSet<ItemId>,
    /// The new ids of songs that were put back, also for good.
    renamed: HashMap<ItemId, ItemId>,
}

fn print(ids: &[ItemId]) -> u64 {
    prints(ids, ids.len())[0]
}

/// Of the first `from` entries, and of one more each time up to all of them.
fn prints(ids: &[ItemId], from: usize) -> Vec<u64> {
    let mut hasher = DefaultHasher::new();
    ids[..from].iter().for_each(|id| id.hash(&mut hasher));
    let mut prints = vec![hasher.finish()];
    for id in &ids[from..] {
        id.hash(&mut hasher);
        prints.push(hasher.finish());
    }
    prints
}

/// `tracks` with those of the page that are `missing` in it, in their place.
pub fn keep_shown(tracks: Vec<Track>, page: &[Track], missing: &[ItemId]) -> Vec<Track> {
    merge(tracks, page, |track| track.item_id.as_ref(), missing)
}

/// Puts what is `missing` in `new` back in from `old`, each behind the nearest one before it that is in both.
fn merge<T: Clone>(new: Vec<T>, old: &[T], id: fn(&T) -> Option<&ItemId>, missing: &[ItemId]) -> Vec<T> {
    let missing: HashSet<&ItemId> = missing.iter().collect();
    let there: HashSet<&ItemId> = new.iter().filter_map(id).collect();
    let mut first = Vec::new();
    let mut behind: HashMap<&ItemId, Vec<T>> = HashMap::new();
    let mut last = None;
    for item in old {
        match id(item) {
            Some(id) if there.contains(id) => last = Some(id),
            Some(id) if missing.contains(id) => last.map_or(&mut first, |last| behind.entry(last).or_default()).push(item.clone()),
            _ => {}
        }
    }
    let mut merged = first;
    for item in &new {
        merged.push(item.clone());
        merged.extend(id(item).and_then(|id| behind.remove(id)).unwrap_or_default());
    }
    merged
}

impl OwnChanges {
    pub fn lasting(lasts: Duration) -> Self {
        Self { lasts, playlists: Mutex::default() }
    }

    /// Takes in a change that TIDAL has made. `page`: the entries as the page had them before the change; empty if
    /// that is not known.
    pub fn note(&self, uuid: &str, page: &[ItemId], change: impl FnOnce(&mut Known)) {
        let Ok(mut playlists) = self.playlists.lock() else { return };
        let known = playlists.entry(uuid.to_string()).or_default();
        known.forget_if_over();
        known.until = Some(Instant::now() + self.lasts);
        if !known.is_page_wrong && !page.is_empty() {
            known.take_page(page);
        }
        if let Some(order) = &known.order {
            known.past.insert(print(order));
        }
        // the order has also what this list lacked
        known.past.extend(known.last_new.take());
        change(known);
    }

    /// A change has failed. What became of it is not known, and pages that are on their way here may show it.
    pub fn failed(&self, uuid: &str) {
        self.refused(uuid);
        self.with(uuid, |known| known.order = None);
    }

    /// TIDAL has not made a change, but pages that are on their way here may show it.
    pub fn refused(&self, uuid: &str) {
        let Ok(mut playlists) = self.playlists.lock() else { return };
        let known = playlists.entry(uuid.to_string()).or_default();
        known.forget_if_over();
        known.until = Some(Instant::now() + self.lasts);
        known.is_page_wrong = true;
    }

    /// Lists without these songs are no longer old for that.
    pub fn may_be_gone(&self, uuid: &str, ids: &[ItemId]) {
        self.with(uuid, |known| known.added.retain(|id| !ids.contains(id)));
    }

    /// What this entry is called now.
    pub fn newest(&self, uuid: &str, id: &ItemId) -> ItemId {
        self.with(uuid, |known| known.newest(id)).unwrap_or_else(|| id.clone())
    }

    /// Puts songs that TIDAL lists into the state after the last change. If the list is to be read again, it also names
    /// the songs that are missing.
    pub fn fit(&self, uuid: &str, tracks: Vec<Track>) -> (Vec<Track>, Option<Vec<ItemId>>) {
        let mut tracks = Some(tracks);
        let fitted = self.with(uuid, |known| known.fit(tracks.take().unwrap_or_default()));
        fitted.unwrap_or_else(|| (tracks.unwrap_or_default(), None))
    }

    /// How long old lists of this playlist are still looked out for.
    pub fn settles_in(&self, uuid: &str) -> Option<Duration> {
        self.with(uuid, |known| known.until.map(|until| until.saturating_duration_since(Instant::now())))?
    }

    /// True once when that time is over.
    pub fn settle(&self, uuid: &str) -> bool {
        self.with(uuid, |known| known.until.take_if(|until| *until <= Instant::now()).is_some()).unwrap_or(false)
    }

    pub fn clear(&self) {
        if let Ok(mut playlists) = self.playlists.lock() {
            playlists.clear();
        }
    }

    fn with<T>(&self, uuid: &str, look: impl FnOnce(&mut Known) -> T) -> Option<T> {
        let mut playlists = self.playlists.lock().ok()?;
        let known = playlists.get_mut(uuid)?;
        known.forget_if_over();
        Some(look(known))
    }
}

impl Known {
    fn is_over(&self) -> bool {
        self.until.is_none_or(|until| until <= Instant::now())
    }

    fn forget_if_over(&mut self) {
        if self.is_over() {
            let Self { until, removed, renamed, .. } = std::mem::take(self);
            *self = Self { until, removed, renamed, ..Self::default() };
        }
    }

    /// The page need not show yet what was added and put back here, and TIDAL can list any state from in between. This
    /// counts also if the order is known: it can come from a list that already had the change to be noted.
    fn take_page(&mut self, page: &[ItemId]) {
        let mut seen = HashSet::new();
        let mut order: Vec<ItemId> = page.iter().map(|id| self.newest(id)).filter(|id| !self.removed.contains(id) && seen.insert(id.clone())).collect();
        let on_page = order.len();
        order.extend(self.added.iter().filter(|id| !seen.contains(*id)).cloned());
        self.past.extend(prints(&order, on_page));
        self.order.get_or_insert(order);
    }

    fn newest(&self, id: &ItemId) -> ItemId {
        self.renamed.get(id).unwrap_or(id).clone()
    }

    /// `None`: at the end.
    pub fn add(&mut self, ids: &[ItemId], before: Option<&ItemId>) {
        self.added.extend(ids.iter().cloned());
        self.shift(ids, before);
    }

    pub fn remove(&mut self, ids: &[ItemId]) {
        self.removed.extend(ids.iter().cloned());
        self.added.retain(|id| !self.removed.contains(id));
        if let Some(order) = &mut self.order {
            order.retain(|id| !self.removed.contains(id));
        }
    }

    pub fn shift(&mut self, ids: &[ItemId], before: Option<&ItemId>) {
        let Some(mut order) = self.order.take() else { return };
        order.retain(|id| !ids.contains(id));
        let at = before.map_or(Some(order.len()), |before| order.iter().position(|id| id == before));
        self.order = at.map(|at| {
            order.splice(at..at, ids.iter().cloned());
            order
        });
    }

    /// A song that was put back in place of `old`.
    pub fn rename(&mut self, old: ItemId, new: ItemId) {
        self.renamed.values_mut().filter(|name| **name == old).for_each(|name| *name = new.clone());
        self.renamed.insert(old, new);
    }

    fn fit(&mut self, mut tracks: Vec<Track>) -> (Vec<Track>, Option<Vec<ItemId>>) {
        let ids = |tracks: &[Track]| tracks.iter().filter_map(|track| track.item_id.clone()).collect::<Vec<_>>();
        let listed = ids(&tracks);
        tracks.retain(|track| track.item_id.as_ref().is_none_or(|id| !self.removed.contains(id)));
        if self.is_over() {
            return (tracks, None);
        }
        let mut seen = HashSet::new();
        tracks.retain(|track| track.item_id.as_ref().is_none_or(|id| seen.insert(id.clone())));
        let there: HashSet<&ItemId> = listed.iter().collect();
        // (an entry that is in it twice: the list changed between two of its pages)
        let is_mixed = there.len() < listed.len();
        let mut missing: Vec<ItemId> = self.order.as_ref().unwrap_or(&self.added).iter().filter(|id| !there.contains(id)).cloned().collect();
        let print = print(&listed);
        if self.past.contains(&print) {
            if let Some(order) = &self.order {
                let places: HashMap<&ItemId, usize> = order.iter().enumerate().map(|(place, id)| (id, place)).collect();
                let place = |track: &Track| track.item_id.as_ref().and_then(|id| places.get(id));
                tracks.retain(|track| place(track).is_some());
                tracks.sort_by_key(place);
            }
            let is_whole = !is_mixed && missing.is_empty();
            // Without an order, the page that shows this list brings it with the next change. Until then a newer list
            // counts, also if it is one from before.
            self.is_page_wrong &= !is_whole;
            return (tracks, (!is_whole).then_some(missing));
        }
        if is_mixed {
            return (tracks, Some(missing));
        }
        // A song can also be missing where two pages of different states meet. The second time, only those that were
        // added here are waited for.
        if self.last_new.replace(print) == Some(print) {
            missing.retain(|id| self.added.contains(id));
        }
        if !missing.is_empty() {
            // what is new in it counts all the same
            self.order = self.order.take().map(|order| merge(ids(&tracks), &order, |id| Some(id), &missing));
            return (tracks, Some(missing));
        }
        if listed.len() > tracks.len() {
            self.past.insert(print);
        }
        self.order = Some(ids(&tracks));
        self.is_page_wrong = false;
        (tracks, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVER: Duration = Duration::from_secs(600);

    fn ids(names: &str) -> Vec<ItemId> {
        names.split_whitespace().map(ItemId::from).collect()
    }

    fn listed(names: &str) -> Vec<Track> {
        ids(names).into_iter().map(|id| Track { item_id: Some(id), ..Track::default() }).collect()
    }

    /// What the page shows if TIDAL lists these, and whether that is all.
    fn shown(changes: &OwnChanges, names: &str) -> (String, bool) {
        let (tracks, missing) = changes.fit("p", listed(names));
        (tracks.iter().map(|track| track.item_id.as_deref().unwrap()).collect::<Vec<_>>().join(" "), missing.is_none())
    }

    fn whole(names: &str) -> (String, bool) {
        (names.into(), true)
    }

    fn part(names: &str) -> (String, bool) {
        (names.into(), false)
    }

    #[test]
    fn an_old_list_shows_the_order_after_the_change() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c d"), |known| known.shift(&ids("a b"), Some(&"d".into())));
        assert_eq!(shown(&changes, "a b c d"), whole("c a b d"));
        assert_eq!(shown(&changes, "c a b d"), whole("c a b d"));
        changes.note("p", &[], |known| known.shift(&ids("c"), None));
        changes.note("p", &[], |known| known.remove(&ids("b")));
        for old in ["a b c d", "c a b d", "a b d c", "a d c"] {
            assert_eq!(shown(&changes, old), whole("a d c"), "{old}");
        }
        assert_eq!(shown(&OwnChanges::lasting(EVER), "a b c d"), whole("a b c d"));
    }

    #[test]
    fn an_old_list_is_known_after_songs_were_added() {
        let to_top = |known: &mut Known| known.shift(&ids("c"), Some(&"a".into()));
        let after = |added: &[&str], read: Option<&str>| {
            let changes = OwnChanges::lasting(EVER);
            for part in added {
                changes.note("p", &[], |known| known.add(&ids(part), None));
            }
            // on its way since before the move, and it shows it already
            if let Some(read) = read {
                assert_eq!(shown(&changes, read), whole(read));
            }
            changes.note("p", &ids("a b c"), to_top);
            changes
        };
        assert_eq!(shown(&after(&["x"], None), "a b c"), part("c a b"), "from before the add");
        assert_eq!(shown(&after(&["x y z w"], None), "a b c x y z w"), whole("c a b x y z w"), "from between the two");
        assert_eq!(shown(&after(&["x", "y"], None), "a b c x"), part("c a b x"), "from between two adds");
        assert_eq!(shown(&after(&["x"], Some("c a b x")), "a b c x"), whole("c a b x"));

        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c d"), |known| known.remove(&ids("d")));
        assert_eq!(shown(&changes, "c a b"), whole("c a b"));
        changes.note("p", &ids("a b c"), to_top);
        assert_eq!(shown(&changes, "a b c"), whole("c a b"));
    }

    /// After x was added here and removed elsewhere.
    fn without_x() -> OwnChanges {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &[], |known| known.add(&ids("x"), None));
        assert_eq!(shown(&changes, "a b c x"), whole("a b c x"));
        changes
    }

    #[test]
    fn a_song_added_elsewhere_stays_after_the_next_change() {
        // (the page keeps x, if it had it)
        for (page, moved) in [("a b c n", "c a b n"), ("a b c x n", "c a b x n")] {
            let changes = without_x();
            assert_eq!(shown(&changes, "a b c n"), part("a b c n"));
            changes.note("p", &ids(page), |known| known.shift(&ids("c"), Some(&"a".into())));
            assert_eq!(shown(&changes, "a b c n"), part("c a b n"), "stuck");
            changes.note("p", &ids(moved), |known| known.shift(&ids("a b"), Some(&"c".into())));
            assert_eq!(shown(&changes, "a b c n"), part("a b c n"), "moved and back");
        }
    }

    /// What a page has after TIDAL has listed the same a few times.
    fn left(changes: &OwnChanges, names: &str, page: &str) -> String {
        let read = |page: Vec<Track>, _| {
            let (tracks, missing) = changes.fit("p", listed(names));
            keep_shown(tracks, &page, &missing.unwrap_or_default())
        };
        (0..3).fold(listed(page), read).iter().filter_map(|track| track.item_id.as_deref()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn songs_removed_elsewhere_go_although_an_added_one_is_missing() {
        assert_eq!(left(&without_x(), "a", "a b c x"), "a x");
    }

    #[test]
    fn a_song_that_comes_and_goes_elsewhere_does_not_stay() {
        let changes = without_x();
        assert_eq!(left(&changes, "a b c n", "a b c x"), "a b c x n");
        assert_eq!(left(&changes, "a b c", "a b c x n"), "a b c x");
    }

    #[test]
    fn an_order_made_elsewhere_stays_after_the_next_change() {
        let changes = without_x();
        assert_eq!(shown(&changes, "c b a"), part("c b a"));
        changes.note("p", &ids("c x b a"), |known| known.shift(&ids("a"), Some(&"c".into())));
        assert_eq!(shown(&changes, "c b a"), part("a c b"));
        assert_eq!(shown(&changes, "a c x b"), whole("a c x b"));

        // seen once only
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c d"), |known| known.shift(&ids("d"), Some(&"a".into())));
        assert_eq!(shown(&changes, "d b c n"), part("d b c n"));
        changes.note("p", &ids("d a b c n"), |known| known.shift(&ids("d"), None));
        assert_eq!(shown(&changes, "d b c n"), part("b c n d"));
    }

    #[test]
    fn missing_songs_are_named() {
        let missing = |changes: &OwnChanges, names: &str| changes.fit("p", listed(names)).1.map(|missing| missing.concat());
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &[], |known| known.add(&ids("x y"), None));
        assert_eq!(missing(&changes, "a b x"), Some("y".into()));
        changes.note("p", &ids("a b c"), |known| known.shift(&ids("c"), Some(&"a".into())));
        assert_eq!(missing(&changes, "a b c"), Some("xy".into()));
        assert_eq!(missing(&changes, "c a b x y"), None);
        changes.note("p", &ids("c a b x y"), |known| known.remove(&ids("a x")));
        assert_eq!(missing(&changes, "c b n"), Some("y".into()));
        assert_eq!(missing(&changes, "c a b x y"), Some("n".into()), "an old one, from before n was added elsewhere");
        assert_eq!(missing(&changes, "c b n y"), None);
    }

    #[test]
    fn songs_on_the_page_stay_in_their_place() {
        for (list, page, missing, wanted) in [
            ("a c", "a b c", "b", "a b c"),
            ("c", "a b c d", "a b d", "a b c d"),
            ("", "a b", "a b", "a b"),
            ("c a n", "a x y b c", "x y", "c a x y n"),
            ("a c", "a b c", "", "a c"),
            ("a c", "a c", "b", "a c"),
            ("a c", "", "b", "a c"),
        ] {
            let kept = keep_shown(listed(list), &listed(page), &ids(missing));
            let names: Vec<_> = kept.iter().filter_map(|track| track.item_id.as_deref()).collect();
            assert_eq!(names.join(" "), wanted, "{list} on {page}");
        }
        let nameless = [Track { id: 7, ..Track::default() }];
        assert_eq!(keep_shown(nameless.to_vec(), &nameless, &ids("a")).len(), 1);
    }

    #[test]
    fn a_refused_change_leaves_the_order() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c"), |known| known.shift(&ids("c"), Some(&"a".into())));
        changes.refused("p");
        assert_eq!(shown(&changes, "a b c"), whole("c a b"));
        // the page of a change that was sent before the refusal was known
        let changes = OwnChanges::lasting(EVER);
        changes.refused("p");
        changes.note("p", &ids("c a b"), |known| known.remove(&ids("b")));
        assert_eq!(shown(&changes, "a b c"), whole("a c"));
    }

    #[test]
    fn an_old_list_counts_if_no_order_is_known() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c"), |known| known.shift(&ids("c"), Some(&"a".into())));
        changes.note("p", &[], |known| known.shift(&ids("c"), None));
        changes.failed("p");
        assert_eq!(shown(&changes, "c a b"), whole("c a b"));
        assert_eq!(shown(&changes, "a b c"), whole("a b c"), "the last one read counts");
        changes.note("p", &ids("a b c"), |known| known.shift(&ids("b"), None));
        assert_eq!(shown(&changes, "a b c"), whole("a c b"));
    }

    #[test]
    fn a_list_changed_elsewhere_counts_as_it_is() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c d"), |known| known.shift(&ids("d"), Some(&"a".into())));
        assert_eq!(shown(&changes, "c b a d"), whole("c b a d"), "the same songs, moved elsewhere");
        assert_eq!(shown(&changes, "c b a d new"), whole("c b a d new"));
        changes.note("p", &[], |known| known.remove(&ids("b")));
        assert_eq!(shown(&changes, "c b a d new other"), whole("c a d new other"), "read before the removal, after a change elsewhere");
        changes.note("p", &[], |known| known.shift(&ids("other"), Some(&"c".into())));
        assert_eq!(shown(&changes, "c a d new other"), whole("other c a d new"));
        assert_eq!(shown(&changes, "c b a d new other"), whole("other c a d new"), "it had a removed song, so it is old");
    }

    #[test]
    fn added_songs_are_missed_and_removed_ones_left_out() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &[], |known| known.add(&ids("x y"), None));
        changes.note("p", &[], |known| known.remove(&ids("a")));
        assert_eq!(shown(&changes, "a b c"), part("b c"));
        assert_eq!(shown(&changes, "a b c x"), part("b c x"));
        assert_eq!(shown(&changes, "b c x y"), whole("b c x y"));
        changes.note("p", &[], |known| known.remove(&ids("x")));
        assert_eq!(shown(&changes, "b c x y"), whole("b c y"));

        // the page does not show the new one yet
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &[], |known| known.add(&ids("y"), None));
        changes.note("p", &ids("b c"), |known| known.shift(&ids("c"), Some(&"b".into())));
        assert_eq!(shown(&changes, "b c y"), whole("c b y"));
    }

    #[test]
    fn a_list_that_lacks_a_song_is_believed_the_second_time() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c d e"), |known| known.remove(&ids("a")));
        assert_eq!(shown(&changes, "b d e"), part("b d e"));
        assert_eq!(shown(&changes, "b c e"), part("b c e"), "another one");
        assert_eq!(shown(&changes, "b c e"), whole("b c e"));
        assert_eq!(shown(&changes, "a b c d e"), whole("b c e"), "what was gone elsewhere stays gone");
    }

    #[test]
    fn a_list_put_together_from_two_states_is_read_again() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c d"), |known| known.shift(&ids("d"), Some(&"a".into())));
        for _ in 0..3 {
            assert_eq!(shown(&changes, "a b b c"), part("a b c"));
        }
        assert_eq!(shown(&changes, "a b c d"), whole("d a b c"));
    }

    #[test]
    fn songs_put_back_are_known_by_their_new_ids() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c"), |known| known.remove(&ids("b")));
        changes.note("p", &[], |known| {
            known.add(&ids("B"), Some(&"c".into()));
            known.rename("b".into(), "B".into());
        });
        assert_eq!(shown(&changes, "a b c"), part("a c"));
        assert_eq!(shown(&changes, "a B c"), whole("a B c"));
        assert_eq!((&*changes.newest("p", &"b".into()), &*changes.newest("p", &"a".into())), ("B", "a"));
        changes.note("p", &[], |known| {
            known.remove(&ids("B"));
            known.add(&ids("BB"), Some(&"c".into()));
            known.rename("B".into(), "BB".into());
        });
        assert_eq!(&*changes.newest("p", &"b".into()), "BB");

        // the page has the old id until it is told the new one
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &[], |known| {
            known.remove(&ids("b"));
            known.add(&ids("B"), Some(&"c".into()));
            known.rename("b".into(), "B".into());
        });
        changes.note("p", &ids("a b c"), |known| known.shift(&ids("c"), Some(&"a".into())));
        assert_eq!(shown(&changes, "a B c"), whole("c a B"));
    }

    #[test]
    fn a_place_that_is_not_known_is_no_order() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c"), |known| known.shift(&ids("a"), Some(&"unknown".into())));
        assert_eq!(shown(&changes, "a b c"), whole("a b c"));
    }

    #[test]
    fn a_failed_change_is_not_taken_from_the_page() {
        let changes = OwnChanges::lasting(EVER);
        changes.note("p", &ids("a b c"), |known| known.shift(&ids("a"), None));
        // back to where it was, and the answer got lost
        changes.failed("p");
        assert_eq!(shown(&changes, "a b c"), whole("a b c"));
        let changes = OwnChanges::lasting(EVER);
        changes.failed("p");
        changes.note("p", &ids("c a b"), |known| known.remove(&ids("b")));
        assert_eq!(shown(&changes, "a b c"), whole("a c"));
        changes.note("p", &ids("a c"), |known| known.shift(&ids("c"), Some(&"a".into())));
        assert_eq!(shown(&changes, "a c"), whole("c a"), "what was read counts again");
    }

    #[test]
    fn it_is_over_after_a_while() {
        let changes = OwnChanges::lasting(Duration::from_millis(50));
        assert!(!changes.settle("p") && changes.settles_in("p").is_none());
        changes.note("p", &ids("a b c"), |known| {
            known.remove(&ids("a"));
            known.add(&ids("x"), None);
            known.rename("a".into(), "x".into());
            known.shift(&ids("c"), Some(&"b".into()));
        });
        assert!(changes.settles_in("p").is_some_and(|left| left <= Duration::from_millis(50)));
        assert!(!changes.settle("p"));
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(shown(&changes, "a b c"), whole("b c"), "a removed song never comes back");
        assert_eq!(&*changes.newest("p", &"a".into()), "x");
        assert!(changes.settle("p") && !changes.settle("p"));
        assert_eq!(shown(&changes, "c b"), whole("c b"));
        assert_eq!(shown(&changes, "b c"), whole("b c"));
        changes.clear();
        assert_eq!(shown(&changes, "a b"), whole("a b"));
    }
}
