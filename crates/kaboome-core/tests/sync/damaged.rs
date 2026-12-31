//! Records that are damaged at the provider more than once (#226).

use super::*;

/// Repeatable random numbers.
fn random(seed: u64) -> impl FnMut(u64) -> u64 {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    move |n| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 11) % n
    }
}

fn party(d: &Device) -> Event {
    match d.vault.snapshot().unwrap().remove("party") {
        Some(Item::Event(e)) => e,
        other => panic!("{other:?}"),
    }
}

/// Three devices, each editing only a field of its own, so the right result is known.
fn run(seed: u64, damages: usize) -> Result<(), String> {
    const STEPS: u64 = 14;
    let mut rnd = random(seed);
    let w = World::new(&format!("damaged-{damages}-{seed}"));
    let mut ds = ["a", "b", "c"].map(|n| w.device(n));
    ds[0].add(event("party"));
    for d in &mut ds {
        d.sync(&w, NOW);
    }
    let fields = |e: &Event| [e.summary.clone(), e.location.clone(), e.description.clone()];
    let mut want = fields(&party(&ds[0]));
    let mut log = vec![];
    let mut at: Vec<u64> = (0..damages).map(|_| 3 + rnd(STEPS - 5)).collect();
    at.sort_unstable();
    for n in 0..STEPS {
        if at.contains(&n) {
            damage(&w, &record_id(&ds[0], "party"));
            log.push("DAMAGE".into());
        }
        let i = rnd(3) as usize;
        if rnd(2) == 0 {
            let mut e = party(&ds[i]);
            let v = format!("{} {n}", ["title", "place", "notes"][i]);
            *[&mut e.summary, &mut e.location, &mut e.description][i] = v.clone();
            ds[i].vault.save_user_item(&Item::Event(e), false).unwrap();
            want[i] = v;
            log.push(format!("edit {i}"));
        } else {
            ds[i].sync(&w, NOW);
            log.push(format!("sync {i}"));
        }
    }
    let mut last = 0;
    for _ in 0..5 {
        last = ds.iter_mut().map(|d| d.sync(&w, NOW).pushed).sum();
    }
    for (i, d) in ds.iter().enumerate() {
        let got = fields(&party(d));
        if got != want {
            return Err(format!("seed {seed}, device {i}: {got:?}, not {want:?}: {}", log.join(", ")));
        }
    }
    if last != 0 {
        return Err(format!("seed {seed}: not at rest ({last}): {}", log.join(", ")));
    }
    Ok(())
}

/// Runs that lost an edit while a record noted only its last damage, and some more.
#[test]
fn no_edit_is_lost_when_a_record_is_damaged_more_than_once() {
    let runs = std::env::var("KB_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(8);
    let known = [(2, 14), (2, 65), (2, 111), (2, 342), (2, 1101), (3, 255), (3, 352), (4, 122)];
    let more = (1..=4).flat_map(|damages| (1..=runs).map(move |seed| (damages, seed)));
    let all: Vec<_> = known.into_iter().chain(more).collect();
    // Every device has a database of its own: slow on a disk, so side by side.
    let failed: Vec<String> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let part = all.iter().skip(n).step_by(8);
                s.spawn(move || part.filter_map(|&(damages, seed)| run(seed, damages).err()).collect::<Vec<_>>())
            })
            .collect();
        threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    assert!(failed.is_empty(), "{} of {}:\n{}", failed.len(), all.len(), failed.join("\n"));
}

