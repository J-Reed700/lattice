use super::*;

#[test]
fn a_web_url_loses_its_user_name_and_password() {
    assert_eq!(
        without_credentials("https://user:secret@github.com/o/r.git"),
        "https://github.com/o/r.git"
    );
    // A token as the user name is a credential too.
    assert_eq!(
        without_credentials("https://ghp_token@github.com/o/r"),
        "https://github.com/o/r"
    );
    assert_eq!(
        without_credentials("http://u:p@host:8080/path?x=1#y"),
        "http://host:8080/path?x=1#y"
    );
    assert_eq!(
        without_credentials("HTTPS://x-access-token:abc@github.com/o/r"),
        "HTTPS://github.com/o/r"
    );
}

#[test]
fn another_scheme_keeps_its_user_and_loses_a_password() {
    assert_eq!(
        without_credentials("ssh://git:pw@host/o/r.git"),
        "ssh://git@host/o/r.git"
    );
    assert_eq!(
        without_credentials("ssh://git@host:22/o/r.git"),
        "ssh://git@host:22/o/r.git"
    );
}

#[test]
fn a_url_without_credentials_is_returned_as_it_is() {
    for url in [
        "https://github.com/o/r.git",
        "git@github.com:o/r.git",
        "/srv/git/r.git",
        "../other/r.git",
        "file:///srv/git/r.git",
        // An `@` in the path is not userinfo.
        "https://github.com/o/r@v1",
        "https://github.com/o/r?email=a@b",
    ] {
        assert_eq!(without_credentials(url), url, "{url}");
    }
}

#[test]
fn only_the_last_at_sign_of_the_authority_ends_the_userinfo() {
    assert_eq!(
        without_credentials("https://us@er:p@ss@host/o/r"),
        "https://host/o/r"
    );
}
