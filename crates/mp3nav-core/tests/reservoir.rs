use mp3nav_core::l3::reservoir::{Reservoir, RESERVOIR_BYTES};

fn fresh() -> Reservoir {
    Reservoir::default()
}

#[test]
fn starved_then_ok() {
    let mut r = fresh();
    assert_eq!(r.push_frame(5, &[1, 2, 3]), None);
    let rg = r.push_frame(3, &[4, 5]).expect("history is enough");
    assert_eq!(&r.bytes()[rg], &[1, 2, 3, 4, 5]);
}

#[test]
fn zero_begin() {
    let mut r = fresh();
    r.push_frame(0, &[9, 9]);
    let rg = r.push_frame(0, &[7, 8, 6]).unwrap();
    assert_eq!(&r.bytes()[rg], &[7, 8, 6]);
}

#[test]
fn history_capped_at_511() {
    let mut r = fresh();
    let mut n = 0u32;
    for _ in 0..30 {
        let f: Vec<u8> = (0..100).map(|i| ((n + i) % 251) as u8).collect();
        n += 100;
        r.push_frame(0, &f);
    }
    let x: Vec<u8> = (0..100).map(|i| ((n + i) % 251) as u8).collect();
    let rg = r.push_frame(511, &x).expect("511 held");
    assert_eq!(r.bytes()[rg.start], ((n - 511) % 251) as u8);
    assert_eq!(rg.len(), 611);
    let y = [1u8; 10];
    assert_eq!(r.push_frame(512, &y), None);
}

#[test]
fn largest_frame_fits() {
    let mut r = fresh();
    r.push_frame(0, &[3u8; 600]);
    let big = [5u8; 1405];
    let rg = r.push_frame(511, &big).expect("fits");
    assert_eq!(rg.len(), 1916);
    assert!(r.bytes().len() <= RESERVOIR_BYTES);
}

#[test]
fn reset_starves() {
    let mut r = fresh();
    r.push_frame(0, &[1, 2, 3]);
    r.reset();
    assert!(r.bytes().is_empty());
    assert_eq!(r.push_frame(1, &[4]), None);
}

#[test]
fn zero_valid() {
    let r: Reservoir = unsafe { core::mem::zeroed() };
    assert!(r.bytes().is_empty());
}

#[test]
fn oversize_frame_is_consistent_and_starved() {
    let mut r = fresh();
    r.push_frame(0, &[1u8; 300]);
    let big: Vec<u8> = (0..3000).map(|i| (i % 200) as u8).collect();
    assert_eq!(r.push_frame(0, &big), None);
    // Tail of the oversize frame is retained as history.
    assert_eq!(r.bytes().len(), RESERVOIR_BYTES);
    assert_eq!(r.bytes()[RESERVOIR_BYTES - 1], (2999 % 200) as u8);
    // Reservoir still usable afterwards.
    let rg = r.push_frame(4, &[0xAA]).unwrap();
    assert_eq!(rg.len(), 5);
}
