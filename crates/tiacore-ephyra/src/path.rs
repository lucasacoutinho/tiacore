use ephyra::{gens, Gen, GenExt, Source};
use tiacore_core::path::{is_safe_relative_path, normalize_path, MAX_PATH_LENGTH};

fn draw_path(source: &mut Source) -> String {
    let parts = gens::one_of(vec![
        gens::string_len(gens::char(), 0..=12).boxed(),
        (|g: &mut Source| {
            (*g.pick(&[".", "..", "src", "a..b", "C:drive", "https:", "🌱", "\0"])).to_owned()
        })
        .boxed(),
    ]);
    match source.int(0..=5) {
        0 => source.draw(&gens::string()),
        1 => {
            let (unit, units) = *source.pick(&[("x", 1), ("🌱", 2)]);
            let at_limit = MAX_PATH_LENGTH / units;
            unit.repeat(source.int(at_limit - 1..=at_limit + 1))
        }
        _ => {
            let count = source.int(0..=source.size());
            let mut value = String::new();
            for index in 0..count {
                if index != 0 {
                    value.push_str(source.pick(&["/", "\\", "//"]));
                }
                value.push_str(&source.draw(&parts));
            }
            value
        }
    }
}

#[ephyra::generator(metrics = |value, size| path_metrics(value, size))]
fn paths() -> impl Gen<Value = String> {
    let strings = gens::string();
    draw_path
        .with_shrink(move |path, visit| strings.shrink(path, visit))
        .with_mutate(|path, source| {
            let token = *source.pick(&["/", "\\", "..", "/./", "C:", "\0", "🌱"]);
            let mut path = path.clone();
            let at = source.int(0..=path.len());
            path.insert_str(path.floor_char_boundary(at), token);
            path
        })
}

fn path_metrics(path: &str, _: usize) -> Vec<(&'static str, f64)> {
    // Count UTF-16 units and traversal segments. The indicator marks over-limit inputs.
    let units = path.encode_utf16().count();
    vec![
        ("UTF-16 units", units as f64),
        (
            "parent segments",
            path.split(['/', '\\']).filter(|part| *part == "..").count() as f64,
        ),
        ("over path limit", f64::from(units > MAX_PATH_LENGTH)),
    ]
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = paths())]
fn normalized_paths_are_safe_fixed_points(path: String) {
    let normalized = normalize_path(&path);
    ephyra::classify(normalized.is_ok(), "accepted");
    if let Ok(value) = normalized {
        assert!(is_safe_relative_path(&value));
        assert!(!value.starts_with('/'));
        assert!(!value.contains(['\\', '\0']));
        assert!(!matches!(value.as_bytes(), [first, b':', ..] if first.is_ascii_alphabetic()));
        assert!(value
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..")));
        assert_eq!(normalize_path(&value).as_ref(), Ok(&value));
    }
}
