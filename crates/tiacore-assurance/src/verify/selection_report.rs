use std::collections::HashSet;

use tiacore_core::canonical::sort_utf16;
use tiacore_wire::verification::TiaVerificationSelection;

use crate::sorted_unique;

pub(crate) fn selection_report(
    changed_files: &[String],
    expected: &HashSet<&str>,
    executed: &HashSet<&str>,
) -> TiaVerificationSelection {
    let mut changed_files = changed_files.to_vec();
    sort_utf16(&mut changed_files);
    let expected_test_ids = sorted_unique(expected.iter().map(|id| (*id).to_owned()));
    let executed_test_ids = sorted_unique(executed.iter().map(|id| (*id).to_owned()));
    let missed_test_ids: Vec<_> = expected_test_ids
        .iter()
        .filter(|id| !executed.contains(id.as_str()))
        .cloned()
        .collect();
    let unnecessary_test_ids: Vec<_> = executed_test_ids
        .iter()
        .filter(|id| !expected.contains(id.as_str()))
        .cloned()
        .collect();
    TiaVerificationSelection {
        changed_files,
        false_negative_rate: ratio(missed_test_ids.len() as u64, expected_test_ids.len() as u64)
            .unwrap_or(0.0),
        precision: ratio(
            (executed_test_ids.len() - unnecessary_test_ids.len()) as u64,
            executed_test_ids.len() as u64,
        ),
        expected_test_ids,
        executed_test_ids,
        missed_test_ids,
        unnecessary_test_ids,
    }
}

pub(crate) fn ratio(numerator: u64, denominator: u64) -> Option<f64> {
    (denominator != 0).then(|| numerator as f64 / denominator as f64)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::selection_report;

    #[test]
    fn selection_report_sorts_in_utf16_order_and_preserves_duplicate_changes() {
        let supplementary = "\u{10000}";
        let bmp = "\u{e000}";
        let report = selection_report(
            &[bmp.into(), supplementary.into(), bmp.into()],
            &HashSet::from([bmp, supplementary]),
            &HashSet::from([supplementary, "other"]),
        );
        assert_eq!(report.changed_files, [supplementary, bmp, bmp]);
        assert_eq!(report.expected_test_ids, [supplementary, bmp]);
        assert_eq!(report.missed_test_ids, [bmp]);
        assert_eq!(report.unnecessary_test_ids, ["other"]);
        assert_eq!(report.precision, Some(0.5));
        assert_eq!(report.false_negative_rate, 0.5);
    }
}
