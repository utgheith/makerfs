// Pruning a store: the units no current listing reaches, dropped from its
// state (a tracing collector's mark and sweep: what's reached from the
// roots is kept, the rest is garbage). Without it, nothing is ever
// dropped: every name ever made (an old commit's checkout, a removed
// test's runs, an instance rmdir'd) keeps its unit, and its product, in
// the store, for good.
//
// Reached, as the mount would find it, but from what's recorded: nothing's
// made, and no listing is brought up to date. From the top, a name in a
// directory is reached as child_as finds it (fs.rs): a real entry first
// (the tree's, a template's, or one in a product), then one of the
// template's instances (its maker's last list of them, or those made with
// mkdir), then one its maker last listed (a product, made as no such name:
// not reached). Where what a directory has can't be told (a list that
// failed, or was never made; a product not made), everything below it is
// kept: what's kept may be more than need be, never less.
//
// Marked: the clocks, and each listing and product reached; then, as
// read sets name units, all a marked unit read, transitively (so a read
// set never names a unit that's gone). A source is kept only so: one no
// kept product read is made again, as any is, if it's read.

use crate::fs::{
    Key, LIST, MADE, is_maker, maker_for, maker_key, makers_of, read_made, template_of,
    template_var,
};
use crate::persist::Snapshot;
use crate::verified_core::{ABSENT, Status};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// whether a directory, or a name in one, is reached
#[derive(Clone)]
enum Reach {
    No,
    // yes, and where it really is, and whether it's a template seen as
    // itself (or a maker's own files: just files, below it)
    Yes(PathBuf, bool),
    // what's there can't be told: kept
    Unknown,
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

struct Walk<'a> {
    tree: &'a Path,
    store: &'a Path,
    snap: &'a Snapshot,
    by_key: HashMap<&'a Key, usize>,
    made: HashMap<String, Vec<String>>,
    reached: HashMap<String, Reach>,
    lists: HashMap<Key, Option<HashSet<String>>>,
}

impl<'a> Walk<'a> {
    // the names a list (List or Names) last had; None if that can't be
    // told
    fn list(&mut self, key: Key) -> Option<HashSet<String>> {
        if let Some(l) = self.lists.get(&key) {
            return l.clone();
        }
        let got = self.by_key.get(&key).and_then(|&u| {
            let r = &self.snap.records[u];
            match (r.unit.status, r.unit.version) {
                (Status::Done, ABSENT) => Some(HashSet::new()),
                (Status::Done, _) => {
                    let text = std::fs::read_to_string(self.store.join(r.dir.as_ref()?).join(LIST))
                        .ok()?;
                    Some(
                        text.lines()
                            .filter(|l| !l.is_empty())
                            .map(|l| l.trim_end_matches(['/', '@']).to_string())
                            .collect(),
                    )
                }
                _ => None,
            }
        });
        self.lists.insert(key, got.clone());
        got
    }

    // whether `path` (from the mount's top) is reached
    fn reach(&mut self, path: &str) -> Reach {
        if path.is_empty() {
            return Reach::Yes(self.tree.to_path_buf(), false);
        }
        if let Some(r) = self.reached.get(path) {
            return r.clone();
        }
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let r = match self.reach(dir) {
            Reach::Yes(real, raw) => self.child(dir, &real, raw, name),
            other => other,
        };
        self.reached.insert(path.to_string(), r.clone());
        r
    }

