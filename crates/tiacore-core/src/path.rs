use vstd::prelude::*;

verus! {

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Segment {
    Empty,
    Dot,
    DotDot,
    Name(usize),
}

pub open spec fn clean(segments: Seq<Segment>) -> bool {
    forall |i: int| 0 <= i < segments.len() ==> (#[trigger] segments[i]) is Name
}

pub open spec fn resolve(segments: Seq<Segment>) -> Option<Seq<Segment>>
    decreases segments.len()
{
    if segments.len() == 0 {
        Some(Seq::empty())
    } else {
        match resolve(segments.drop_last()) {
            None => None,
            Some(stack) => match segments.last() {
                Segment::Empty | Segment::Dot => Some(stack),
                Segment::DotDot => if stack.len() == 0 { None } else { Some(stack.drop_last()) },
                name => Some(stack.push(name)),
            },
        }
    }
}

pub open spec fn normalized(segments: Seq<Segment>) -> Option<Seq<Segment>> {
    match resolve(segments) {
        Some(stack) if stack.len() > 0 => Some(stack),
        _ => None,
    }
}

proof fn resolve_clean(segments: Seq<Segment>)
    ensures resolve(segments) is Some ==> clean(resolve(segments)->0)
    decreases segments.len()
{
    if segments.len() > 0 {
        resolve_clean(segments.drop_last());
        if let Some(stack) = resolve(segments.drop_last()) {
            match segments.last() {
                Segment::Empty | Segment::Dot => {},
                Segment::DotDot => {
                    if stack.len() > 0 {
                        assert(clean(stack.drop_last()));
                    }
                },
                Segment::Name(_) => {
                    assert(clean(stack.push(segments.last())));
                },
            }
        }
    }
}

pub proof fn normalize_clean(segments: Seq<Segment>, stack: Seq<Segment>)
    requires normalized(segments) == Some(stack)
    ensures clean(stack)
{
    resolve_clean(segments);
}

pub proof fn normalize_nonempty(segments: Seq<Segment>, stack: Seq<Segment>)
    requires normalized(segments) == Some(stack)
    ensures stack.len() > 0
{}

pub proof fn normalize_idem(segments: Seq<Segment>, stack: Seq<Segment>)
    requires normalized(segments) == Some(stack)
    ensures normalized(stack) == Some(stack)
{
    normalize_clean(segments, stack);
    normalize_nonempty(segments, stack);
    clean_resolves_to_self(stack);
}

pub proof fn parent_escape(segments: Seq<Segment>, at: int)
    requires
        0 <= at < segments.len(),
        resolve(segments.take(at)) == Some(Seq::<Segment>::empty()),
        segments[at] is DotDot,
    ensures normalized(segments) is None
{
    let prefix = segments.take(at + 1);
    assert(prefix.drop_last() =~= segments.take(at));
    assert(prefix.last() == segments[at]);
    assert(resolve(prefix) is None);
    escape_persists(segments, at + 1);
}

proof fn clean_resolves_to_self(segments: Seq<Segment>)
    requires clean(segments)
    ensures resolve(segments) == Some(segments)
    decreases segments.len()
{
    if segments.len() > 0 {
        let shorter = segments.drop_last();
        assert(clean(shorter));
        clean_resolves_to_self(shorter);
        assert(segments.last() is Name);
        assert(shorter.push(segments.last()) =~= segments);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SegmentRejection {
    Empty,
    Escape,
}

fn resolve_segments(segments: &[Segment]) -> (result: Result<Vec<Segment>, SegmentRejection>)
    ensures
        match result {
            Ok(stack) => normalized(segments@) == Some(stack@) && clean(stack@)
                && stack@.len() > 0 && normalized(stack@) == Some(stack@),
            Err(SegmentRejection::Empty) => resolve(segments@) == Some(Seq::<Segment>::empty()),
            Err(SegmentRejection::Escape) => resolve(segments@) is None,
        },
{
    let mut stack = Vec::new();
    let mut i = 0;
    while i < segments.len()
        invariant
            i <= segments@.len(),
            resolve(segments@.take(i as int)) == Some(stack@),
        decreases segments.len() - i,
    {
        let ghost prefix = segments@.take(i as int + 1);
        let ghost before = stack@;
        assert(prefix.drop_last() =~= segments@.take(i as int));
        assert(prefix.last() == segments@[i as int]);
        match segments[i] {
            Segment::Empty | Segment::Dot => {},
            Segment::DotDot => {
                if stack.is_empty() {
                    proof {
                        assert(resolve(prefix) is None);
                        escape_persists(segments@, i as int + 1);
                    }
                    return Err(SegmentRejection::Escape);
                }
                stack.pop();
                assert(stack@ =~= before.drop_last());
            },
            name => stack.push(name),
        }
        assert(resolve(prefix) == Some(stack@));
        i += 1;
    }
    assert(segments@.take(i as int) =~= segments@);
    if stack.is_empty() {
        assert(stack@ =~= Seq::<Segment>::empty());
        Err(SegmentRejection::Empty)
    } else {
        proof {
            normalize_clean(segments@, stack@);
            normalize_idem(segments@, stack@);
        }
        Ok(stack)
    }
}

proof fn escape_persists(segments: Seq<Segment>, prefix: int)
    requires 0 <= prefix <= segments.len(), resolve(segments.take(prefix)) is None
    ensures resolve(segments) is None
    decreases segments.len()
{
    if prefix < segments.len() {
        let shorter = segments.drop_last();
        assert(shorter.take(prefix) =~= segments.take(prefix));
        escape_persists(shorter, prefix);
    } else {
        assert(segments.take(prefix) =~= segments);
    }
}

#[allow(clippy::manual_ok_err)]
pub fn normalize_segments(segments: &[Segment]) -> (result: Option<Vec<Segment>>)
    ensures
        match result {
            Some(stack) => normalized(segments@) == Some(stack@) && clean(stack@)
                && stack@.len() > 0 && normalized(stack@) == Some(stack@),
            None => normalized(segments@) is None,
        },
{
    match resolve_segments(segments) {
        Ok(stack) => Some(stack),
        Err(_) => None,
    }
}

} // verus!

pub const MAX_PATH_LENGTH: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathRejection {
    Nul,
    TooLong,
    Absolute,
    Escape,
    Empty,
    Uri,
}

fn has_scheme(segment: &str) -> bool {
    let Some((scheme, _)) = segment.split_once(':') else {
        return false;
    };
    let mut chars = scheme.bytes();
    chars.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && chars.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

pub fn normalize_path(value: &str) -> Result<String, PathRejection> {
    if value.contains('\0') {
        return Err(PathRejection::Nul);
    }
    if value.encode_utf16().count() > MAX_PATH_LENGTH {
        return Err(PathRejection::TooLong);
    }
    if value.starts_with(['/', '\\']) {
        return Err(PathRejection::Absolute);
    }

    let names: Vec<_> = value.split(['/', '\\']).collect();
    let segments: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(index, segment)| match *segment {
            "" => Segment::Empty,
            "." => Segment::Dot,
            ".." => Segment::DotDot,
            _ => Segment::Name(index),
        })
        .collect();
    let kept = resolve_segments(&segments).map_err(|rejection| match rejection {
        SegmentRejection::Empty => PathRejection::Empty,
        SegmentRejection::Escape => PathRejection::Escape,
    })?;
    let names: Vec<_> = kept
        .into_iter()
        .map(|segment| match segment {
            Segment::Name(index) => names[index],
            _ => unreachable!("normalized segments are names"),
        })
        .collect();
    if has_scheme(names[0]) {
        return Err(PathRejection::Uri);
    }
    Ok(names.join("/"))
}

pub fn is_safe_relative_path(value: &str) -> bool {
    !value.is_empty()
        && !value.contains(['\0', '\\'])
        && !value.starts_with('/')
        && !matches!(value.as_bytes(), [first, b':', ..] if first.is_ascii_alphabetic())
        && !value.split('/').any(|segment| segment == "..")
}

pub fn is_safe_runner(value: &str) -> bool {
    is_safe_relative_path(value) && !value.contains("..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_segments_and_preserves_rejection_order() {
        assert_eq!(normalize_path("a\\.\\b//..//c"), Ok("a/c".into()));
        assert_eq!(normalize_path("a/../.."), Err(PathRejection::Escape));
        assert_eq!(normalize_path("a/.."), Err(PathRejection::Empty));
        assert_eq!(normalize_path("x/../a+b.1:file"), Err(PathRejection::Uri));
        assert_eq!(normalize_path("x/a:b"), Ok("x/a:b".into()));
        assert_eq!(normalize_path("\\\\a"), Err(PathRejection::Absolute));
        assert!(normalize_path(&"😀".repeat(2048)).is_ok());
        assert_eq!(
            normalize_path(&"😀".repeat(2049)),
            Err(PathRejection::TooLong)
        );
        assert_eq!(
            normalize_path(&format!("/{}\0", "x".repeat(4096))),
            Err(PathRejection::Nul)
        );
        assert!(is_safe_relative_path("a//./b..c"));
        assert!(!is_safe_runner("a//./b..c"));
        assert!(!is_safe_relative_path("C:file"));
        assert!(!is_safe_relative_path("a/../b"));
    }
}
