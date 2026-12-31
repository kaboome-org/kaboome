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

#[test]
fn no_edit_is_lost_when_a_record_is_damaged_more_than_once() {
    let env = |k: &str, or: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let runs = env("KB_RUNS", 150);
    for damages in 1..=env("KB_DAMAGES", 3) as usize {
        let failed: Vec<_> = (1..=runs).filter_map(|s| run(s, damages).err()).collect();
        println!("{damages} damages: {} of {runs} wrong\n{}", failed.len(), failed.join("\n"));
        assert!(failed.is_empty() || env("KB_ALL", 0) == 1, "{damages} damages, {} of {runs}:\n{}", failed.len(), failed.join("\n"));
    }
}
