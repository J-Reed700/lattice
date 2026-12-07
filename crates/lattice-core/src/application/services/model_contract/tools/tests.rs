use super::super::shown::Drawn;
use super::*;
use proptest::prelude::*;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Quick,
    Careful,
}

impl Vocabulary for Mode {
    const WORDS: &'static [(&'static str, Self)] =
        &[("quick", Mode::Quick), ("careful", Mode::Careful)];
}

struct Shape {
    name: &'static str,
}

impl Kind for Shape {
    const PREFIX: &'static str = "s";
    const DRAWN: Drawn = Drawn::Number;
    type Ref = String;

    fn reference(&self) -> String {
        self.name.to_owned()
    }
}

struct Colour {
    name: &'static str,
}

impl Kind for Colour {
    const PREFIX: &'static str = "c";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = String;

    fn reference(&self) -> String {
        self.name.to_owned()
    }
}

const NAMES: [&str; 10] = [
    "query",
    "mode",
    "shape",
    "count",
    "strict",
    "note",
    "second_mode",
    "other_shape",
    "shapes",
    "extra",
];

fn parameters() -> Parameters {
    Parameters::new()
        .text("query", "What to look for.")
        .choice::<Mode>("mode", "How to look.")
        .handle::<Shape>("shape", "A shape shown earlier.")
        .quantity("count", "How many.")
        .flag("strict", "Only exact matches.")
        .optional_text("note", "An extra note.")
        .optional_choice::<Mode>("second_mode", "Another way.")
        .optional_handle::<Shape>("other_shape", "Another shape.")
        .handles::<Shape>("shapes", "Shapes to compare.")
}

fn scope() -> Scope {
    let shapes = [
        Shape { name: "circle" },
        Shape { name: "square" },
        Shape { name: "triangle" },
    ];
    let mut scope = Scope::for_question();
    {
        let mut showing = scope.request();
        showing.show(&shapes).unwrap();
        showing.show(&[Colour { name: "red" }]).unwrap();
    }
    scope
}

#[test]
fn schema_of_one_parameter_of_each_kind() {
    let schema = Parameters::new()
        .text("query", "What to look for.")
        .choice::<Mode>("mode", "How to look.")
        .handle::<Shape>("shape", "A shape shown earlier.")
        .quantity("count", "How many.")
        .flag("strict", "Only exact matches.")
        .schema();
    assert_eq!(
        schema.as_json(),
        &json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "What to look for."},
                "mode": {"type": "string", "description": "How to look.", "enum": ["quick", "careful"]},
                "shape": {"type": "string", "description": "A shape shown earlier."},
                "count": {"type": "integer", "description": "How many."},
                "strict": {"type": "boolean", "description": "Only exact matches."},
            },
            "required": ["query", "mode", "shape"],
            "additionalProperties": false,
        })
    );
}

#[test]
fn schema_lists_properties_in_the_order_added() {
    let schema = parameters().schema();
    let properties = schema.as_json()["properties"].as_object().unwrap();
    let names: Vec<&str> = properties.keys().map(String::as_str).collect();
    assert_eq!(names, NAMES[..9]);
}

#[test]
fn a_handle_has_no_enum_in_its_schema() {
    let schema = parameters().schema();
    assert!(schema.as_json()["properties"]["shape"]
        .get("enum")
        .is_none());
}

#[test]
fn a_tool_with_no_parameters_has_an_empty_object_schema() {
    assert_eq!(
        Parameters::new().schema().as_json(),
        &json!({"type": "object", "properties": {}, "required": [], "additionalProperties": false})
    );
}

#[test]
fn text_reads_a_string_and_trims_it() {
    let parameters = parameters();
    let scope = scope();
    let arguments = json!({"query": "  round things  "});
    let read = parameters.read(&arguments, &scope);
    assert_eq!(read.text("query"), Ok("round things".to_owned()));
}

