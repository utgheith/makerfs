// The decisions: units, versions, read sets, freshness, transactions,
// waits and deadlock detection. No I/O, and no dependencies but vstd's
// verus! (rustc builds what's in it with its specs and proofs left out);
// the shell (fs.rs) does everything else and asks this what to do.
//
// Written for Verus (see DESIGN.md): state is Vecs indexed by ids, loops
// are while loops, the one recursive function takes fuel, and nothing
// here uses closures, iterators, hash maps or trait objects. rustfmt
// leaves what's in verus! as it is.
//
// Verified, so far, is one property: a version is never reused (below,
// and DESIGN.md), kept by every function that changes the core. Not
// proved yet: reaches's termination, and that what's fresh is (DESIGN.md's
// theorems to aim for). `make verify` checks it; a change here should
// keep it passing.

use vstd::prelude::*;

verus! {

pub type UnitId = usize;
pub type TxId = usize;

// A unit's version: 0 means it doesn't exist; anything else comes from
// the clock, so two different contents never share a version.
pub type Version = u64;
pub const ABSENT: Version = 0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    // people write it; it's always fresh
    Source,
    // a maker writes it, when it's read
    Product,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    // never produced
    Missing,
    // produced; `version` is what it produced (ABSENT: "no such name")
    Done,
    // the production failed; `version` is the failure's
    Failed,
    // being produced, by this transaction
    Producing(TxId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Dep {
    pub unit: UnitId,
    pub version: Version,
}

#[derive(Clone, Debug)]
pub struct Unit {
    pub kind: Kind,
    pub version: Version,
    pub status: Status,
    // what its last production read
    pub deps: Vec<Dep>,
    // the epoch when it was last found fresh (0: never)
    pub verified_at: u64,
}

impl Unit {
    // a product that was made, or failed
    pub open spec fn settled(&self) -> bool {
        self.kind == Kind::Product && (self.status == Status::Done || self.status == Status::Failed)
    }
}

#[derive(Clone, Debug)]
pub struct Tx {
    pub unit: UnitId,
    pub reads: Vec<Dep>,
    // the transactions it's waiting for
    pub waits_on: Vec<TxId>,
    pub open: bool,
    // whether the unit had failed before: then any success is a change
    pub after_failure: bool,
}

// What a unit is, as far as a reader can tell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Check {
    Fresh(Version),
    Failed(Version),
    Stale,
    Producing(TxId),
}

// What a reader should do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Demand {
    // read it: it's fresh, at this version (ABSENT: no such name)
    Ready(Version),
    // its production failed
    Failed,
    // wait for this transaction to finish, then ask again
    Wait(TxId),
    // produce it, in this new transaction, then ask again
    Produce(TxId),
    // bring this unit (one it read) up to date, with `refresh`, then ask
    // again: it may come out the same, and then this one is fresh
    Refresh(UnitId),
    // waiting would close a cycle
    Deadlock,
}

pub struct Core {
    pub units: Vec<Unit>,
    pub txs: Vec<Tx>,
    // ticks at every change
    pub clock: u64,
    // The clock when a source last changed, or a product was forgotten: a
    // unit found fresh in this epoch stays fresh until the next (check
    // keeps it, in verified_at). Nothing else makes a fresh unit stale: a
    // new unit isn't among what anything read, and a production finishes
    // only a unit that was stale or missing, so nothing found fresh read
    // it. (The clock itself ticks
    // far more often: at every source first seen, as makers look names
    // up, and every production; checking afresh at each of those, under
    // the lock, was most of what requests cost.)
    pub epoch: u64,
}

// The proof that a version is never reused (tools/verus-prove.sh checks
// it): every version anywhere, a unit's or one a
// read recorded, is ABSENT or one the clock has given out, and every
// version given out is one more than the clock was. So a unit that
// changes gets a version no read has recorded, and whatever read the old
// one is stale: a change is never mistaken for none. (ABSENT is the
// exception, on purpose: absent then and absent now is no change.)
pub open spec fn given(v: Version, clock: u64) -> bool {
    v == ABSENT || v <= clock
}