/// Z released the details and took that back, and only the release reached Y. However often
/// the record is damaged then, and whoever edits it: nothing becomes readable again.
#[test]
fn a_release_taken_back_stays_so_however_often_the_record_is_damaged() {
    let runs = std::env::var("KB_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(6);
    // The first ones notice if a device that first hears of a damage does not hide the details.
    for seed in [35, 38, 60, 85, 87, 582].into_iter().chain(1..=runs) {
        let mut rnd = random(seed);
        let w = World::new(&format!("damaged-released-{seed}"));
        let mut ds = ["x", "y", "z"].map(|n| device_at(&w, n, office()));
        let busy = |e: Event| Event { also: vec![(Account::WORK, Visibility::Busy)], released: vec![], ..e };
        let Item::Event(e) = event("party") else { unreachable!() };
        ds[0].add(Item::Event(busy(Event { summary: DETAILS[0].into(), ..e })));
        for d in &mut ds {
            sync_bound(d, &w, office());
        }
        let before = stored(&ds[2], "party");
        let mut e = Event { also: also_at_work().also, ..before.clone() };
        ds[2].vault.release(&mut e, Some(&before), true).unwrap();
        ds[2].vault.save_user_item(&Item::Event(e), true).unwrap();
        sync_bound(&mut ds[2], &w, office());
        sync_bound(&mut ds[1], &w, office());
        assert_eq!(readable_in(&w), vec![Cal::Primary(office())], "seed {seed}");
        let e = busy(stored(&ds[2], "party"));
        ds[2].vault.save_user_item(&Item::Event(e), false).unwrap();
        sync_bound(&mut ds[2], &w, office());

        let mut log = vec![];
        for n in 0..12 {
            let i = rnd(3) as usize;
            match rnd(4) {
                0 => {
                    damage(&w, &record_id(&ds[0], "party"));
                    log.push("DAMAGE".to_owned());
                }
                1 => {
                    let e = Event { location: format!("place {n}"), ..stored(&ds[i], "party") };
                    ds[i].vault.save_user_item(&Item::Event(e), false).unwrap();
                    log.push(format!("edit {i}"));
                }
                _ => {
                    sync_bound(&mut ds[i], &w, office());
                    log.push(format!("sync {i}"));
                    assert_eq!(readable_in(&w), vec![], "seed {seed}: {log:?}");
                }
            }
        }
        for round in 0..4 {
            for d in &mut ds {
                let r = sync_bound(d, &w, office());
                assert_eq!(readable_in(&w), vec![], "seed {seed}, round {round}: {log:?}");
                assert!(round < 3 || r.pushed == 0, "seed {seed}, not at rest: {log:?}");
            }
        }
        for d in &ds {
            assert!(stored(d, "party").released.is_empty(), "seed {seed}: {log:?}");
        }
    }
}

/// The older versions noted with a record make it longer. If it does not fit any more, it is
/// sent without them, the event itself is not held up.
#[test]
fn a_long_event_is_sent_although_its_record_was_damaged_twice() {
    let mut rnd = random(1);
    // The last ones just fit without the notes.
    for len in [2_000, 20_000, 30_000, 32_000] {
        let w = World::new(&format!("damaged-long-{len}"));
        let [mut a, mut b] = ["a", "b"].map(|n| w.device(n));
        let Item::Event(e) = event("party") else { unreachable!() };
        // Nothing that could be compressed well.
        let description: String = (0..len).map(|_| char::from(b'0' + rnd(75) as u8)).filter(|c| *c != '\\').collect();
        a.add(Item::Event(Event { description: description.clone(), ..e }));
        a.sync(&w, NOW);
        b.sync(&w, NOW);
        for n in 0..2 {
            damage(&w, &record_id(&a, "party"));
            let d = if n == 0 { &mut a } else { &mut b };
            let e = Event { location: format!("place {n}"), ..party(d) };
            d.vault.save_user_item(&Item::Event(e), false).unwrap();
            let r = d.sync(&w, NOW);
            assert_eq!(r.pushed, 1, "{len}, damage {n}: {:?}", r.skipped);
        }
        for _ in 0..2 {
            a.sync(&w, NOW);
            b.sync(&w, NOW);
        }
        assert_eq!(a.sync(&w, NOW).pushed + b.sync(&w, NOW).pushed, 0, "{len}: at rest");
        for d in [&a, &b] {
            assert_eq!((party(d).location.as_str(), &party(d).description), ("place 1", &description), "{len}");
        }
    }
}