    // `name` in directory `dir`, really at `real` (as child_as finds it)
    fn child(&mut self, dir: &str, real: &Path, raw: bool, name: &str) -> Reach {
        let at = real.join(name);
        if std::fs::symlink_metadata(&at).is_ok() {
            return Reach::Yes(at, raw || template_var(name).is_some() || is_maker(name));
        }
        if raw {
            return Reach::No;
        }
        match template_of(real) {
            Err(_) => return Reach::Unknown,
            Ok(Some(t)) => match self.list(Key::Names(dir.to_string())) {
                None => return Reach::Unknown,
                Some(names) => {
                    let made = self
                        .made
                        .get(dir)
                        .is_some_and(|m| m.iter().any(|n| n == name));
                    if names.contains(name) || made {
                        return Reach::Yes(real.join(t), false);
                    }
                }
            },
            Ok(None) => {}
        }
        let Ok(makers) = makers_of(real) else {
            return Reach::Unknown;
        };
        if let Some(m) = maker_for(&makers, name) {
            match self.list(Key::List(maker_key(dir, m))) {
                None => return Reach::Unknown,
                Some(listed) if listed.contains(name) => {
                    let Some(&u) = self
                        .by_key
                        .get(&Key::Child(dir.to_string(), name.to_string()))
                    else {
                        return Reach::Unknown;
                    };
                    let r = &self.snap.records[u];
                    return match (r.unit.status, r.unit.version, &r.dir) {
                        (Status::Done, ABSENT, _) => Reach::No,
                        (Status::Done, _, Some(d)) => {
                            Reach::Yes(self.store.join(d).join(name), false)
                        }
                        _ => Reach::Unknown,
                    };
                }
                Some(_) => {}
            }
        }
        Reach::No
    }
}

// `snap`, of the tree `tree`, kept in `store`, without the units nothing
// reaches (see above), and the units renumbered, in order: each unit's new
// number, by its old (None, dropped)
// how many units were kept, by why
#[derive(Default)]
pub struct Kept {
    // reached, by a listing (and the clocks)
    pub reached: usize,
    // where what's there can't be told (a list failed, or not made)
    pub untold: usize,
    // read by what's kept
    pub read: usize,
}

pub fn prune(tree: &Path, store: &Path, snap: &Snapshot) -> (Snapshot, Vec<Option<usize>>, Kept) {
    let n = snap.records.len();
    let mut live = vec![false; n];
    let mut kept = Kept::default();
    {
        let mut w = Walk {
            tree,
            store,
            snap,
            by_key: snap
                .records
                .iter()
                .enumerate()
                .map(|(u, r)| (&r.key, u))
                .collect(),
            made: read_made(&store.join(MADE)),
            reached: HashMap::new(),
            lists: HashMap::new(),
        };
        for (u, r) in snap.records.iter().enumerate() {
            let reach = match &r.key {
                Key::Clock(_) => Reach::Yes(PathBuf::new(), false),
                // (a source, or a maker's version: kept if what's kept read it)
                Key::Source(_) | Key::Version(_) => Reach::No,
                Key::Child(d, name) => w.reach(&join(d, name)),
                Key::List(d) | Key::Names(d) | Key::Made(d) => w.reach(d),
            };
            live[u] = !matches!(reach, Reach::No);
            match reach {
                Reach::Yes(..) => kept.reached += 1,
                Reach::Unknown => kept.untold += 1,
                Reach::No => {}
            }
        }
    }
    // (and all they read)
    let mut todo: Vec<usize> = (0..n).filter(|&u| live[u]).collect();
    while let Some(u) = todo.pop() {
        for d in &snap.records[u].unit.deps {
            if d.unit < n && !live[d.unit] {
                live[d.unit] = true;
                kept.read += 1;
                todo.push(d.unit);
            }
        }
    }
    let mut new = vec![None; n];
    let mut k = 0;
    for u in 0..n {
        if live[u] {
            new[u] = Some(k);
            k += 1;
        }
    }
    let records = snap
        .records
        .iter()
        .enumerate()
        .filter(|&(u, _)| live[u])
        .map(|(_, r)| {
            let mut r = r.clone();
            for d in &mut r.unit.deps {
                // (a kept unit's reads are all kept)
                d.unit = new[d.unit].unwrap_or(d.unit);
            }
            r
        })
        .collect();
    let pruned = Snapshot {
        tree: snap.tree.clone(),
        clock: snap.clock,
        seq: snap.seq,
        records,
    };
    (pruned, new, kept)
}