#[test]
fn text_that_is_empty_missing_or_null_is_an_error_asking_for_it() {
    let parameters = parameters();
    let scope = scope();
    for arguments in [
        json!({"query": "   "}),
        json!({}),
        json!({"query": null}),
        json!([1, 2]),
        json!("query"),
    ] {
        let read = parameters.read(&arguments, &scope);
        let error = read.text("query").unwrap_err();
        assert!(
            error.0.starts_with("Give `query`: What to look for."),
            "{error:?}"
        );
    }
}

#[test]
fn text_that_is_not_a_string_is_an_error_naming_the_parameter_and_the_value() {
    let parameters = parameters();
    let scope = scope();
    for value in [json!(4), json!(true), json!(["a"]), json!({"q": 1})] {
        let arguments = json!({"query": value.clone()});
        let error = parameters
            .read(&arguments, &scope)
            .text("query")
            .unwrap_err();
        assert!(error.0.contains("`query`"), "{value}: {error:?}");
        assert!(error.0.contains(&value.to_string()), "{value}: {error:?}");
        assert!(!error.0.starts_with("Give"), "{value}: {error:?}");
    }
}

#[test]
fn optional_text_is_none_when_empty_or_absent() {
    let parameters = parameters();
    let scope = scope();
    let given = json!({"note": " a note "});
    assert_eq!(
        parameters.read(&given, &scope).optional_text("note"),
        Ok(Some("a note".to_owned()))
    );
    for arguments in [
        json!({"note": ""}),
        json!({"note": "  "}),
        json!({}),
        json!({"note": null}),
    ] {
        assert_eq!(
            parameters.read(&arguments, &scope).optional_text("note"),
            Ok(None),
            "{arguments}"
        );
    }
}

#[test]
fn optional_text_that_is_not_a_string_is_an_error_not_an_omission() {
    let parameters = parameters();
    let scope = scope();
    for value in [json!(42), json!(false), json!(["a note"])] {
        let arguments = json!({"note": value.clone()});
        let error = parameters
            .read(&arguments, &scope)
            .optional_text("note")
            .unwrap_err();
        assert!(error.0.contains("`note`"), "{value}: {error:?}");
        assert!(error.0.contains(&value.to_string()), "{value}: {error:?}");
    }
}

#[test]
fn choice_reads_exactly_one_word() {
    let parameters = parameters();
    let scope = scope();
    let arguments = json!({"mode": "careful"});
    assert_eq!(
        parameters.read(&arguments, &scope).choice::<Mode>("mode"),
        Ok(Mode::Careful)
    );
    let loose = json!({"mode": " quick "});
    assert_eq!(
        parameters.read(&loose, &scope).choice::<Mode>("mode"),
        Ok(Mode::Quick)
    );
}

#[test]
fn a_choice_outside_the_words_lists_them() {
    let parameters = parameters();
    let scope = scope();
    for arguments in [
        json!({"mode": "slow"}),
        json!({"mode": "Quick"}),
        json!({"mode": 3}),
        json!({}),
    ] {
        let error = parameters
            .read(&arguments, &scope)
            .choice::<Mode>("mode")
            .unwrap_err();
        assert!(error.0.contains("quick, careful"), "{error:?}");
    }
}

#[test]
fn optional_choice_is_none_when_absent_and_an_error_when_wrong() {
    let parameters = parameters();
    let scope = scope();
    for arguments in [
        json!({}),
        json!({"second_mode": null}),
        json!({"second_mode": ""}),
    ] {
        assert_eq!(
            parameters
                .read(&arguments, &scope)
                .optional_choice::<Mode>("second_mode"),
            Ok(None)
        );
    }
    let good = json!({"second_mode": "quick"});
    assert_eq!(
        parameters
            .read(&good, &scope)
            .optional_choice::<Mode>("second_mode"),
        Ok(Some(Mode::Quick))
    );
    let wrong = json!({"second_mode": "slow"});
    assert!(parameters
        .read(&wrong, &scope)
        .optional_choice::<Mode>("second_mode")
        .is_err());
}

#[test]
fn a_handle_resolves_with_or_without_brackets() {
    let parameters = parameters();
    let scope = scope();
    for written in ["s2", "[s2]", " [s2] ", "[ s2 ]"] {
        let arguments = json!({"shape": written});
        let picked = parameters
            .read(&arguments, &scope)
            .handle::<Shape>("shape")
            .unwrap();
        assert_eq!(picked.reference, "square", "{written}");
        assert_eq!(picked.handle.written(), "s2");
    }
}