pub open spec fn deps_given(deps: Seq<Dep>, clock: u64) -> bool {
    forall|j: int| 0 <= j < deps.len() ==> given(#[trigger] deps[j].version, clock)
}

impl Core {
    pub open spec fn inv(&self) -> bool {
        &&& self.clock >= 1
        &&& 1 <= self.epoch <= self.clock
        &&& forall|i: int| 0 <= i < self.units.len() ==>
                given((#[trigger] self.units@[i]).version, self.clock)
                && deps_given(self.units@[i].deps@, self.clock)
                && self.units@[i].verified_at <= self.epoch
        &&& forall|t: int| 0 <= t < self.txs.len() ==>
                (#[trigger] self.txs@[t]).unit < self.units.len()
                && deps_given(self.txs@[t].reads@, self.clock)
    }

    // what a check leaves as it was: all but when units were found fresh
    pub open spec fn frames(&self, old: &Core) -> bool {
        &&& self.clock == old.clock
        &&& self.epoch == old.epoch
        &&& self.txs@ == old.txs@
        &&& self.units.len() == old.units.len()
        &&& forall|i: int| 0 <= i < self.units.len() ==>
                (#[trigger] self.units@[i]).version == old.units@[i].version
                && self.units@[i].deps@ == old.units@[i].deps@
                && self.units@[i].kind == old.units@[i].kind
                && self.units@[i].status == old.units@[i].status
    }
}

pub open spec fn check_given(c: Check, clock: u64) -> bool {
    match c {
        Check::Fresh(v) => given(v, clock),
        Check::Failed(v) => given(v, clock),
        _ => true,
    }
}

impl Core {
    pub fn new() -> (r: Core)
    ensures r.inv(),
    {
        Core {
            units: Vec::new(),
            txs: Vec::new(),
            clock: 1,
            epoch: 1,
        }
    }

    // Units saved by an earlier run, and its clock. Nothing is being
    // produced any more, and nothing is known to be fresh: a unit saved
    // mid-production is missing (its old output and version, if any, are
    // kept, so producing it the same again is no change).
    pub fn restore(units: Vec<Unit>, clock: u64) -> (r: Core)
    requires
        clock >= 1,
        forall|i: int| 0 <= i < units.len() ==>
            given((#[trigger] units@[i]).version, clock) && deps_given(units@[i].deps@, clock),
    ensures r.inv(),
    {
        let mut units = units;
        let mut i: usize = 0;
        while i < units.len()
        invariant
            i <= units.len(),
            forall|j: int| 0 <= j < units.len() ==>
                given((#[trigger] units@[j]).version, clock) && deps_given(units@[j].deps@, clock),
            forall|j: int| 0 <= j < i ==> (#[trigger] units@[j]).verified_at == 0,
        decreases units.len() - i,
        {
            if let Status::Producing(_) = units[i].status {
                units[i].status = Status::Missing;
            }
            units[i].verified_at = 0;
            i = i + 1;
        }
        Core {
            units,
            txs: Vec::new(),
            clock,
            epoch: clock,
        }
    }

    // (a u64 clock doesn't overflow in practice: the proof takes it as
    // given, as a precondition of whatever ticks)
    fn tick(&mut self) -> (r: u64)
    requires old(self).clock < u64::MAX,
    ensures
        final(self).clock == old(self).clock + 1,
        r == final(self).clock,
        final(self).epoch == old(self).epoch,
        final(self).units@ == old(self).units@,
        final(self).txs@ == old(self).txs@,
    {
        self.clock = self.clock + 1;
        self.clock
    }

    // a new source, which exists or not
    pub fn add_source(&mut self, present: bool) -> (r: UnitId)
    requires old(self).inv(), old(self).clock < u64::MAX,
    ensures
        final(self).inv(),
        r < final(self).units.len(),
        present ==> final(self).units@[r as int].version > old(self).clock,
    {
        let version = if present { self.tick() } else { ABSENT };
        self.units.push(Unit {
            kind: Kind::Source,
            version,
            status: Status::Done,
            deps: Vec::new(),
            verified_at: 0,
        });
        self.units.len() - 1
    }

    // a new product, not yet produced
    pub fn add_product(&mut self) -> (r: UnitId)
    requires old(self).inv(),
    ensures final(self).inv(), r < final(self).units.len(),
    {
        self.units.push(Unit {
            kind: Kind::Product,
            version: ABSENT,
            status: Status::Missing,
            deps: Vec::new(),
            verified_at: 0,
        });
        self.units.len() - 1
    }

    // A unit a store had, loaded when it's first touched (see fs.rs), not
    // all at once (restore): its version, and those it read, given by the
    // clock already, as restore takes them. As restore leaves them: nothing
    // is being produced, and nothing is known to be fresh.
    pub fn load(&mut self, unit: Unit) -> (r: UnitId)
    requires
        old(self).inv(),
        given(unit.version, old(self).clock),
        deps_given(unit.deps@, old(self).clock),
    ensures
        final(self).inv(),
        r < final(self).units.len(),
        final(self).units.len() == old(self).units.len() + 1,
        final(self).clock == old(self).clock,
    {
        let mut unit = unit;
        if let Status::Producing(_) = unit.status {
            unit.status = Status::Missing;
        }
        unit.verified_at = 0;
        self.units.push(unit);
        self.units.len() - 1
    }

    // A source was written, created or removed. (Writing a source with
    // the same bytes is still a change: sources aren't compared.)
    pub fn source_changed(&mut self, u: UnitId, present: bool)
    requires old(self).inv(), old(self).clock < u64::MAX,
    ensures
        final(self).inv(),
        u < old(self).units.len() && old(self).units@[u as int].kind == Kind::Source && present
            ==> final(self).units@[u as int].version > old(self).clock,
    {
        if u < self.units.len() && matches!(self.units[u].kind, Kind::Source) {
            let t = self.tick();
            self.units[u].version = if present { t } else { ABSENT };
            self.epoch = t;
        }
    }

    pub fn is_producing(&self, u: UnitId, t: TxId) -> bool {
        u < self.units.len() && self.units[u].status == Status::Producing(t)
    }

    // Whether `u` is fresh: a source always is; a product is if what it
    // read is all fresh, at the versions it read. `fuel` bounds the
    // recursion (read sets are acyclic, so the number of units is
    // enough); out of fuel counts as stale.
    pub fn check(&mut self, u: UnitId, fuel: usize) -> (r: Check)
    requires old(self).inv(),
    ensures final(self).inv(), final(self).frames(old(self)), check_given(r, final(self).clock),
    decreases fuel,
    {
        if u >= self.units.len() {
            return Check::Stale;
        }
        if self.units[u].kind == Kind::Source {
            return Check::Fresh(self.units[u].version);
        }
        let settled = match self.units[u].status {
            Status::Missing => return Check::Stale,
            Status::Producing(t) => return Check::Producing(t),
            Status::Done => Check::Fresh(self.units[u].version),
            Status::Failed => Check::Failed(self.units[u].version),
        };
        if self.units[u].verified_at == self.epoch {
            return settled;
        }
        if fuel == 0 {
            return Check::Stale;
        }
        let ghost start = *self;
        let mut i: usize = 0;
        while i < self.units[u].deps.len()
        invariant
            u < self.units.len(),
            fuel > 0,
            self.inv(),
            self.frames(&start),
            start.frames(old(self)),
            check_given(settled, self.clock),
        decreases self.units[u as int].deps.len() - i,
        {
            let d = self.units[u].deps[i];
            let ok = match self.check(d.unit, fuel - 1) {
                Check::Fresh(v) => v == d.version,
                Check::Failed(v) => v == d.version,
                Check::Stale => false,
                Check::Producing(_) => false,
            };
            if !ok {
                return Check::Stale;
            }
            i = i + 1;
        }
        self.units[u].verified_at = self.epoch;
        settled
    }

    // records that `t` read `u` at `version` (once per unit)
    fn record(&mut self, t: TxId, u: UnitId, version: Version)
    requires old(self).inv(), given(version, old(self).clock),
    ensures final(self).inv(),
    {
        if t >= self.txs.len() || !self.txs[t].open {
            return;
        }
        let mut i: usize = 0;
        while i < self.txs[t].reads.len()
        invariant t < self.txs.len(), self.inv(), self == old(self),
        decreases self.txs[t as int].reads.len() - i,
        {
            if self.txs[t].reads[i].unit == u {
                return;
            }
            i = i + 1;
        }
        self.txs[t].reads.push(Dep { unit: u, version });
    }

    // whether `from` waits, directly or through others, on `to`
    // (its termination isn't proved)
    #[verifier::exec_allows_no_decreases_clause]
    pub fn reaches(&self, from: TxId, to: TxId) -> bool {
        if from >= self.txs.len() {
            return false;
        }
        let mut seen: Vec<bool> = Vec::new();
        let mut k: usize = 0;
        while k < self.txs.len()
        invariant k <= self.txs.len(), seen.len() == k,
        {
            seen.push(false);
            k = k + 1;
        }
        let mut stack: Vec<TxId> = Vec::new();
        stack.push(from);
        while stack.len() > 0
        invariant seen.len() == self.txs.len(),
        {
            let x = stack.pop().unwrap();
            if x == to {
                return true;
            }
            if x < self.txs.len() && !seen[x] {
                seen[x] = true;
                let mut i: usize = 0;
                while i < self.txs[x].waits_on.len()
                invariant x < self.txs.len(), seen.len() == self.txs.len(),
                {
                    stack.push(self.txs[x].waits_on[i]);
                    i = i + 1;
                }
            }
        }
        false
    }

    fn add_wait(&mut self, by: Option<TxId>, on: TxId)
    requires old(self).inv(),
    ensures final(self).inv(),
    {
        if let Some(b) = by {
            if b < self.txs.len() {
                self.txs[b].waits_on.push(on);
            }
        }
    }

    // `by` has stopped waiting on `on` (one wait: a transaction may wait
    // on the same one from several threads)
    pub fn done_waiting(&mut self, by: Option<TxId>, on: TxId)
    requires old(self).inv(),
    ensures final(self).inv(),
    {
        if let Some(b) = by {
            if b < self.txs.len() {
                let mut i: usize = 0;
                while i < self.txs[b].waits_on.len()
                invariant b < self.txs.len(), self.inv(), self == old(self),
                decreases self.txs[b as int].waits_on.len() - i,
                {
                    if self.txs[b].waits_on[i] == on {
                        self.txs[b].waits_on.remove(i);
                        return;
                    }
                    i = i + 1;
                }
            }
        }
    }

    // A read of `u`, by transaction `by` (None: from outside, not
    // recorded). Fresh: recorded, and read. Otherwise: wait for the
    // production in progress, bring up to date first what it read (it may
    // come out the same), or start a production (and wait for it).
    pub fn demand(&mut self, u: UnitId, by: Option<TxId>) -> Demand
    requires old(self).inv(),
    ensures final(self).inv(),
    {
        self.demand_as(u, by, true)
    }

    // The same, for bringing up to date what a product read, on behalf of
    // `by`: nothing's recorded, since `by` didn't read it.
    pub fn refresh(&mut self, u: UnitId, by: Option<TxId>) -> Demand
    requires old(self).inv(),
    ensures final(self).inv(),
    {
        self.demand_as(u, by, false)
    }

    // The first unit `u` read that's out of date but may come out as it
    // was (a product that's stale, or being produced), provided nothing
    // read before it has changed: what it read later, it may not read any
    // more. None: produce `u` (something it read changed).
    fn stale_read(&mut self, u: UnitId) -> Option<UnitId>
    requires old(self).inv(), u < old(self).units.len(),
    ensures final(self).inv(), final(self).frames(old(self)),
    {
        let fuel = self.units.len();
        let ghost start = *self;
        let mut i: usize = 0;
        while i < self.units[u].deps.len()
        invariant
            u < self.units.len(),
            self.inv(),
            self.frames(&start),
            start.frames(old(self)),
        decreases self.units[u as int].deps.len() - i,
        {
            let d = self.units[u].deps[i];
            match self.check(d.unit, fuel) {
                Check::Fresh(v) => {
                    if v != d.version {
                        return None;
                    }
                }
                Check::Failed(v) => {
                    if v != d.version {
                        return None;
                    }
                }
                Check::Stale => return Some(d.unit),
                Check::Producing(_) => return Some(d.unit),
            }
            i = i + 1;
        }
        None
    }

    fn demand_as(&mut self, u: UnitId, by: Option<TxId>, record: bool) -> Demand
    requires old(self).inv(),
    ensures final(self).inv(),
    {
        let fuel = self.units.len();
        match self.check(u, fuel) {
            Check::Fresh(v) => {
                if let Some(b) = by {
                    if record {
                        self.record(b, u, v);
                    }
                }
                Demand::Ready(v)
            }
            Check::Failed(v) => {
                if let Some(b) = by {
                    if record {
                        self.record(b, u, v);
                    }
                }
                Demand::Failed
            }
            Check::Producing(t) => {
                if let Some(b) = by {
                    if b == t || self.reaches(t, b) {
                        return Demand::Deadlock;
                    }
                }
                self.add_wait(by, t);
                Demand::Wait(t)
            }
            Check::Stale => {
                if u >= self.units.len() {
                    return Demand::Failed;
                }
                let produced =
                    self.units[u].status == Status::Done || self.units[u].status == Status::Failed;
                if produced {
                    if let Some(d) = self.stale_read(u) {
                        return Demand::Refresh(d);
                    }
                }
                let t = self.txs.len();
                let after_failure = self.units[u].status == Status::Failed;
                self.txs.push(Tx {
                    unit: u,
                    reads: Vec::new(),
                    waits_on: Vec::new(),
                    open: true,
                    after_failure,
                });
                self.units[u].status = Status::Producing(t);
                self.add_wait(by, t);
                Demand::Produce(t)
            }
        }
    }

    // The production `t` succeeded: `changed` says whether its output
    // differs from what was there, `present` whether it produced the name
    // at all. Its read set becomes the unit's.
    pub fn commit(&mut self, t: TxId, changed: bool, present: bool)
    requires old(self).inv(), old(self).clock < u64::MAX,
    ensures
        final(self).inv(),
        t < old(self).txs.len() && old(self).txs@[t as int].open
            && (changed || old(self).txs@[t as int].after_failure) && present
            ==> final(self).units@[old(self).txs@[t as int].unit as int].version > old(self).clock,
    {
        if t >= self.txs.len() || !self.txs[t].open {
            return;
        }
        let u = self.txs[t].unit;
        let reads = self.txs[t].reads.clone();
        let new_version = changed || self.txs[t].after_failure;
        self.txs[t].open = false;
        self.txs[t].reads = Vec::new();
        self.units[u].deps = reads;
        self.units[u].status = Status::Done;
        if new_version {
            let c = self.tick();
            self.units[u].version = if present { c } else { ABSENT };
        }
        // (what it read was fresh when read; whether it still is, the next
        // check will tell)
        self.units[u].verified_at = 0;
    }

    // The production `t` failed: recorded, with what it read, so it isn't
    // tried again until something it read changes.
    pub fn fail(&mut self, t: TxId)
    requires old(self).inv(), old(self).clock < u64::MAX,
    ensures
        final(self).inv(),
        t < old(self).txs.len() && old(self).txs@[t as int].open
            ==> final(self).units@[old(self).txs@[t as int].unit as int].version > old(self).clock,
    {
        if t >= self.txs.len() || !self.txs[t].open {
            return;
        }
        let u = self.txs[t].unit;
        let reads = self.txs[t].reads.clone();
        self.txs[t].open = false;
        self.txs[t].reads = Vec::new();
        self.units[u].deps = reads;
        self.units[u].status = Status::Failed;
        let c = self.tick();
        self.units[u].version = c;
        self.units[u].verified_at = 0;
    }

    // The production `t` failed for a reason of the machine's, not of what
    // it read (the store's disk full, say): not made, then, so the next
    // read tries again, rather than failed until something it read changes.
    // A new version, as a failure gets: what's made next may come out the
    // same as what was kept before, and if what came before was a failure,
    // whatever read it must still be stale.
    pub fn abort(&mut self, t: TxId)
    requires old(self).inv(), old(self).clock < u64::MAX,
    ensures
        final(self).inv(),
        t < old(self).txs.len() && old(self).txs@[t as int].open
            ==> final(self).units@[old(self).txs@[t as int].unit as int].version > old(self).clock,
    {
        if t >= self.txs.len() || !self.txs[t].open {
            return;
        }
        let u = self.txs[t].unit;
        self.txs[t].open = false;
        self.txs[t].reads = Vec::new();
        self.units[u].status = Status::Missing;
        let c = self.tick();
        self.units[u].version = c;
        self.units[u].verified_at = 0;
    }

    // The product `u` is to be made again, whatever it read: what it made is
    // gone, say. Nothing is kept as fresh from before (a new epoch), as
    // what read `u` isn't now. Its version is kept, so if it's made the same
    // what read it is fresh again; but a failure gets a new one, as abort
    // gives: what's made next may come out the same as before the failure,
    // and whatever read the failure must still be stale. One that's being
    // produced is left alone, and so is a source.
    pub fn forget(&mut self, u: UnitId)
    requires old(self).inv(), old(self).clock < u64::MAX,
    ensures
        final(self).inv(),
        final(self).txs@ == old(self).txs@,
        final(self).units.len() == old(self).units.len(),
        // (no other unit changes)
        forall|i: int| 0 <= i < old(self).units.len() && i != u ==>
            final(self).units@[i] == old(self).units@[i],
        u < old(self).units.len() && old(self).units@[u as int].settled() ==> {
            &&& final(self).units@[u as int].status == Status::Missing
            &&& final(self).units@[u as int].deps@ == old(self).units@[u as int].deps@
            &&& old(self).units@[u as int].status == Status::Failed
                ==> final(self).units@[u as int].version > old(self).clock
            &&& old(self).units@[u as int].status != Status::Failed
                ==> final(self).units@[u as int].version == old(self).units@[u as int].version
            // (whatever is found fresh from now on is checked again)
            &&& forall|i: int| 0 <= i < final(self).units.len() ==>
                (#[trigger] final(self).units@[i]).verified_at < final(self).epoch
        },
        !(u < old(self).units.len() && old(self).units@[u as int].settled())
            ==> *final(self) == *old(self),
    {
        if u >= self.units.len() || !matches!(self.units[u].kind, Kind::Product) {
            return;
        }
        let failed = match self.units[u].status {
            Status::Done => false,
            Status::Failed => true,
            Status::Missing | Status::Producing(_) => return,
        };
        let c = self.tick();
        self.epoch = c;
        self.units[u].status = Status::Missing;
        if failed {
            self.units[u].version = c;
        }
    }

    // a production's own read: `u` at `version`, outside demand (the
    // maker's own files, which are always fresh sources or the product
    // that contains them)
    pub fn read_by(&mut self, t: TxId, u: UnitId)
    requires old(self).inv(),
    ensures final(self).inv(),
    {
        if u < self.units.len() {
            let v = self.units[u].version;
            self.record(t, u, v);
        }
    }

    pub fn tx_open(&self, t: TxId) -> bool {
        t < self.txs.len() && self.txs[t].open
    }
}

} // verus!

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loaded_unit_is_as_restore_leaves_one() {
        let mut c = Core::restore(Vec::new(), 9);
        let a = c.load(Unit {
            kind: Kind::Source,
            version: 4,
            status: Status::Done,
            deps: Vec::new(),
            verified_at: 3,
        });
        let b = c.load(Unit {
            kind: Kind::Product,
            version: 7,
            status: Status::Producing(2),
            deps: vec![Dep {
                unit: a,
                version: 4,
            }],
            verified_at: 3,
        });
        assert_eq!(
            (c.units[b].status, c.units[b].verified_at, c.clock),
            (Status::Missing, 0, 9)
        );
        // (fresh, once it's produced again: a product not made isn't)
        assert_eq!(c.check(a, 2), Check::Fresh(4));
        assert_eq!(c.check(b, 2), Check::Stale);
    }

    // produces `u` from outside, reading `reads` (sources, all fresh)
    fn produce(c: &mut Core, u: UnitId, reads: &[UnitId], changed: bool) {
        let t = match c.demand(u, None) {
            Demand::Produce(t) => t,
            d => panic!("expected a production, got {d:?}"),
        };
        for &r in reads {
            assert!(matches!(c.demand(r, Some(t)), Demand::Ready(_)));
        }
        c.commit(t, changed, true);
    }

    #[test]
    fn fresh_until_a_source_changes() {
        let mut c = Core::new();
        let s = c.add_source(true);
        let p = c.add_product();
        produce(&mut c, p, &[s], true);
        assert!(matches!(c.demand(p, None), Demand::Ready(_)));
        c.source_changed(s, true);
        assert!(matches!(c.demand(p, None), Demand::Produce(_)));
    }

    #[test]
    fn early_cutoff_stops_at_an_unchanged_product() {
        let mut c = Core::new();
        let s = c.add_source(true);
        let a = c.add_product();
        let b = c.add_product();
        produce(&mut c, a, &[s], true);
        produce(&mut c, b, &[a], true);
        c.source_changed(s, true);
        // b is stale (a might change) ...
        assert_eq!(c.check(b, 10), Check::Stale);
        // ... until a comes out the same
        produce(&mut c, a, &[s], false);
        assert!(matches!(c.demand(b, None), Demand::Ready(_)));
    }

    #[test]
    fn what_was_read_is_brought_up_to_date_first() {
        let mut c = Core::new();
        let s = c.add_source(true);
        let a = c.add_product();
        let b = c.add_product();
        produce(&mut c, a, &[s], true);
        produce(&mut c, b, &[a], true);
        c.source_changed(s, true);
        // reading b first: a, which it read, is brought up to date first ...
        assert_eq!(c.demand(b, None), Demand::Refresh(a));
        let t = match c.refresh(a, None) {
            Demand::Produce(t) => t,
            d => panic!("expected a production, got {d:?}"),
        };
        assert!(matches!(c.demand(s, Some(t)), Demand::Ready(_)));
        c.commit(t, false, true);
        // ... and comes out the same: b isn't produced
        assert!(matches!(c.demand(b, None), Demand::Ready(_)));
        // when it comes out different, b is
        c.source_changed(s, true);
        assert_eq!(c.demand(b, None), Demand::Refresh(a));
        produce(&mut c, a, &[s], true);
        assert!(matches!(c.demand(b, None), Demand::Produce(_)));
    }

    #[test]
    fn absence_is_recorded() {
        let mut c = Core::new();
        let s = c.add_source(false);
        let p = c.add_product();
        let t = match c.demand(p, None) {
            Demand::Produce(t) => t,
            _ => panic!(),
        };
        assert_eq!(c.demand(s, Some(t)), Demand::Ready(ABSENT));
        c.commit(t, true, true);
        assert!(matches!(c.demand(p, None), Demand::Ready(_)));
        c.source_changed(s, true);
        assert!(matches!(c.demand(p, None), Demand::Produce(_)));
    }

    #[test]
    fn readers_wait_and_cycles_deadlock() {
        let mut c = Core::new();
        let x = c.add_product();
        let y = c.add_product();
        let tx = match c.demand(x, None) {
            Demand::Produce(t) => t,
            _ => panic!(),
        };
        // a second outside reader waits
        assert_eq!(c.demand(x, None), Demand::Wait(tx));
        // producing x reads y, whose production reads x: a cycle
        let ty = match c.demand(y, Some(tx)) {
            Demand::Produce(t) => t,
            _ => panic!(),
        };
        assert_eq!(c.demand(x, Some(ty)), Demand::Deadlock);
        // and x reading itself
        assert_eq!(c.demand(x, Some(tx)), Demand::Deadlock);
    }

    #[test]
    fn restored_units_stay_fresh_until_a_source_changes() {
        let mut c = Core::new();
        let s = c.add_source(true);
        let p = c.add_product();
        produce(&mut c, p, &[s], true);
        let q = c.add_product();
        let tq = match c.demand(q, None) {
            Demand::Produce(t) => t,
            _ => panic!(),
        };
        let mut r = Core::restore(c.units.clone(), c.clock);
        assert!(matches!(r.demand(p, None), Demand::Ready(_)));
        // q was being produced: it's produced again
        assert!(tq < c.txs.len());
        assert!(matches!(r.demand(q, None), Demand::Produce(_)));
        r.source_changed(s, true);
        assert!(r.units[s].version > c.clock);
        assert!(matches!(r.demand(p, None), Demand::Produce(_)));
    }

    #[test]
    fn failures_are_cached_until_a_read_changes() {
        let mut c = Core::new();
        let s = c.add_source(true);
        let p = c.add_product();
        let q = c.add_product();
        let t = match c.demand(p, None) {
            Demand::Produce(t) => t,
            _ => panic!(),
        };
        assert!(matches!(c.demand(s, Some(t)), Demand::Ready(_)));
        c.fail(t);
        assert_eq!(c.demand(p, None), Demand::Failed);
        // q read the failure, and fails with it
        let tq = match c.demand(q, None) {
            Demand::Produce(t) => t,
            _ => panic!(),
        };
        assert_eq!(c.demand(p, Some(tq)), Demand::Failed);
        c.fail(tq);
        c.source_changed(s, true);
        // p succeeds, with the content it had before it failed: still a
        // new version, so q is tried again
        produce(&mut c, p, &[s], false);
        assert!(matches!(c.demand(q, None), Demand::Produce(_)));
    }

    #[test]
    fn a_forgotten_product_is_made_again() {
        let mut c = Core::new();
        let s = c.add_source(true);
        let p = c.add_product();
        let q = c.add_product();
        produce(&mut c, p, &[s], true);
        produce(&mut c, q, &[p], true);
        assert!(matches!(c.demand(q, None), Demand::Ready(_)));
        // (q was found fresh: not any more)
        c.forget(p);
        assert_eq!(c.demand(q, None), Demand::Refresh(p));
        // made the same: q is fresh again
        produce(&mut c, p, &[s], false);
        assert!(matches!(c.demand(q, None), Demand::Ready(_)));
        // made different: it isn't
        c.forget(p);
        produce(&mut c, p, &[s], true);
        assert!(matches!(c.demand(q, None), Demand::Produce(_)));
        // neither a source nor what's being produced is forgotten
        let before = (c.clock, c.units[s].version, c.units[q].status);
        c.forget(s);
        c.forget(q);
        assert_eq!(before, (c.clock, c.units[s].version, c.units[q].status));
    }

    #[test]
    fn what_read_a_forgotten_failure_is_stale() {
        let mut c = Core::new();
        let s = c.add_source(true);
        let p = c.add_product();
        let q = c.add_product();
        produce(&mut c, p, &[s], true);
        c.source_changed(s, true);
        let t = match c.demand(p, None) {
            Demand::Produce(t) => t,
            d => panic!("expected a production, got {d:?}"),
        };
        assert!(matches!(c.demand(s, Some(t)), Demand::Ready(_)));
        c.fail(t);
        // q reads the failure, and makes something all the same
        let tq = match c.demand(q, None) {
            Demand::Produce(t) => t,
            d => panic!("expected a production, got {d:?}"),
        };
        assert_eq!(c.demand(p, Some(tq)), Demand::Failed);
        c.commit(tq, true, true);
        // p comes out as it was before it failed: q read the failure
        c.forget(p);
        produce(&mut c, p, &[s], false);
        assert!(matches!(c.demand(q, None), Demand::Produce(_)));
    }

    #[test]
    fn an_aborted_production_is_tried_again() {
        let mut c = Core::new();
        let s = c.add_source(true);
        let p = c.add_product();
        let q = c.add_product();
        // p failed, and q read the failure
        let t = match c.demand(p, None) {
            Demand::Produce(t) => t,
            _ => panic!(),
        };
        assert!(matches!(c.demand(s, Some(t)), Demand::Ready(_)));
        c.fail(t);
        let tq = match c.demand(q, None) {
            Demand::Produce(t) => t,
            _ => panic!(),
        };
        assert_eq!(c.demand(p, Some(tq)), Demand::Failed);
        c.fail(tq);
        // p is tried again (a read changed), and aborted: with nothing it
        // read changed, it's tried again all the same
        c.source_changed(s, true);
        let t = match c.demand(p, None) {
            Demand::Produce(t) => t,
            d => panic!("expected a production, got {d:?}"),
        };
        assert!(matches!(c.demand(s, Some(t)), Demand::Ready(_)));
        c.abort(t);
        assert!(matches!(c.demand(p, None), Demand::Produce(_)));
        // and when it's made, the same as before it failed, q, which read
        // the failure, isn't fresh
        let t = match c.demand(p, None) {
            Demand::Wait(t) => t,
            d => panic!("expected a wait, got {d:?}"),
        };
        assert!(matches!(c.demand(s, Some(t)), Demand::Ready(_)));
        c.commit(t, false, true);
        assert!(matches!(c.demand(p, None), Demand::Ready(_)));
        assert!(matches!(c.demand(q, None), Demand::Produce(_)));
    }
}
