use super::*;

fn source(title: &str, url: Option<&str>) -> LearningSourceDto {
    LearningSourceDto {
        id: "src-1".into(),
        title: title.into(),
        url: url.map(str::to_owned),
        excerpt: "Standard text.".into(),
        acquired_at: 0,
    }
}

#[test]
fn extracts_ungrounded_employer_without_flagging_documented_names_or_roles() {
    let goal = "Prepare for a platform engineering role at Documo building delivery services.";
    let public_sources = vec![
        source(
            "Delivery services handbook",
            Some("https://example.org/handbook"),
        ),
        source("RFC 7523", Some("https://www.rfc-editor.org/rfc/rfc7523")),
    ];
    assert_eq!(
        ungrounded_companies(
            &[goal, "Prior experience with spreadsheets"],
            &public_sources
        ),
        vec!["Documo"]
    );

    let stripe_goal = "Prepare for an interview with Stripe building Stripe webhook receivers";
    let stripe_sources = vec![source(
        "Stripe API Webhooks Guide",
        Some("https://docs.stripe.com/webhooks"),
    )];
    assert!(ungrounded_companies(&[stripe_goal], &stripe_sources).is_empty());

    let generic_goal = "Prepare for a Senior Backend Engineer role building REST APIs";
    assert!(ungrounded_companies(&[generic_goal], &public_sources).is_empty());
}

#[test]
fn names_a_restaurant_group_a_pastry_cook_is_joining() {
    let goal =
        "I am joining Maison Verdier Group as a pastry cook and want to learn laminated doughs.";
    assert_eq!(
        ungrounded_companies(&[goal], &[]),
        vec!["Maison Verdier Group"]
    );
    let grounded = vec![source(
        "Maison Verdier Group careers",
        Some("https://example.org/careers"),
    )];
    assert!(ungrounded_companies(&[goal], &grounded).is_empty());
}

#[test]
fn history_and_science_goals_do_not_produce_companies() {
    for goal in [
        "Understand how courtiers lived at Versailles under Louis XIV.",
        "Learn why moving to Napoleonic law changed property rules.",
        "Prepare for the Biology exam on Mendelian inheritance.",
        "Study how the Harpsichord replaced the Lute at court.",
        "Learn about working at height on Gothic cathedrals.",
    ] {
        assert!(ungrounded_companies(&[goal], &[]).is_empty(), "{goal}");
    }
}

#[test]
fn catches_proprietary_assertions_and_allows_neutral_or_goal_framing() {
    let companies = vec!["Documo".to_owned()];

    assert!(!company_framing_faults(
        "Documo\u{2019}s delivery service runs in the background all day.",
        &companies
    )
    .is_empty());
    assert!(!company_framing_faults(
        "Which capability would this permission permit Documo to do?",
        &companies
    )
    .is_empty());
    assert!(!company_framing_faults(
        "Documo is a confidential client with a regional office.",
        &companies
    )
    .is_empty());
    assert!(!company_framing_faults(
        "Documo keeps the master recipe for every pastry in a locked binder.",
        &companies
    )
    .is_empty());
    assert!(
        !company_framing_faults("Documo built its delivery pipeline cleanly.", &companies)
            .is_empty()
    );

    assert!(company_framing_faults(
        "To prepare for a role at Documo, consider a proposed delivery service running in the background.",
        &companies
    )
    .is_empty());
    assert!(company_framing_faults(
        "Suppose a candidate kitchen stores its recipes in a binder to track variations.",
        &companies
    )
    .is_empty());
    assert!(
        company_framing_faults("```text\nclient = \"documo-prod\"\n```", &companies).is_empty()
    );
}

#[test]
fn company_claims_work_for_non_software_subjects() {
    let companies = vec!["Maison Verdier".to_owned()];
    assert!(!company_framing_faults(
        "Maison Verdier uses a three-day lamination schedule for croissants.",
        &companies
    )
    .is_empty());
    assert!(company_framing_faults(
        "A kitchen might use a three-day lamination schedule for croissants.",
        &companies
    )
    .is_empty());
}

#[test]
fn employer_after_a_self_described_position_in_any_profession() {
    let employer = |goal: &str| ungrounded_companies(&[goal], &[]);
    assert_eq!(
        employer("I'm a nurse at Mercy Hospital preparing for my NCLEX."),
        vec!["Mercy Hospital"]
    );
    assert_eq!(employer("I'm an engineer at Stripe."), vec!["Stripe"]);
    assert_eq!(
        employer("I\u{2019}m a teacher at Lincoln Academy."),
        vec!["Lincoln Academy"]
    );
    assert_eq!(
        employer("I work as a charge nurse at Mercy."),
        vec!["Mercy"]
    );
}

#[test]
fn a_position_phrase_after_for_is_not_the_employer() {
    let employer = |goal: &str| ungrounded_companies(&[goal], &[]);
    assert_eq!(
        employer("I'm applying for Sous Chef at Nobu."),
        vec!["Nobu"]
    );
    assert_eq!(employer("apply for Charge Nurse at Mercy"), vec!["Mercy"]);
    assert!(employer("I'm applying for Pastry Chef position.").is_empty());
    assert!(employer("I want a lesson for Beginners on knife skills.").is_empty());
    assert!(employer("I want to learn about museums in Paris.").is_empty());
}

#[test]
fn profession_titles_in_lessons_are_not_mistaken_for_the_employer() {
    let companies = ungrounded_companies(&["apply for Charge Nurse at Mercy"], &[]);
    assert_eq!(companies, vec!["Mercy"]);
    assert!(company_framing_faults(
        "The charge nurse assigns patients at the start of each shift.",
        &companies
    )
    .is_empty());
    assert!(!company_framing_faults("Mercy keeps a locked supply room.", &companies).is_empty());
}

#[test]
fn invented_facts_with_everyday_verbs_are_flagged_for_any_employer() {
    let flagged = |company: &str, sentence: &str| {
        !company_framing_faults(sentence, &[company.to_owned()]).is_empty()
    };
    assert!(flagged("Mercy", "Mercy treats 300 patients a day."));
    assert!(flagged("Nobu", "Nobu serves omakase only."));
    assert!(flagged(
        "Lincoln Academy",
        "Lincoln Academy offers AP Biology."
    ));

    assert!(!flagged(
        "Mercy",
        "A hospital treats patients around the clock."
    ));
    assert!(!flagged("Nobu", "Restaurants often serve tasting menus."));
    assert!(!flagged(
        "Mercy",
        "The charge nurse assigns patients at the start of each shift."
    ));
}

#[test]
fn multibyte_prefixes_before_a_company_name_do_not_abort_matching() {
    let companies = vec!["Émile".to_owned()];
    assert!(!company_framing_faults(
        "Émile_dev works, and Émile stores secret keys internally.",
        &companies
    )
    .is_empty());
}