#[test]
fn an_unknown_handle_is_an_error_and_not_a_panic() {
    let parameters = parameters();
    let scope = scope();
    for written in [
        "s9", "[s9]", "c1", "s0", "s", "[s2", "s2]", "[[s2]]", "square", "",
    ] {
        let arguments = json!({"shape": written});
        let error = parameters
            .read(&arguments, &scope)
            .handle::<Shape>("shape")
            .unwrap_err();
        assert!(!error.0.is_empty());
        if !written.is_empty() {
            assert!(
                error.0.contains("names nothing shown in this conversation"),
                "{error:?}"
            );
            assert!(error.0.contains("earlier tool result"), "{error:?}");
        }
    }
}

#[test]
fn a_missing_handle_names_the_parameter() {
    let parameters = parameters();
    let scope = scope();
    let arguments = json!({});
    let error = parameters
        .read(&arguments, &scope)
        .handle::<Shape>("shape")
        .unwrap_err();
    assert!(error.0.starts_with("Give `shape`:"), "{error:?}");
}

#[test]
fn an_optional_handle_is_none_when_absent_and_an_error_when_unknown() {
    let parameters = parameters();
    let scope = scope();
    let absent = json!({});
    assert!(matches!(
        parameters
            .read(&absent, &scope)
            .optional_handle::<Shape>("other_shape"),
        Ok(None)
    ));
    let known = json!({"other_shape": "[s3]"});
    let picked = parameters
        .read(&known, &scope)
        .optional_handle::<Shape>("other_shape")
        .unwrap()
        .unwrap();
    assert_eq!(picked.reference, "triangle");
    let unknown = json!({"other_shape": "s7"});
    assert!(parameters
        .read(&unknown, &scope)
        .optional_handle::<Shape>("other_shape")
        .is_err());
}

/// What a handle parameter is given that no name can be.
fn not_names() -> [Value; 4] {
    [
        json!(3),
        json!(true),
        json!(["s3"]),
        json!({"handle": "s3"}),
    ]
}

/// Asserts that `error` names the parameter and the value written, and is not the missing-parameter error.
fn assert_names_what_was_written(error: &ArgumentError, parameter: &str, value: &Value) {
    assert!(
        error.0.contains(&format!("`{parameter}`")),
        "{value}: {error:?}"
    );
    assert!(error.0.contains(&value.to_string()), "{value}: {error:?}");
    assert!(!error.0.starts_with("Give"), "{value}: {error:?}");
}

#[test]
fn a_required_handle_given_as_anything_but_a_string_is_an_error_and_not_a_missing_one() {
    let parameters = parameters();
    let scope = scope();
    for value in not_names() {
        let arguments = json!({"shape": value.clone()});
        let error = parameters
            .read(&arguments, &scope)
            .handle::<Shape>("shape")
            .unwrap_err();
        assert_names_what_was_written(&error, "shape", &value);
    }
}

#[test]
fn an_optional_handle_given_as_anything_but_a_string_is_an_error_and_not_an_omission() {
    let parameters = parameters();
    let scope = scope();
    for value in not_names() {
        let arguments = json!({"other_shape": value.clone()});
        let error = parameters
            .read(&arguments, &scope)
            .optional_handle::<Shape>("other_shape")
            .unwrap_err();
        assert_names_what_was_written(&error, "other_shape", &value);
    }
}

#[test]
fn a_blank_handle_is_an_omission() {
    let parameters = parameters();
    let scope = scope();
    for blank in [json!(null), json!(""), json!("  ")] {
        let arguments = json!({"shape": blank.clone(), "other_shape": blank.clone()});
        let read = parameters.read(&arguments, &scope);
        assert!(
            matches!(read.optional_handle::<Shape>("other_shape"), Ok(None)),
            "{blank}"
        );
        let error = read.handle::<Shape>("shape").unwrap_err();
        assert!(error.0.starts_with("Give `shape`:"), "{blank}: {error:?}");
    }
}

