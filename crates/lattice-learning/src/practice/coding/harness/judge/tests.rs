use super::super::fake::case;
use super::super::python::Report;
use super::*;

fn judged(compare: CaseCompare, value: &str, expected: &str) -> CaseStatus {
    let case = ProblemCase {
        compare,
        ..case("case", ["0", "0"], Some(expected), false)
    };
    let report: Report = serde_json::from_value(serde_json::json!({ "value": value })).unwrap();
    case_result(&case, report).status
}

/// Each row is what a call returned, what its case expects, and whether they match.
fn check(compare: &CaseCompare, rows: &[(&str, &str, bool)]) {
    for (value, expected, matches) in rows {
        let wanted = if *matches {
            CaseStatus::Passed
        } else {
            CaseStatus::Failed
        };
        let status = judged(compare.clone(), value, expected);
        assert_eq!(status, wanted, "{value} against {expected}, {compare:?}");
    }
}

#[test]
fn exact_compares_the_way_python_does() {
    check(
        &CaseCompare::Exact,
        &[
            ("1", "1.0", true),
            ("True", "1", true),
            ("False", "0", true),
            ("True", "2", false),
            ("1", "'1'", false),
            ("'1'", "1", false),
            ("-0.0", "0", true),
            ("[1, 2]", "(1, 2)", false),
            ("[1, 2]", "[2, 1]", false),
            ("(1,)", "(1)", false),
            ("b'ab'", "'ab'", false),
            ("None", "False", false),
            ("set()", "{}", false),
            ("{1, 2}", "{2, 1.0}", true),
            ("{1, 2}", "frozenset({1, 2})", true),
            ("{1}", "{1, 1.0, True, 1+0j}", true),
            ("{-1.0, 1.0}", "{1.0, -1.0}", true),
            ("{-1.0, 1.0}", "{1.0}", false),
            ("{(1, 2)}", "{(1, 2.0)}", true),
            ("{'a': 1, 'b': 2}", "{'b': 2, 'a': 1.0}", true),
            ("{'a': 1}", "{'a': 2}", false),
            ("{1: 'b'}", "{1: 'a', 1.0: 'b'}", true),
            ("{'a', 'b'}", "{'a': 'b'}", false),
            ("(1+2j)", "1 + 2j", true),
            ("(1-2j)", "1 + 2j", false),
            ("(-0-2j)", "-2j", true),
            ("(2+0j)", "2", true),
            ("2j", "2", false),
            ("inf", "1e999", true),
            ("-inf", "inf", false),
            ("nan", "nan", true),
            ("1/2", "0.5", true),
            ("5/1", "5", true),
            ("1/10", "0.1", false),
            ("<>", "None", false),
            ("[<>]", "[1]", false),
        ],
    );
}

#[test]
fn whole_numbers_are_compared_exactly_however_big() {
    check(
        &CaseCompare::Exact,
        &[
            // 2**53 + 1 has no float, and 1e40 is not 10**40.
            ("9007199254740992.0", "9007199254740993", false),
            ("9007199254740992.0", "9007199254740992", true),
            ("1e+40", "10000000000000000000000000000000000000000", false),
            ("1e+40", "10000000000000000303786028427003666890752", true),
            (
                "-10000000000000000000000000000000000000001",
                "-10000000000000000000000000000000000000000",
                false,
            ),
            (
                "340282366920938463463374607431768211456",
                "0x1_00000000_00000000_00000000_00000000",
                true,
            ),
        ],
    );
}

#[test]
fn a_tolerance_covers_every_pair_of_numbers_and_nothing_else() {
    check(
        &CaseCompare::FloatWithin { tolerance: 1.0 },
        &[
            ("6", "5", true),
            ("7", "5", false),
            ("4.5", "5", true),
            ("[6, (4.0,)]", "([5], [5])", false),
            ("[6, (4.0,)]", "(5, [5])", true),
            ("[6]", "[5, 5]", false),
            ("11/2", "5", true),
            (
                "100000000000000000000000000000000000001",
                "100000000000000000000000000000000000000",
                true,
            ),
            (
                "100000000000000000000000000000000000002",
                "100000000000000000000000000000000000000",
                false,
            ),
            ("True", "1.0", true),
            ("True", "1.5", false),
            ("inf", "inf", true),
            ("inf", "5", false),
            ("nan", "5", false),
            ("'a'", "'a'", true),
            ("{6}", "{5}", false),
        ],
    );
    let tenth = CaseCompare::FloatWithin { tolerance: 0.1 };
    check(&tenth, &[("5.1", "5", true), ("5.2", "5", false)]);
}

