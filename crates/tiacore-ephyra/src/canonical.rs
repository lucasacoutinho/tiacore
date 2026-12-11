use std::cmp::Ordering::{Equal, Less};
use std::collections::BTreeSet;

use ephyra::{gens, Gen, GenExt, Source};
use tiacore_core::canonical::{cmp_utf16, dedup_sorted_utf16, sort_utf16};

fn ordered_chars() -> impl Gen<Value = char> {
    // Keep arbitrary scalars while deliberately crossing UTF-16's surrogate boundary.
    (|source: &mut Source| match source.int(0..=3) {
        0 => char::from_u32(source.int(0xe000..=0xffff)).unwrap(),
        1 => char::from_u32(source.int(0x10000..=0x10ffff)).unwrap(),
        _ => source.draw(&gens::char()),
    })
    .with_shrink(|value, visit| gens::char().shrink(value, visit))
}

#[ephyra::generator(metrics = |value, size| unicode_metrics(value, size))]
fn unicode_strings() -> impl Gen<Value = String> {
    gens::string_len(ordered_chars(), ..)
}

fn unicode_metrics(s: &str, _: usize) -> Vec<(&'static str, f64)> {
    // Raw counts show how length and the two UTF-16-sensitive classes grow with size.
    vec![
        ("UTF-16 units", s.encode_utf16().count() as f64),
        (
            "late BMP scalars",
            s.chars()
                .filter(|c| ('\u{e000}'..='\u{ffff}').contains(c))
                .count() as f64,
        ),
        (
            "supplementary scalars",
            s.chars().filter(|&c| c > '\u{ffff}').count() as f64,
        ),
    ]
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"))]
fn utf16_comparison_is_a_strict_order(
    #[ephyra(gen = unicode_strings())] a: String,
    #[ephyra(gen = unicode_strings())] b: String,
    #[ephyra(gen = unicode_strings())] c: String,
) {
    let encoded = |s: &str| s.encode_utf16().collect::<Vec<_>>();
    for (x, y, z) in [
        (&a, &b, &c),
        (&b, &c, &a),
        (&c, &a, &b),
        (&b, &a, &c),
        (&c, &b, &a),
        (&a, &c, &b),
    ] {
        let xy = cmp_utf16(x, y);
        assert_eq!(cmp_utf16(x, x), Equal);
        assert_eq!(xy, cmp_utf16(y, x).reverse());
        assert_eq!(xy == Equal, x == y);
        assert_eq!(xy, encoded(x).cmp(&encoded(y)));
        if xy == Less && cmp_utf16(y, z) == Less {
            assert_eq!(cmp_utf16(x, z), Less);
        }
    }

    // Equal prefixes force the ordering decision at the first surrogate.
    let bmp = format!("{a}\u{e000}");
    let supplementary = format!("{a}\u{10000}");
    assert_eq!(cmp_utf16(&supplementary, &bmp), Less);
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"))]
fn utf16_sort_and_dedup_preserve_exact_membership(
    #[ephyra(gen = gens::vec(unicode_strings()))] values: Vec<String>,
    #[ephyra(gen = unicode_strings())] duplicate: String,
) {
    let mut values = values;
    values.extend([
        duplicate.clone(),
        "\u{ffff}".into(),
        duplicate,
        "\u{10ffff}".into(),
    ]);
    let expected: BTreeSet<_> = values
        .iter()
        .map(|s| s.encode_utf16().collect::<Vec<_>>())
        .collect();
    sort_utf16(&mut values);
    dedup_sorted_utf16(&mut values);
    let actual: Vec<_> = values
        .iter()
        .map(|s| s.encode_utf16().collect::<Vec<_>>())
        .collect();
    assert!(actual.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(actual, expected.into_iter().collect::<Vec<_>>());
}