#[test]
fn a_list_of_handles_is_an_optional_array_of_strings_in_the_schema() {
    let schema = Parameters::new()
        .handles::<Shape>("shapes", "The shapes to compare, shown earlier.")
        .schema();
    assert_eq!(
        schema.as_json(),
        &json!({
            "type": "object",
            "properties": {
                "shapes": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "The shapes to compare, shown earlier."
                },
            },
            "required": [],
            "additionalProperties": false,
        })
    );
}

#[test]
fn a_list_of_handles_resolves_each_item_in_the_order_written() {
    let parameters = parameters();
    let scope = scope();
    let arguments = json!({"shapes": ["[s3]", "s1", " [ s3 ] "]});
    let picked = parameters
        .read(&arguments, &scope)
        .handles::<Shape>("shapes")
        .unwrap();
    let references: Vec<&str> = picked.iter().map(|p| p.reference.as_str()).collect();
    assert_eq!(references, ["triangle", "circle", "triangle"]);
}

#[test]
fn an_absent_or_empty_list_of_handles_names_nothing() {
    let parameters = parameters();
    let scope = scope();
    for arguments in [json!({}), json!({"shapes": null}), json!({"shapes": []})] {
        let picked = parameters
            .read(&arguments, &scope)
            .handles::<Shape>("shapes")
            .unwrap();
        assert!(picked.is_empty(), "{arguments}");
    }
}

#[test]
fn a_list_of_handles_with_an_item_that_is_not_a_string_is_an_error_naming_the_parameter() {
    let parameters = parameters();
    let scope = scope();
    for item in [json!(3), json!(true), json!(["s1"]), json!(null)] {
        let arguments = json!({"shapes": ["s1", item.clone()]});
        let error = parameters
            .read(&arguments, &scope)
            .handles::<Shape>("shapes")
            .unwrap_err();
        assert!(error.0.contains("`shapes`"), "{item}: {error:?}");
        assert!(error.0.contains(&item.to_string()), "{item}: {error:?}");
    }
}

#[test]
fn a_list_of_handles_with_a_name_nothing_was_shown_under_is_an_error_naming_the_parameter() {
    let parameters = parameters();
    let scope = scope();
    for item in ["[s9]", "s0", "c1", "circle", ""] {
        let arguments = json!({"shapes": ["s1", item]});
        let error = parameters
            .read(&arguments, &scope)
            .handles::<Shape>("shapes")
            .unwrap_err();
        assert!(error.0.contains("`shapes`"), "{item}: {error:?}");
        assert!(
            error.0.contains("names nothing shown in this conversation"),
            "{item}: {error:?}"
        );
    }
}

#[test]
fn a_list_of_handles_that_is_not_a_list_is_an_error_naming_the_parameter() {
    let parameters = parameters();
    let scope = scope();
    for value in [json!("s1"), json!(3), json!({"s1": true})] {
        let arguments = json!({"shapes": value.clone()});
        let error = parameters
            .read(&arguments, &scope)
            .handles::<Shape>("shapes")
            .unwrap_err();
        assert!(error.0.contains("`shapes`"), "{value}: {error:?}");
        assert!(error.0.contains(&value.to_string()), "{value}: {error:?}");
    }
}

#[test]
fn a_list_of_handles_the_tool_does_not_declare_as_that_kind_is_an_error() {
    let parameters = parameters();
    let scope = scope();
    let arguments = json!({"shapes": ["s1"], "other": ["c1"]});
    let read = parameters.read(&arguments, &scope);
    for error in [
        read.handles::<Colour>("shapes").unwrap_err(),
        read.handles::<Shape>("other").unwrap_err(),
        read.handles::<Shape>("shape").unwrap_err(),
    ] {
        assert!(
            error.0.contains("is not one of this tool's parameters"),
            "{error:?}"
        );
    }
}

