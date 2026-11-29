//! The apps' saves (`lstore/apps.rs`, WS-FW-7) through the harness: commits of several keys, with the
//! Calculator's record beside them. `CALC`: the Calculator (two copies), else another app (one).

use super::flash::{Profile, TearFlash};
use super::lfs_store::SharedFlash;
use super::rng::Rng;
use super::runner::{run, Kind, Report, Subject};
use super::subjects::{payload, snapshot_len};
use super::{show, SEEDS, STEPS};
use crate::lstore::{apps::CALCULATOR, LfsStore, BLOCK};
use calc_core::services::StoreWrite;
use std::collections::BTreeMap;

/// `apps_limit` is 50 blocks here.
const BLOCKS: usize = 160;
const KEYS: [&str; 3] = ["calc/save", "session", "x"];
const RECORD: &[u8] = b"the old record";

type Store = LfsStore<SharedFlash<BLOCKS>, false>;

pub struct AppsSubject<const CALC: bool> {
    store: Option<Store>,
    flash: *mut TearFlash,
}

impl<const CALC: bool> AppsSubject<CALC> {
    const APP: &'static str = if CALC { CALCULATOR } else { "plisp/snake" };
}

impl<const CALC: bool> Drop for AppsSubject<CALC> {
    fn drop(&mut self) {
        self.store = None;
        if !self.flash.is_null() {
            // SAFETY: from `Box::into_raw` in `mount`; the store that used it is gone.
            drop(unsafe { Box::from_raw(self.flash) });
        }
    }
}

impl<const CALC: bool> Subject for AppsSubject<CALC> {
    /// A commit: each key, and its value (`None` = delete).
    type Op = Vec<(&'static str, Option<Vec<u8>>)>;
    type State = BTreeMap<&'static str, Vec<u8>>;
    const NAME: &'static str = if CALC { "app saves, Calculator" } else { "app saves, one copy" };
    const FLASH_BYTES: usize = BLOCKS * BLOCK;
    const ERASE_BYTES: usize = BLOCK;

    fn initial() -> Self::State {
        BTreeMap::new()
    }
    fn gen_op(rng: &mut Rng, step: usize) -> Self::Op {
        // The step in a value of each commit: no two states are the same.
        let mut op = vec![("step", Some((step as u32).to_le_bytes().to_vec()))];
        for _ in 0..rng.range(1, 3) {
            let key = KEYS[rng.below(3) as usize];
            let value = (rng.below(8) > 0).then(|| {
                let len = snapshot_len(rng, 20_000);
                payload(rng, step, len)
            });
            op.push((key, value));
        }
        op
    }
    fn next_state(prev: &Self::State, op: &Self::Op) -> Self::State {
        let mut s = prev.clone();
        for (k, v) in op {
            match v {
                Some(v) => s.insert(*k, v.clone()),
                None => s.remove(k),
            };
        }
        s
    }
    fn mount(flash: TearFlash) -> Self {
        let blank = {
            let mut page = [0u8; 64];
            flash.clone().read(0, &mut page).unwrap();
            page == [0xFF; 64]
        };
        let flash = Box::into_raw(Box::new(flash));
        let mut store = Store::open(SharedFlash::new(flash), false);
        if blank {
            store.save_state(RECORD).unwrap();
        }
        AppsSubject { store: Some(store), flash }
    }
    fn apply(&mut self, op: &Self::Op) -> bool {
        let mut w = op.iter().map(|(k, v)| Ok(StoreWrite { key: k.to_string(), value: v.clone() }));
        let r = self.store.as_mut().unwrap().app_commit(Self::APP, &mut w);
        if r.is_err() && !self.flash().is_dead() {
            println!("refused {r:?}");
        }
        r.is_ok()
    }
    fn observe(&mut self) -> Self::State {
        let s = self.store.as_mut().unwrap();
        KEYS.iter()
            .chain(&["step"])
            .filter_map(|k| s.app_get(Self::APP, k).map(|v| (*k, v)))
            .collect()
    }
    /// The record is there too, whatever happens to the apps' saves.
    fn observe_failed(&mut self) -> bool {
        self.store.as_mut().unwrap().load_state().as_deref() != Some(RECORD)
    }
    fn flash(&mut self) -> &mut TearFlash {
        // SAFETY: the box is ours, and the store uses it only inside its own calls.
        unsafe { &mut *self.flash }
    }
    fn unmount(mut self) -> TearFlash {
        self.store = None;
        let f = std::mem::replace(&mut self.flash, std::ptr::null_mut());
        // SAFETY: as in `Drop`, which now sees null.
        *unsafe { Box::from_raw(f) }
    }
}

fn quiet<const CALC: bool>(seeds: std::ops::Range<u64>) {
    for p in [Profile::Clean, Profile::Risk2NoLate] {
        let r = run::<AppsSubject<CALC>>(p, seeds.clone(), STEPS);
        show(&r);
        assert!(r.cuts > 10 * (seeds.end - seeds.start), "{r}");
        assert_eq!((r.total_failures(), r.twin_misses, r.stuck_lost), (0, 0, 0), "{r}");
    }
}

/// Late cuts: an app's one copy may be lost, but the store never refuses and the rates stay low.
fn risk2<const CALC: bool>(seeds: std::ops::Range<u64>, max_total: f64) -> Report {
    let r = run::<AppsSubject<CALC>>(Profile::Risk2, seeds, STEPS);
    show(&r);
    println!("per 100 cuts: {:.2}", r.per_100_cuts(r.total_failures()));
    assert_eq!((r.twin_misses, r.count(Kind::Stuck), r.stuck_lost), (0, 0, 0), "{r}");
    assert!(r.per_100_cuts(r.total_failures()) < max_total, "{r}");
    r
}

/// Failures per 100 late cuts. Measured 2026-11-25, seven sets of seeds: 0.65 to 1.05, and 3.46 to 7.05.
const CALC_MAX: f64 = 2.0;
const ONE_MAX: f64 = 9.0;
const FEW: std::ops::Range<u64> = 0..6;

#[test]
fn lfs_store_apps_survive_every_cut_that_is_not_late() {
    quiet::<true>(FEW);
    quiet::<false>(FEW);
}

#[test]
fn lfs_store_apps_late_cuts() {
    risk2::<true>(FEW, CALC_MAX);
    risk2::<false>(FEW, ONE_MAX);
}

#[test]
#[ignore = "long; run with --ignored in release after any change to lstore"]
fn lfs_store_apps_on_many_seeds() {
    quiet::<true>(SEEDS);
    quiet::<false>(SEEDS);
    for seeds in [48..96, 0..48, 96..144, 144..192, 192..288, 288..384, 384..480u64] {
        risk2::<true>(seeds.clone(), CALC_MAX);
        risk2::<false>(seeds, ONE_MAX);
    }
}
