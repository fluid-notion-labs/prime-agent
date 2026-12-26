/// Normalizes the last path segment and validates `^[a-z0-9]+(-[a-z0-9]+){1,4}$`.
///
/// Lowercasing, `.md` removal, separator replacement, and hyphen collapsing happen before validation; raw input need not match the grammar.
#[must_use]
pub fn normalize_label(raw: &str) -> Option<String> {
    let tail = raw.rsplit_once('/').map_or(raw, |(_, tail)| tail);
    let lowercase = tail.to_lowercase();
    let stem = lowercase.strip_suffix(".md").unwrap_or(lowercase.as_str());
    let mut label = String::with_capacity(stem.len());
    let mut segment_count = 0_usize;
    for segment in stem.split(['_', ' ', '-']) {
        if !segment.is_empty() {
            segment_count += 1;
            if !segment
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            {
                return None;
            }
            if !label.is_empty() {
                label.push('-');
            }
            label.push_str(segment);
        }
    }
    (2..=5).contains(&segment_count).then_some(label)
}

#[cfg(test)]
mod tests {
    use super::normalize_label;

    #[test]
    fn normalize_label_accepts_only_the_normalized_grammar() {
        let cases = [
            ("feat/Run_Report.md", Some("run-report")),
            ("Run_Report.MD", Some("run-report")),
            ("429-rate-limit", Some("429-rate-limit")),
            ("a-b-c-d-e", Some("a-b-c-d-e")),
            ("Alpha_ One", Some("alpha-one")),
            ("single", None),
            ("a-b-c-d-e-f", None),
            ("alpha-one!", None),
            ("alpha-β", None),
        ];
        let expected = cases.map(|(_, expected)| expected.map(str::to_string));
        let actual = cases.map(|(raw, _)| normalize_label(raw));
        assert_eq!(actual, expected);
    }
}
