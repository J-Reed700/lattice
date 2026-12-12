use super::*;

fn subject_of(message: &str) -> String {
    subject(gix::bstr::BStr::new(message))
}

#[test]
fn a_subject_is_the_first_paragraph_not_the_first_line() {
    assert_eq!(
        subject_of("fix: a subject that was\nwrapped by its author\n\nBody text."),
        "fix: a subject that was wrapped by its author"
    );
}

#[test]
fn a_one_line_subject_is_itself_and_the_body_is_left_out() {
    assert_eq!(subject_of("Add a thing\n"), "Add a thing");
    assert_eq!(subject_of("Add a thing\n\nWhy.\n"), "Add a thing");
}

#[test]
fn blank_lines_before_the_subject_and_crlf_endings_do_not_matter() {
    assert_eq!(subject_of("\n\n  Late start  \n"), "Late start");
    assert_eq!(subject_of("one\r\ntwo\r\n\r\nbody"), "one two");
}

#[test]
fn an_empty_message_has_an_empty_subject() {
    assert_eq!(subject_of(""), "");
    assert_eq!(subject_of("\n\n"), "");
}
