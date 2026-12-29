//! Deterministic malformed frame corpus exercised by the normal test gate.
use super::*;
use crate::{MAX_FRAME, read_frame, write_frame};
#[test]
fn reject_truncated_unknown_or_oversize() {
    let mut seed = vec![];
    write_frame(&mut seed, &Hello::current()).unwrap();
    for i in 0..seed.len() {
        assert!(read_frame::<Hello>(&seed[..i]).is_err());
        for mask in [1, 127, 255] {
            let mut data = seed.clone();
            data[i] ^= mask;
            if let Ok(parsed) = read_frame::<Hello>(&data[..]) {
                let mut frame = vec![];
                write_frame(&mut frame, &parsed).unwrap();
                assert!(frame.len() <= MAX_FRAME + 4)
            }
            assert!(read_frame::<Command>(&data[..]).is_err());
        }
    }
    assert!(read_frame::<Command>(&u32::MAX.to_be_bytes()[..]).is_err());
}
#[test]
fn reject_unknown_image_sizes_before_allocating() {
    assert!(read_image(&u32::MAX.to_be_bytes()[..]).is_err());
    assert!(read_image(&[0u8; 4][..]).is_err());
    assert!(read_image(&[0, 0, 0, 5, 1][..]).is_err());
    let mut buf = vec![];
    write_image(&mut buf, b"image").unwrap();
    assert_eq!(read_image(&buf[..]).unwrap(), b"image");
}
