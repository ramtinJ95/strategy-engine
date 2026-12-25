use super::*;
use crate::Side;

macro_rules! encode {
    ($($part:expr),+) => {{
        let mut section = Section::new("vector");
        $($part.feed(&mut section);)+
        section.finish()
    }};
}

#[test]
fn fingerprint_tags_absent_fields() {
    let some = Some(7u32);
    let none = None::<u32>;
    assert_ne!(encode!(some, none), encode!(none, some));
    assert_ne!(encode!(none), encode!(Some(0u32)));
}

#[test]
fn fingerprint_frames_variable_length_values() {
    assert_ne!(
        encode!(2usize, [0usize, 1], [2usize]),
        encode!(2usize, [0usize], [1usize, 2])
    );
    assert_ne!(encode!("ab", "c"), encode!("a", "bc"));
    let empty = Vec::<u32>::new();
    assert_ne!(encode!(empty), encode!(None::<[u32; 0]>));
    assert_ne!(encode!(empty, 7u32), encode!(7u32));
}

#[test]
fn fingerprint_v2_encoding_vector() {
    let mut s = Section::new("vector");
    0x12u8.feed(&mut s);
    true.feed(&mut s);
    0x3456u16.feed(&mut s);
    0x789abcdeu32.feed(&mut s);
    (-24i32).feed(&mut s);
    0x0123456789abcdefu64.feed(&mut s);
    259usize.feed(&mut s);
    (-0.0f32).feed(&mut s);
    (-0.0f64).feed(&mut s);
    1.25f32.feed(&mut s);
    (-2.5f64).feed(&mut s);
    "érable".feed(&mut s);
    Some(7u8).feed(&mut s);
    None::<u8>.feed(&mut s);
    [3u8, 5].as_slice().feed(&mut s);
    [8u8, 13].feed(&mut s);
    BTreeMap::from([("b".into(), 34u8), ("a".into(), 21)]).feed(&mut s);
    Side::South.feed(&mut s);
    assert_eq!(
        s.finish(),
        "6cc263edd7ae7116cd98fce87b792538c70b8159ca2578c7155228ea4f9f3fde"
    );
}