#[test]
fn quantity_reads_integers_floats_and_strings() {
    let parameters = parameters();
    let scope = scope();
    for (value, expected) in [
        (json!(5), 5),
        (json!(5.0), 5),
        (json!("5"), 5),
        (json!(" 5 "), 5),
        (json!("5.0"), 5),
        (json!(8e0), 8),
    ] {
        let arguments = json!({"count": value});
        assert_eq!(
            parameters
                .read(&arguments, &scope)
                .quantity("count", 3, 1, 10),
            Ok(expected),
            "{value}"
        );
    }
}

#[test]
fn quantity_clamps_into_its_range() {
    let parameters = parameters();
    let scope = scope();
    for (value, expected) in [
        (json!(0), 2),
        (json!(-4), 2),
        (json!(99), 10),
        (json!(1e300), 10),
        (json!(-1e300), 2),
        (json!(u64::MAX), 10),
        (json!(i64::MIN), 2),
    ] {
        let arguments = json!({"count": value});
        assert_eq!(
            parameters
                .read(&arguments, &scope)
                .quantity("count", 3, 2, 10),
            Ok(expected),
            "{value}"
        );
    }
}

#[test]
fn quantity_defaults_when_not_a_whole_number() {
    let parameters = parameters();
    let scope = scope();
    for arguments in [
        json!({}),
        json!({"count": null}),
        json!({"count": 2.5}),
        json!({"count": "many"}),
        json!({"count": true}),
        json!({"count": [4]}),
    ] {
        assert_eq!(
            parameters
                .read(&arguments, &scope)
                .quantity("count", 3, 1, 10),
            Ok(3)
        );
    }
}

#[test]
fn a_default_outside_the_range_is_clamped_too() {
    let parameters = parameters();
    let scope = scope();
    let arguments = json!({});
    let read = parameters.read(&arguments, &scope);
    assert_eq!(read.quantity("count", 50, 1, 10), Ok(10));
    assert_eq!(read.quantity("count", 0, 4, 10), Ok(4));
}

#[test]
fn a_reversed_range_does_not_panic() {
    let parameters = parameters();
    let scope = scope();
    let arguments = json!({"count": 7});
    assert_eq!(
        parameters
            .read(&arguments, &scope)
            .quantity("count", 3, 10, 2),
        Ok(7)
    );
}

#[test]
fn flag_is_true_only_for_true_and_the_string_true() {
    let parameters = parameters();
    let scope = scope();
    for (value, expected) in [
        (json!(true), true),
        (json!("true"), true),
        (json!(false), false),
        (json!("false"), false),
        (json!("yes"), false),
        (json!(1), false),
        (json!(null), false),
    ] {
        let arguments = json!({"strict": value});
        assert_eq!(
            parameters.read(&arguments, &scope).flag("strict"),
            Ok(expected),
            "{value}"
        );
    }
    let absent = json!({});
    assert_eq!(parameters.read(&absent, &scope).flag("strict"), Ok(false));
}

/// What each reader says for a name the tool does not declare, whether the
/// model wrote it or not.
fn refusals_of_an_undeclared(read: &Arguments<'_>) -> Vec<(&'static str, ArgumentError)> {
    vec![
        ("text", read.text("extra").unwrap_err()),
        ("optional_text", read.optional_text("extra").unwrap_err()),
        ("choice", read.choice::<Mode>("extra").unwrap_err()),
        (
            "optional_choice",
            read.optional_choice::<Mode>("extra").unwrap_err(),
        ),
        ("handle", read.handle::<Shape>("extra").unwrap_err()),
        (
            "optional_handle",
            read.optional_handle::<Shape>("extra").unwrap_err(),
        ),
        ("handles", read.handles::<Shape>("extra").unwrap_err()),
        ("quantity", read.quantity("extra", 3, 1, 10).unwrap_err()),
        ("flag", read.flag("extra").unwrap_err()),
    ]
}

#[test]
fn a_name_the_tool_does_not_declare_is_an_error_for_every_reader() {
    let parameters = parameters();
    let scope = scope();
    for arguments in [json!({"extra": "x"}), json!({})] {
        let read = parameters.read(&arguments, &scope);
        for (reader, error) in refusals_of_an_undeclared(&read) {
            assert_eq!(
                error,
                undeclared("extra"),
                "{reader} on {arguments}: {error:?}"
            );
        }
    }
}