#[test]
fn unordered_counts_elements_whatever_holds_them() {
    check(
        &CaseCompare::Unordered,
        &[
            ("[2, 1]", "[1, 2]", true),
            ("(2, 1)", "[1, 2]", true),
            ("{2, 1}", "[1, 2]", true),
            ("[2, 1.0]", "{1, 2}", true),
            ("[1, 1, 2]", "[1, 2, 2]", false),
            ("[1, 1]", "{1}", false),
            ("[{'b': 2, 'a': 1}, 3]", "[3, {'a': 1, 'b': 2}]", true),
            ("[[1, 2]]", "[[2, 1]]", false),
            ("'ab'", "['a', 'b']", false),
            ("'ba'", "'ab'", false),
            ("{'a': 1}", "['a']", false),
            ("{'a': 1}", "{'a': 1}", true),
            ("[<>]", "['x']", false),
            ("5", "5", true),
        ],
    );
}

#[test]
fn expected_values_read_as_python_literals() {
    check(
        &CaseCompare::Exact,
        &[
            ("16", "0X_10", true),
            ("15", "0o17", true),
            ("-5", "-0b1_01", true),
            ("1000", " 1_000 ", true),
            ("0.5", ".5", true),
            ("5", "5.", true),
            ("0.51", "+.5_1", true),
            ("0.001", "1E-3", true),
            ("[-1, 2]", "[ -1 ,2, ]", true),
            ("'AAé'", r"'A\x41\u00e9'", true),
            ("'a\tb\0c'", r"'a\tb\x00c'", true),
            (r"'\\d'", r"r'\d'", true),
            (r"'\\d'", r"'\d'", true),
            (r"b'\\d'", r"Rb'\d'", true),
            ("'ab'", "'a' \"b\"", true),
            ("'a\\nb'", "'''a\nb'''", true),
            ("'ab'", "'a\\\nb'", true),
            (r#"'it\'s'"#, r#""it's""#, true),
            (r"b'\x00\xff'", r"b'\400\377'", true),
            (r"b'\\u00e9'", r"b'\u00e9'", true),
        ],
    );
}

#[test]
fn what_is_not_a_literal_is_an_error_and_never_a_verdict() {
    for expected in [
        "",
        "1 2",
        "1 + 2",
        "True1",
        "-",
        "--1",
        "-a",
        ".",
        ".e5",
        "1e",
        "1__2",
        "1_",
        "1._5",
        "0x",
        "0x_",
        "0x1_",
        "0x10j",
        "1+j",
        "1--2j",
        "1+2j+3j",
        "[1",
        "[,]",
        "[1 2]",
        "{1: 2, 3}",
        "'a",
        "'a\nb'",
        r"'\x1'",
        r"'\u12'",
        r"'\ud800'",
        r"'\N{DASH}'",
        "b'é'",
        "'a' b'b'",
        "f'a'",
        "bytes([1])",
        "set(1, 2)",
        "[x for x in y]",
        "<>",
        "1/2",
    ] {
        assert_eq!(
            judged(CaseCompare::Exact, "1", expected),
            CaseStatus::Error,
            "{expected}"
        );
    }
}

#[test]
fn a_report_that_cannot_be_read_is_an_error() {
    let brackets = "[".repeat(100_000);
    let calls = "frozenset(".repeat(100_000);
    for value in ["", "[1", "1/0", "0.5/2", brackets.as_str(), calls.as_str()] {
        let status = judged(CaseCompare::Exact, value, "1");
        assert_eq!(status, CaseStatus::Error, "{:.20}", value);
    }
}

#[test]
fn only_cases_that_all_passed_or_ran_pass_a_run() {
    let run = |statuses: &[CaseStatus]| {
        let results: Vec<CaseResult> = statuses
            .iter()
            .map(|status| CaseResult {
                case_id: "case".into(),
                status: *status,
                actual: None,
                printed: String::new(),
                error: None,
                elapsed_ms: None,
            })
            .collect();
        run_passed(&results)
    };
    assert!(run(&[CaseStatus::Passed, CaseStatus::Ran]));
    assert!(!run(&[CaseStatus::Passed, CaseStatus::NotRun]));
    assert!(!run(&[]));
}