#[test]
fn a_parameter_read_as_another_kind_is_an_error_for_every_reader() {
    let parameters = parameters();
    let scope = scope();
    let arguments =
        json!({"query": "x", "count": 4, "strict": true, "shape": "s1", "mode": "quick"});
    let read = parameters.read(&arguments, &scope);
    let refused = [
        ("text", read.text("count").unwrap_err()),
        ("optional_text", read.optional_text("shape").unwrap_err()),
        ("choice", read.choice::<Mode>("query").unwrap_err()),
        (
            "optional_choice",
            read.optional_choice::<Mode>("query").unwrap_err(),
        ),
        ("handle", read.handle::<Shape>("query").unwrap_err()),
        (
            "another handle",
            read.handle::<Colour>("shape").unwrap_err(),
        ),
        (
            "optional_handle",
            read.optional_handle::<Colour>("shape").unwrap_err(),
        ),
        ("handles", read.handles::<Shape>("shape").unwrap_err()),
        ("quantity", read.quantity("query", 3, 1, 10).unwrap_err()),
        ("flag", read.flag("count").unwrap_err()),
    ];
    for (reader, error) in refused {
        assert!(
            error.0.contains("is not one of this tool's parameters"),
            "{reader}: {error:?}"
        );
    }
}

fn arbitrary_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<f64>().prop_map(|number| serde_json::Number::from_f64(number)
            .map(Value::Number)
            .unwrap_or(Value::Null)),
        prop_oneof![
            Just("s1".to_owned()),
            Just("[s2]".to_owned()),
            Just("quick".to_owned()),
            Just("true".to_owned()),
            Just("7".to_owned()),
            Just("1e3".to_owned()),
            ".{0,12}",
        ]
        .prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map("[a-z_]{1,12}", inner, 0..4)
                .prop_map(|map| Value::Object(map.into_iter().collect())),
        ]
    })
}

fn arguments_object() -> impl Strategy<Value = Value> {
    let names = prop::sample::select(NAMES.to_vec());
    prop::collection::btree_map(names, arbitrary_json(), 0..10).prop_map(|map| {
        Value::Object(
            map.into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    })
}

fn read_everything(arguments: &Value) {
    let parameters = parameters();
    let scope = scope();
    let read = parameters.read(arguments, &scope);
    for name in NAMES {
        let _ = read.text(name);
        let _ = read.optional_text(name);
        let _ = read.choice::<Mode>(name);
        let _ = read.optional_choice::<Mode>(name);
        let _ = read.handles::<Shape>(name);
        let _ = read.handle::<Shape>(name);
        let _ = read.handle::<Colour>(name);
        let _ = read.optional_handle::<Shape>(name);
        if let Ok(count) = read.quantity(name, 3, 2, 10) {
            assert!((2..=10).contains(&count));
        }
        let _ = read.flag(name);
    }
}

proptest! {
    #[test]
    fn arguments_never_panic_for_any_object(arguments in arguments_object()) {
        read_everything(&arguments);
    }

    #[test]
    fn arguments_never_panic_for_any_json(arguments in arbitrary_json()) {
        read_everything(&arguments);
    }
}

#[test]
fn a_view_is_lines_facts_items_and_nesting() {
    let shapes = [Shape { name: "circle" }];
    let mut scope = Scope::for_question();
    let mut showing = scope.request();
    let shown = showing.show(&shapes).unwrap();
    let (handle, _) = shown.iter().next().unwrap();

    let inner = View::new().line("round").fact("Sides", "none");
    let view = View::new()
        .line("Found one shape.")
        .fact("Verified", "3 March 2026")
        .item(handle, "a circle")
        .nested(inner);
    assert_eq!(
        view.text(),
        "Found one shape.\nVerified: 3 March 2026\n[s1] a circle\n  round\n  Sides: none"
    );
}

#[test]
fn an_empty_view_is_empty_text() {
    assert_eq!(View::new().text(), "");
}

#[test]
fn nesting_indents_every_level() {
    let deep = View::new().nested(View::new().nested(View::new().line("x")));
    assert_eq!(deep.text(), "    x");
}
